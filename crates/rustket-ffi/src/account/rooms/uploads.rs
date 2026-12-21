//! Sending files (`Room.send_file`): the account's uploads, keyed by room and
//! thread, their queue (two run at once), their rows (`on_uploads`) and
//! their ends.
//!
//! The handler checks what it can without the disk and answers a refusal at
//! once; the file itself is looked at on a blocking thread, whose result
//! comes back as [`UpDone::Checked`] and registers the upload. Each running
//! upload is a task of its own (`rooms.media`, then `rooms.mediaConfirm`)
//! that posts its progress and its end back; dropping an entry aborts its
//! task, so a cancel, a sign-out (the workspace replaced) and the actor's end
//! stop it.
//!
//! Nothing of the user's file (path, name, type, text, description) reaches
//! a log line, an error text or a `Debug` output.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::AtomicU64;

use futures::stream::BoxStream;
use rocketchat::rest::{Bytes, ProgressFn, UploadRequest, UploadSource};
use rustket_core::e2e::outgoing::{UploadMode, UploadRefusal};
use rustket_core::files::{UploadBlock, direct_uploads_off, mime_for, upload_block};

use super::super::e2e::files::{EncryptFail, EncryptedUpload, upload as upload_encrypted};
use super::*;
use crate::dto::account::AccountNotice;
use crate::dto::upload::{FileOptions, FileToSend, UploadRow, UploadState};

/// Uploads of an account that run at once.
const MAX_RUNNING: usize = 2;

/// Uploads of an account that may be unfinished (waiting, running, failed).
const MAX_UNFINISHED: usize = 50;

/// The longest path and name taken (bytes); longer is `InvalidArgument`.
const MAX_INPUT: usize = 4 * 1024;

/// The longest upload id the facade makes (`upload-` and a number).
const MAX_UPLOAD_ID: usize = 32;

/// Bytes read from the file at a time (as the desktop's `file_stream`).
const CHUNK: usize = 64 * 1024;

/// Progress reaches the actor at most this often (and at the last byte).
const PROGRESS_EVERY: Duration = Duration::from_millis(200);

/// Upload ids, unique in the process.
static NEXT_UPLOAD: AtomicU64 = AtomicU64::new(1);

/// `Room.cancel_upload`, `retry_upload`, `discard_upload`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UploadOp {
    Cancel,
    Retry,
    Discard,
}

/// The account's uploads (`RoomsState::uploads`).
#[derive(Default)]
pub(in crate::account) struct Uploads {
    /// In queue order (a retried one goes last).
    entries: Vec<Entry>,
    /// `send_file` calls whose file is being looked at: they count against
    /// [`MAX_UNFINISHED`] until registered or refused.
    checking: usize,
}

/// One upload. No `Debug`: it carries the user's file.
struct Entry {
    id: String,
    rid: String,
    tmid: Option<String>,
    path: PathBuf,
    name: String,
    mime: String,
    size: u64,
    text: Option<String>,
    description: Option<String>,
    /// Grows with every start: a late result of an earlier run is ignored.
    attempt: u64,
    state: State,
    /// Accepted (or started once) encrypted: sent encrypted or failed at
    /// every start and retry, never as it is.
    sealed: bool,
}

enum State {
    Waiting,
    Uploading { sent: u64, _task: Task },
    Failed(ErrorInfo),
}

/// A running upload's task, aborted when dropped.
struct Task(AbortHandle);

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// A `send_file` whose file was looked at. No `Debug`.
pub(crate) struct Checked {
    rid: String,
    tmid: Option<String>,
    path: PathBuf,
    name: String,
    mime: String,
    text: Option<String>,
    description: Option<String>,
    reply: Reply<String>,
    /// The file's size, or `None` when it is no regular file the app can
    /// read.
    size: Option<u64>,
    /// Accepted for encryption: the entry is sealed from its registration.
    sealed: bool,
}

/// Why an upload's task ended without a message.
pub(crate) enum Fail {
    /// The file could not be opened or read.
    File,
    Rc(rocketchat::Error),
    /// The facade's own error (an encrypted upload's storage or encryption).
    Error(FfiError),
}

/// How a file goes out of a room now.
enum UploadHow {
    Plain,
    Encrypt(E2eManager),
}

/// Results of upload work (`RoomDone::Upload`).
pub(crate) enum UpDone {
    Checked {
        epoch: u64,
        checked: Box<Checked>,
    },
    Progress {
        epoch: u64,
        id: String,
        attempt: u64,
        sent: u64,
    },
    Ended {
        epoch: u64,
        id: String,
        attempt: u64,
        result: Box<Result<Message, Fail>>,
    },
}

fn refused(refusal: Refusal) -> FfiError {
    FfiError::Refused { refusal }
}

fn unknown_upload() -> FfiError {
    FfiError::invalid_argument("no upload of this room or thread has this id")
}

fn unreadable() -> FfiError {
    FfiError::invalid_argument("the file cannot be read")
}

// --- send_file --------------------------------------------------------------

/// `Room.send_file` on `handle`: the checks without the disk, then the file
/// is looked at on a blocking thread ([`checked`] registers it).
pub(super) fn send_file(
    actor: &mut Actor,
    handle: u64,
    file: FileToSend,
    options: FileOptions,
    reply: Reply<String>,
) {
    match prepare(actor, handle, file, &options) {
        Ok(p) => {
            actor.rooms.uploads.checking += 1;
            let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
            tokio::spawn(async move {
                let path = p.path.clone();
                let size = tokio::task::spawn_blocking(move || file_size(&path))
                    .await
                    .ok()
                    .flatten();
                let checked = Box::new(Checked {
                    rid: p.rid,
                    tmid: p.tmid,
                    path: p.path,
                    name: p.name,
                    mime: p.mime,
                    text: p.text,
                    description: p.description,
                    reply,
                    size,
                    sealed: p.sealed,
                });
                let _ = tx.send(Done::Room(RoomDone::Upload(UpDone::Checked {
                    epoch,
                    checked,
                })));
            });
        }
        Err(e) => answer(actor, reply, Err(e)),
    }
}

/// What a `send_file` that passed the checks sends.
struct Prepared {
    rid: String,
    tmid: Option<String>,
    path: PathBuf,
    name: String,
    mime: String,
    text: Option<String>,
    description: Option<String>,
    /// The room's decision when the file was accepted was to encrypt it.
    sealed: bool,
}

fn prepare(
    actor: &Actor,
    handle: u64,
    file: FileToSend,
    options: &FileOptions,
) -> Result<Prepared, FfiError> {
    let (rid, kind) = handle_of(actor, handle)?;
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    if file.path.is_empty() || file.path.len() > MAX_INPUT {
        return Err(FfiError::invalid_argument(
            "the path is empty or longer than 4 KiB",
        ));
    }
    if !Path::new(&file.path).is_absolute() {
        return Err(FfiError::invalid_argument("the path is not absolute"));
    }
    if file.name.len() > MAX_INPUT {
        return Err(FfiError::invalid_argument("the name is longer than 4 KiB"));
    }
    let tmid = kind.tmid().map(str::to_owned);
    let sealed = matches!(
        room_checks(actor, &rid, tmid.as_deref())?,
        UploadHow::Encrypt(_)
    );
    let (text, description) = texts(actor, options)?;
    let u = &actor.rooms.uploads;
    if u.entries.len() + u.checking >= MAX_UNFINISHED {
        return Err(refused(Refusal::TooManyUploads));
    }
    asset_client(actor)?;
    let path = PathBuf::from(file.path);
    let raw = match file.name.trim() {
        "" => path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        n => n.to_owned(),
    };
    let name = super::super::download::clean_name(&raw);
    let mime = file
        .mime
        .as_deref()
        .and_then(crate::dto::attachment::clean_mime)
        .unwrap_or_else(|| mime_for(&name).to_owned());
    Ok(Prepared {
        rid,
        tmid,
        path,
        name,
        mime,
        text,
        description,
        sealed,
    })
}

/// The room's refusals of a file, as of a text (`send`), plus uploads off,
/// and how the file goes out: the core's upload mode under the facade's
/// send mode (`dto::encryption::upload_mode`), read when the file is
/// accepted, at each start and at each retry. The stricter decision wins:
/// an entry accepted (or once started) encrypted is sealed and never goes
/// out as it is; one accepted plain goes encrypted when its start finds the
/// room asking for it.
fn room_checks(actor: &Actor, rid: &str, tmid: Option<&str>) -> Result<UploadHow, FfiError> {
    if let Some(tmid) = tmid {
        threads::accepts_reply(actor, rid, tmid)?;
    }
    room_writable(actor, rid)?;
    let how = match crate::dto::encryption::upload_mode(&actor.ws, rid) {
        UploadMode::Plain => UploadHow::Plain,
        UploadMode::Encrypt(m) => UploadHow::Encrypt(m),
        UploadMode::Refused(UploadRefusal::FilesMustBeEncrypted) => {
            return Err(refused(Refusal::FilesMustBeEncrypted));
        }
        UploadMode::Refused(UploadRefusal::Blocked(_)) => {
            return Err(FfiError::EncryptionRequired);
        }
    };
    if !actor.ws.settings().file_upload_enabled() || direct_uploads_off(&actor.ws, rid) {
        return Err(refused(Refusal::UploadsOff));
    }
    Ok(how)
}

/// The message and the description as they go out: the message with the
/// rules of `send` (trimmed, a code block closed, no command, the limit),
/// the description trimmed and within the limit (the server's
/// `error-message-size-exceeded`).
fn texts(
    actor: &Actor,
    options: &FileOptions,
) -> Result<(Option<String>, Option<String>), FfiError> {
    let max = actor.ws.settings().max_message_size();
    let too_long = |max: usize| FfiError::MessageTooLong {
        max: u32::try_from(max).unwrap_or(u32::MAX),
    };
    let text = match options.text.as_deref() {
        Some(raw) if !compose::typed(raw).is_empty() => {
            Some(compose::message_text(raw, &[], max).map_err(|r| match r {
                compose::Refused::Command => command_refused(),
                compose::Refused::TooLong { max } => too_long(max),
                compose::Refused::Empty => FfiError::internal("an empty text after a check"),
            })?)
        }
        _ => None,
    };
    let description = match options.description.as_deref().map(str::trim) {
        Some(d) if !d.is_empty() => {
            if compose::too_long(d, max) {
                return Err(too_long(max));
            }
            if compose::too_many_bytes(d) {
                return Err(too_long(compose::MAX_TEXT_UNITS));
            }
            Some(d.to_owned())
        }
        _ => None,
    };
    Ok((text, description))
}

/// The size of the regular file at `path` the app can read; `None`
/// otherwise. Looked at before it is opened: opening a pipe would wait.
fn file_size(path: &Path) -> Option<u64> {
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let f = std::fs::File::open(path).ok()?;
    let meta = f.metadata().ok()?;
    meta.is_file().then_some(meta.len())
}

/// The file of a `send_file` was looked at: refused by its size or type,
/// or registered (the row published before the caller's answer).
fn checked(actor: &mut Actor, epoch: u64, c: Checked) {
    if epoch != actor.epoch {
        // Signed out meanwhile (`clear` forgot the count).
        let _ = c.reply.send(Err(FfiError::NotSignedIn));
        return;
    }
    let uploads = &mut actor.rooms.uploads;
    uploads.checking = uploads.checking.saturating_sub(1);
    let Checked {
        rid,
        tmid,
        path,
        name,
        mime,
        text,
        description,
        reply,
        size,
        sealed,
    } = c;
    let Some(size) = size else {
        answer(actor, reply, Err(unreadable()));
        return;
    };
    if let Some(block) = upload_block(actor.ws.settings(), &mime, size) {
        let refusal = match block {
            UploadBlock::Disabled => Refusal::UploadsOff,
            UploadBlock::Empty => Refusal::FileEmpty,
            UploadBlock::TooLarge { .. } => Refusal::FileTooLarge,
            UploadBlock::TypeNotAllowed => Refusal::FileTypeNotAllowed,
        };
        answer(actor, reply, Err(refused(refusal)));
        return;
    }
    let id = format!(
        "upload-{}",
        NEXT_UPLOAD.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    actor.rooms.uploads.entries.push(Entry {
        id: id.clone(),
        rid,
        tmid,
        path,
        name,
        mime,
        size,
        text,
        description,
        attempt: 0,
        state: State::Waiting,
        sealed,
    });
    pump(actor);
    answer(actor, reply, Ok(id));
}

// --- cancel, retry, discard -------------------------------------------------

/// `cancel_upload`, `retry_upload`, `discard_upload` on `handle`.
pub(super) fn op(actor: &mut Actor, handle: u64, id: &str, op: UploadOp, reply: Reply<()>) {
    let r = match handle_of(actor, handle) {
        Ok((rid, kind)) => run_op(actor, &rid, kind.tmid(), id, op),
        Err(e) => Err(e),
    };
    answer(actor, reply, r);
}

fn run_op(
    actor: &mut Actor,
    rid: &str,
    tmid: Option<&str>,
    id: &str,
    op: UploadOp,
) -> Result<(), FfiError> {
    let at = (id.len() <= MAX_UPLOAD_ID)
        .then(|| {
            actor
                .rooms
                .uploads
                .entries
                .iter()
                .position(|e| e.id == id && e.rid == rid && e.tmid.as_deref() == tmid)
        })
        .flatten();
    let failed =
        at.is_some_and(|i| matches!(actor.rooms.uploads.entries[i].state, State::Failed(_)));
    match (op, at) {
        (UploadOp::Discard, Some(i)) if failed => {
            actor.rooms.uploads.entries.remove(i);
            Ok(())
        }
        (UploadOp::Discard, _) => Ok(()),
        (UploadOp::Cancel, Some(i)) => {
            // Dropping the entry aborts its task.
            actor.rooms.uploads.entries.remove(i);
            pump(actor);
            Ok(())
        }
        (UploadOp::Retry, Some(i)) => {
            if !failed {
                // Waiting or running already.
                return Ok(());
            }
            if !actor.is_signed_in() {
                return Err(FfiError::NotSignedIn);
            }
            let how = match room_checks(actor, rid, tmid) {
                Ok(how) => how,
                Err(e) => return Err(refuse_retry(actor, i, e)),
            };
            if matches!(how, UploadHow::Plain) && actor.rooms.uploads.entries[i].sealed {
                // As `retry_send`: sealed, and the room would take it plain.
                return Err(refuse_retry(actor, i, FfiError::EncryptionRequired));
            }
            asset_client(actor)?;
            let mut e = actor.rooms.uploads.entries.remove(i);
            e.state = State::Waiting;
            actor.rooms.uploads.entries.push(e);
            pump(actor);
            Ok(())
        }
        (_, None) => Err(unknown_upload()),
    }
}

// --- running ----------------------------------------------------------------

/// Starts waiting uploads, in order, while fewer than [`MAX_RUNNING`] run.
/// Each is checked again first, as `send_file` checked it: a room that
/// refuses it now fails it with that error.
fn pump(actor: &mut Actor) {
    loop {
        let entries = &actor.rooms.uploads.entries;
        let running = entries
            .iter()
            .filter(|e| matches!(e.state, State::Uploading { .. }))
            .count();
        if running >= MAX_RUNNING {
            return;
        }
        let Some(i) = entries
            .iter()
            .position(|e| matches!(e.state, State::Waiting))
        else {
            return;
        };
        let (rid, tmid) = (entries[i].rid.clone(), entries[i].tmid.clone());
        if actor.ws.room(&rid).is_none() {
            // The room left the account: nobody lists the upload.
            actor.rooms.uploads.entries.remove(i);
            continue;
        }
        let checked = room_checks(actor, &rid, tmid.as_deref())
            .and_then(|how| asset_client(actor).map(|rest| (how, rest)));
        match checked {
            // Accepted or started encrypted: never as it is, also where the
            // server now keeps files unencrypted, the key is not usable here
            // with unencrypted messages allowed, or the room is no longer
            // encrypted.
            Ok((UploadHow::Plain, _)) if actor.rooms.uploads.entries[i].sealed => {
                fail(actor, i, ErrorInfo::from(&FfiError::EncryptionRequired));
            }
            Ok((how, rest)) => start(actor, i, rest, how),
            Err(e) => fail(actor, i, ErrorInfo::from(&e)),
        }
    }
}

/// After a batch: the uploads of rooms the account no longer has (left,
/// removed from it, deleted) stop and go; they no longer count against
/// [`MAX_UNFINISHED`]. Dropping an entry aborts its task.
pub(super) fn rooms_gone(actor: &mut Actor) {
    let ws = &actor.ws;
    let before = actor.rooms.uploads.entries.len();
    actor
        .rooms
        .uploads
        .entries
        .retain(|e| ws.room(&e.rid).is_some());
    if actor.rooms.uploads.entries.len() != before {
        pump(actor);
    }
}

/// Runs upload `i` in a task of its own.
fn start(actor: &mut Actor, i: usize, rest: RestClient, how: UploadHow) {
    if let UploadHow::Encrypt(mgr) = how {
        return start_encrypted(actor, i, rest, mgr);
    }
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    let e = &mut actor.rooms.uploads.entries[i];
    e.attempt += 1;
    let attempt = e.attempt;
    let id = e.id.clone();
    let rid = e.rid.clone();
    let mut req = UploadRequest::new(e.name.clone(), e.mime.clone(), Vec::<u8>::new());
    req.description = e.description.clone();
    req.msg = e.text.clone();
    req.tmid = e.tmid.clone();
    req.progress = Some(progress(tx.clone(), epoch, id.clone(), attempt));
    let path = e.path.clone();
    let task = tokio::spawn(async move {
        let result = run(rest, rid, path, req).await;
        let _ = tx.send(Done::Room(RoomDone::Upload(UpDone::Ended {
            epoch,
            id,
            attempt,
            result: Box::new(result),
        })));
    });
    e.state = State::Uploading {
        sent: 0,
        _task: Task(task.abort_handle()),
    };
}

/// Runs upload `i` encrypted (`e2e::files::upload`) in a task of its own;
/// the entry is sealed: a retry encrypts it again, never sends it as it is.
fn start_encrypted(actor: &mut Actor, i: usize, rest: RestClient, mgr: E2eManager) {
    let Some(dir) =
        actor.with_app(|app| super::super::download::account_dir(&app.cache_dir, &actor.sid))
    else {
        return fail(actor, i, ErrorInfo::from(&FfiError::AccountStopped));
    };
    let gate = actor.shared.downloads.gate();
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    let e = &mut actor.rooms.uploads.entries[i];
    e.attempt += 1;
    e.sealed = true;
    let attempt = e.attempt;
    let id = e.id.clone();
    let job = EncryptedUpload {
        mgr,
        rest,
        rid: e.rid.clone(),
        tmid: e.tmid.clone(),
        path: e.path.clone(),
        name: e.name.clone(),
        mime: e.mime.clone(),
        caption: e.text.clone(),
        alt: e.description.clone(),
        progress: progress(tx.clone(), epoch, id.clone(), attempt),
        dir,
        gate,
    };
    let task = tokio::spawn(async move {
        let result = upload_encrypted(job).await.map_err(|f| match f {
            EncryptFail::File => Fail::File,
            EncryptFail::Error(e) => Fail::Error(e),
            EncryptFail::Rc(e) => Fail::Rc(e),
        });
        let _ = tx.send(Done::Room(RoomDone::Upload(UpDone::Ended {
            epoch,
            id,
            attempt,
            result: Box::new(result),
        })));
    });
    e.state = State::Uploading {
        sent: 0,
        _task: Task(task.abort_handle()),
    };
}

async fn run(
    rest: RestClient,
    rid: String,
    path: PathBuf,
    mut req: UploadRequest,
) -> Result<Message, Fail> {
    // Looked at again before it is opened (a start comes later than the
    // check, a retry reads the path again): opening a pipe would wait.
    if !tokio::fs::metadata(&path)
        .await
        .map_err(|_| Fail::File)?
        .is_file()
    {
        return Err(Fail::File);
    }
    let file = tokio::fs::File::open(&path).await.map_err(|_| Fail::File)?;
    let meta = file.metadata().await.map_err(|_| Fail::File)?;
    if !meta.is_file() {
        return Err(Fail::File);
    }
    let len = meta.len();
    req.source = UploadSource::Stream {
        stream: file_stream(file, len),
        len,
    };
    rest.upload_file(&rid, req).await.map_err(Fail::Rc)
}

/// The first `len` bytes of `file` in chunks of [`CHUNK`].
fn file_stream(file: tokio::fs::File, len: u64) -> BoxStream<'static, std::io::Result<Bytes>> {
    use futures::StreamExt as _;
    use tokio::io::AsyncReadExt as _;
    futures::stream::unfold(Some(file.take(len)), |state| async move {
        let mut f = state?;
        let mut buf = vec![0u8; CHUNK];
        match f.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok(Bytes::from(buf)), Some(f)))
            }
            Err(e) => Some((Err(e), None)),
        }
    })
    .boxed()
}

/// Posts the bytes sent when they reach another whole percent, at most
/// every [`PROGRESS_EVERY`], and at the last byte.
fn progress(
    tx: tokio::sync::mpsc::UnboundedSender<Done>,
    epoch: u64,
    id: String,
    attempt: u64,
) -> ProgressFn {
    // The last percent posted and when.
    let last: Mutex<(Option<u64>, Option<Instant>)> = Mutex::new((None, None));
    Arc::new(move |sent: u64, total: u64| {
        let pct = (sent.saturating_mul(100)).checked_div(total).unwrap_or(100);
        let now = Instant::now();
        {
            let mut l = last
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let due = sent >= total
                || l.1
                    .is_none_or(|at| now.duration_since(at) >= PROGRESS_EVERY);
            if l.0 == Some(pct) || !due {
                return;
            }
            *l = (Some(pct), Some(now));
        }
        let _ = tx.send(Done::Room(RoomDone::Upload(UpDone::Progress {
            epoch,
            id: id.clone(),
            attempt,
            sent,
        })));
    })
}

/// Upload `i` failed: it stays `Failed`, and with no handle of its room or
/// thread open the account raises `UploadFailed`.
fn fail(actor: &mut Actor, i: usize, error: ErrorInfo) {
    tracing::warn!(server = %actor.sid, kind = ?error.kind, "uploading a file failed");
    let e = &mut actor.rooms.uploads.entries[i];
    e.state = State::Failed(error);
    let (rid, tmid) = (e.rid.clone(), e.tmid.clone());
    if !shown(actor, &rid, tmid.as_deref()) {
        actor
            .shared
            .notice(AccountNotice::UploadFailed { rid, tmid });
    }
}

/// The room refused a retry of failed upload `i`: the row says that refusal
/// instead of its old failure (published before the caller's answer). No
/// `UploadFailed` again: the row was failed already.
fn refuse_retry(actor: &mut Actor, i: usize, error: FfiError) -> FfiError {
    let info = ErrorInfo::from(&error);
    tracing::debug!(server = %actor.sid, kind = ?info.kind, "a retry of an upload was refused");
    actor.rooms.uploads.entries[i].state = State::Failed(info);
    error
}

/// Whether a handle of room `rid` (of its thread `tmid`) is open.
fn shown(actor: &Actor, rid: &str, tmid: Option<&str>) -> bool {
    let Some(room) = actor.rooms.rooms.get(rid) else {
        return false;
    };
    match tmid {
        None => !room.handles.is_empty(),
        Some(t) => room.threads.get(t).is_some_and(|t| !t.handles.is_empty()),
    }
}

pub(super) fn done(actor: &mut Actor, done: UpDone) {
    match done {
        UpDone::Checked { epoch, checked: c } => checked(actor, epoch, *c),
        UpDone::Progress {
            epoch,
            id,
            attempt,
            sent,
        } => {
            if epoch != actor.epoch {
                return;
            }
            if let Some(e) = actor
                .rooms
                .uploads
                .entries
                .iter_mut()
                .find(|e| e.id == id && e.attempt == attempt)
                && let State::Uploading { sent: s, .. } = &mut e.state
            {
                *s = sent.min(e.size);
            }
        }
        UpDone::Ended {
            epoch,
            id,
            attempt,
            result,
        } => {
            if epoch != actor.epoch {
                return;
            }
            let at = actor.rooms.uploads.entries.iter().position(|e| {
                e.id == id && e.attempt == attempt && matches!(e.state, State::Uploading { .. })
            });
            match *result {
                Ok(m) => {
                    if let Some(i) = at {
                        actor.rooms.uploads.entries.remove(i);
                    }
                    // Also for an upload cancelled once the server had it:
                    // the message exists. The stream's copy of it is the
                    // same message (same id): it shows once.
                    actor.ws.apply_message(m);
                }
                Err(f) => {
                    if let Some(i) = at {
                        let error = match &f {
                            Fail::File => ErrorInfo::from(&unreadable()),
                            Fail::Rc(e) => ErrorInfo::from(&FfiError::of_action(e)),
                            Fail::Error(e) => ErrorInfo::from(e),
                        };
                        fail(actor, i, error);
                    }
                }
            }
            pump(actor);
        }
    }
}

// --- the lists --------------------------------------------------------------

/// The rows of room `rid` (of its thread `tmid`).
fn rows(uploads: &Uploads, rid: &str, tmid: Option<&str>) -> Vec<UploadRow> {
    uploads
        .entries
        .iter()
        .filter(|e| e.rid == rid && e.tmid.as_deref() == tmid)
        .map(|e| UploadRow {
            id: e.id.clone(),
            name: e.name.clone(),
            size: e.size,
            sent: match &e.state {
                State::Uploading { sent, .. } => *sent,
                _ => 0,
            },
            state: match &e.state {
                State::Waiting => UploadState::Waiting,
                State::Uploading { .. } => UploadState::Uploading,
                State::Failed(error) => UploadState::Failed {
                    error: error.clone(),
                },
            },
        })
        .collect()
}

/// Puts each open handle's list into its slot when it changed (a handle
/// that has none gets its first, empty or not).
pub(super) fn publish(actor: &mut Actor) {
    let rs = &actor.rooms;
    for (rid, room) in &rs.rooms {
        if !room.handles.is_empty() {
            let list = rows(&rs.uploads, rid, None);
            for h in room.handles.values() {
                h.shared.uploads.put_changed(list.clone());
            }
        }
        for (tmid, t) in &room.threads {
            if t.handles.is_empty() {
                continue;
            }
            let list = rows(&rs.uploads, rid, Some(tmid));
            for h in t.handles.values() {
                h.shared.uploads.put_changed(list.clone());
            }
        }
    }
}

/// The workspace is replaced (sign-in, sign-out, a session the server
/// ended): every upload stops and the lists empty. Checks in flight are
/// answered `NotSignedIn` when they come back (the epoch moved).
pub(super) fn clear(actor: &mut Actor) {
    actor.rooms.uploads = Uploads::default();
}
