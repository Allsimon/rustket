//! The user's own profile and avatar: `Account.profile`, `check_profile`,
//! `save_profile`, `set_avatar` and `reset_avatar`, by the desktop's rules
//! (`rustket_core::profile`, the account screen of
//! `crates/rustket/src/screens/account/profile.rs`).
//!
//! The writes go through the account's own-write queue (`own`), in order
//! with the status writes and with their checks: `NotSignedIn`;
//! `NotConnected` while suspended, before the first load or without a
//! client; `CleartextNotAllowed`; then the call's rules here. A save sends
//! only the fields that changed, may change and were not cut, in one
//! `users.updateOwnBasicInfo`; its answer is applied to the own record as
//! the desktop applies it (`profile::saved`), the state is published, and
//! then the caller gets the new profile. An avatar file is checked without
//! its content first (the right, the path, a regular file, empty, its size,
//! its type), then read with a bound and sent in a task of its own. Any error
//! applies nothing. No value of the profile, no path, file name or file
//! content reaches a log line or an error text.
//!
//! `check_profile` is synchronous: it reads the [`ProfileBase`] the actor
//! keeps in `AccountShared` (a leaf lock, held only to clone an `Arc`), set
//! after every batch that changed the own record or the settings.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rocketchat::models::User;
use rustket_core::permissions::{ProfileEditLocks, own_profile_locks};
use rustket_core::profile::{self, Allowed, Fields, MAX_BIO, MAX_NICKNAME, PasswordPolicy};
use rustket_core::workspace::Changes;
use rustket_core::{Dirty, Workspace};

use super::actor::{Actor, Cmd, Reply};
use super::own::{self, Job, Outcome, OwnCmd, OwnWrite};
use super::rooms::answer;
use super::{Account, deletion, download};
use crate::FfiError;
use crate::dto::account::AccountNotice;
use crate::dto::own::{
    AccountDeletion, AvatarRights, CredentialRights, FieldError, FieldState, OwnEmail, OwnProfile,
    ProfileCheck, ProfileEdits, ProfileField,
};
use crate::dto::text::{MAX_ID_LEN, MAX_LABEL, label, paragraphs};
use crate::dto::upload::FileToSend;
use crate::error::{ErrorInfo, Refusal};

/// The most bytes of an avatar file the facade reads, whatever the server
/// allows: it holds the file in memory, and a phone must not read 100 MiB
/// (the server's default limit) into memory.
pub(crate) const MAX_AVATAR_BYTES: u64 = 16 * 1024 * 1024;

/// The longest path and file name a host may pass, in bytes (as
/// `Room.send_file`).
const MAX_INPUT: usize = 4 * 1024;

/// What the profile calls read from the own record and the settings: the
/// profile as shown (without `can_send`), the form's original values, the
/// fields never sent back and the server's rights.
pub(crate) struct ProfileBase {
    pub(super) view: OwnProfile,
    pub(super) original: Fields,
    /// The gate's cuts, and a nickname or bio longer than the server's limit.
    pub(super) locks: ProfileEditLocks,
    pub(super) allowed: Allowed,
}

impl ProfileBase {
    /// `None` without an own record.
    pub(crate) fn of(ws: &Workspace) -> Option<Self> {
        let me = ws.me()?;
        let allowed = Allowed::from(ws);
        let mut locks = own_profile_locks(me);
        let over =
            |s: &Option<String>, max: usize| s.as_deref().is_some_and(|s| s.chars().count() > max);
        locks.nickname |= over(&me.nickname, MAX_NICKNAME);
        locks.bio |= over(&me.bio, MAX_BIO);
        let state = |allowed: bool, cut: bool| {
            if !allowed {
                FieldState::Locked
            } else if cut {
                FieldState::Cut
            } else {
                FieldState::Editable
            }
        };
        let raw = |s: &Option<String>| s.as_deref().unwrap_or_default().to_owned();
        let name = ProfileField {
            value: label(&raw(&me.name), MAX_LABEL),
            state: state(allowed.name, locks.name),
            max_chars: None,
        };
        let nickname = ProfileField {
            value: label(&raw(&me.nickname), MAX_NICKNAME),
            state: state(allowed.profile, locks.nickname),
            max_chars: Some(MAX_NICKNAME as u32),
        };
        let bio = ProfileField {
            value: paragraphs(&raw(&me.bio), MAX_BIO),
            state: state(allowed.profile, locks.bio),
            max_chars: Some(MAX_BIO as u32),
        };
        let email = profile::primary_email(me)
            .filter(|a| a.len() <= MAX_ID_LEN)
            .map(|address| OwnEmail {
                address: address.to_owned(),
                verified: me
                    .emails
                    .as_ref()
                    .and_then(|e| e.first())
                    .is_some_and(|e| e.address == address && e.verified),
            });
        // A change of either credential needs the same factor: the one of
        // a body with a new password.
        let credential = profile::changes(
            &Fields::default(),
            &Fields::default(),
            Allowed {
                password: true,
                ..allowed
            },
            &locks,
            "-",
        );
        let view = OwnProfile {
            can_send: false,
            name,
            nickname,
            bio,
            username: me
                .username
                .as_deref()
                .filter(|u| u.len() <= MAX_ID_LEN)
                .map(str::to_owned),
            email,
            avatar: AvatarRights {
                change: allowed.avatar,
                max_bytes: max_avatar_bytes(ws),
            },
            credentials: CredentialRights {
                email: state(allowed.email, false),
                password: state(allowed.password && allowed.has_password, false),
                factor: profile::factor(ws, &credential).into(),
            },
            deletion: AccountDeletion {
                allowed: ws.settings().allow_delete_own_account(),
                confirm: deletion::confirm(ws),
            },
        };
        Some(Self {
            view,
            original: Fields::from_user(me),
            locks,
            allowed,
        })
    }

    fn view(&self, can_send: bool) -> OwnProfile {
        OwnProfile {
            can_send,
            ..self.view.clone()
        }
    }
}

/// The largest avatar file: the server's limit, at most [`MAX_AVATAR_BYTES`].
fn max_avatar_bytes(ws: &Workspace) -> u64 {
    ws.settings()
        .file_upload_max_size()
        .map_or(MAX_AVATAR_BYTES, |max| max.min(MAX_AVATAR_BYTES))
}

/// How an edit of one field reads.
enum Edit {
    Untouched,
    Changed(String),
    Locked,
}

/// `edit` of `field` (whose stored value is `original`): untouched when it
/// is missing or, trimmed, the stored or the shown value; refused when the
/// field cannot change.
fn edit(edit: Option<&String>, field: &ProfileField, original: &str) -> Edit {
    let Some(value) = edit else {
        return Edit::Untouched;
    };
    let t = value.trim();
    if t == original.trim() || t == field.value.trim() {
        Edit::Untouched
    } else if field.state != FieldState::Editable {
        Edit::Locked
    } else {
        Edit::Changed(t.to_owned())
    }
}

/// The core's field error as the host sees it (the e-mail and password
/// errors cannot occur: neither is edited here).
fn field_error(e: profile::FieldError) -> Option<FieldError> {
    match e {
        profile::FieldError::Required => Some(FieldError::Required),
        profile::FieldError::NameChars => Some(FieldError::NameChars),
        profile::FieldError::TooLong { max } => Some(FieldError::TooLong {
            max: u32::try_from(max).unwrap_or(u32::MAX),
        }),
        profile::FieldError::Email
        | profile::FieldError::PasswordPolicy
        | profile::FieldError::PasswordMismatch => None,
    }
}

/// The checks of `edits` against `base` (the core's rules), and the form
/// they make.
fn check(base: &ProfileBase, edits: &ProfileEdits) -> (ProfileCheck, Fields) {
    let o = &base.original;
    let v = &base.view;
    let mut form = o.clone();
    let mut locked = [false; 3];
    let mut changed = [false; 3];
    let fields = [
        (edits.name.as_ref(), &v.name, &o.name, &mut form.name),
        (
            edits.nickname.as_ref(),
            &v.nickname,
            &o.nickname,
            &mut form.nickname,
        ),
        (edits.bio.as_ref(), &v.bio, &o.bio, &mut form.bio),
    ];
    for (i, (e, field, original, target)) in fields.into_iter().enumerate() {
        match edit(e, field, original) {
            Edit::Untouched => {}
            Edit::Changed(value) => {
                changed[i] = true;
                *target = value;
            }
            Edit::Locked => locked[i] = true,
        }
    }
    let errors = profile::check_fields(&form, o, &base.locks, "", "", &PasswordPolicy::default());
    let pick = |locked: bool, e: Option<profile::FieldError>| {
        if locked {
            Some(FieldError::Locked)
        } else {
            e.and_then(field_error)
        }
    };
    // The server counts UTF-16 code units of the trimmed value; the core's
    // rule counts characters, which are never more.
    let utf16 = |changed: bool, value: &str, max: usize, e: Option<profile::FieldError>| {
        if changed && value.encode_utf16().count() > max {
            Some(profile::FieldError::TooLong { max })
        } else {
            e
        }
    };
    let nickname = utf16(changed[1], &form.nickname, MAX_NICKNAME, errors.nickname);
    let bio = utf16(changed[2], &form.bio, MAX_BIO, errors.bio);
    let changes = !profile::changes(&form, o, base.allowed, &base.locks, "").is_empty();
    let check = ProfileCheck {
        name: pick(locked[0], errors.name),
        nickname: pick(locked[1], nickname),
        bio: pick(locked[2], bio),
        changes,
    };
    (check, form)
}

fn has_errors(c: &ProfileCheck) -> bool {
    c.name.is_some() || c.nickname.is_some() || c.bio.is_some()
}

/// The profile now; `NotSignedIn` signed out, `NotConnected` without the
/// own record.
pub(super) fn current(actor: &Actor) -> Result<OwnProfile, FfiError> {
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    let base = ProfileBase::of(&actor.ws).ok_or(FfiError::NotConnected)?;
    Ok(base.view(own::sendable(actor).is_ok()))
}

pub(super) fn read(actor: &mut Actor, reply: Reply<OwnProfile>) {
    let r = current(actor);
    answer(actor, reply, r);
}

/// Keeps the base of `check_profile` current: after a batch that changed
/// the own record or the settings, and after the workspace was replaced.
pub(super) fn after_changes(actor: &mut Actor, changes: &Changes) {
    let replaced = actor.own.base_epoch != Some(actor.epoch);
    if !replaced
        && !changes.areas.intersects(Dirty::ME)
        && !changes.areas.intersects(Dirty::SETTINGS)
    {
        return;
    }
    actor.own.base_epoch = Some(actor.epoch);
    let base = ProfileBase::of(&actor.ws).map(Arc::new);
    actor.shared.set_profile_base(base);
}

fn not_allowed() -> FfiError {
    FfiError::Refused {
        refusal: Refusal::NotAllowed,
    }
}

// --- save_profile -------------------------------------------------------------

/// `save_profile` at its turn in the queue.
pub(super) fn save(actor: &mut Actor, edits: ProfileEdits, reply: Reply<OwnProfile>) {
    let rest = match own::sendable(actor) {
        Ok(rest) => rest,
        Err(e) => return answer(actor, reply, Err(e)),
    };
    let Some(base) = ProfileBase::of(&actor.ws) else {
        return answer(actor, reply, Err(FfiError::NotConnected));
    };
    let (check, form) = check(&base, &edits);
    if has_errors(&check) {
        return answer(
            actor,
            reply,
            Err(FfiError::invalid_argument("the profile has errors")),
        );
    }
    let body = profile::changes(&form, &base.original, base.allowed, &base.locks, "");
    if body.is_empty() {
        return answer(actor, reply, Ok(base.view(true)));
    }
    let ticket = own::begin(actor, Job::Profile { reply });
    tokio::spawn(async move {
        let result = rest.update_own_basic_info(body.into(), None).await;
        ticket.send(Outcome::Profile(Box::new(result)));
    });
}

/// The end of a save: the answer applied, then the new profile.
pub(super) fn saved(actor: &mut Actor, result: rocketchat::Result<User>, reply: Reply<OwnProfile>) {
    match result {
        Ok(user) => {
            profile::saved(&mut actor.ws, &user);
            let r = current(actor);
            answer(actor, reply, r);
        }
        Err(e) => {
            let e = FfiError::of_action(&e);
            tracing::debug!(
                server = %actor.sid,
                kind = ?ErrorInfo::from(&e).kind,
                "a profile save failed"
            );
            answer(actor, reply, Err(e));
        }
    }
}

// --- set_avatar, reset_avatar ---------------------------------------------------

/// The types the server takes as an avatar, as sent.
fn avatar_type(mime: &str) -> Option<&'static str> {
    match mime {
        "image/png" => Some("image/png"),
        "image/jpeg" => Some("image/jpeg"),
        "image/gif" => Some("image/gif"),
        "image/webp" => Some("image/webp"),
        _ => None,
    }
}

/// `set_avatar` at its turn in the queue: the checks without the file's
/// content, then a task reads it and sends it.
pub(super) fn set_avatar(actor: &mut Actor, file: FileToSend, reply: Reply<()>) {
    let prepared = match prepare_avatar(actor, file) {
        Ok(p) => p,
        Err(e) => return answer(actor, reply, Err(e)),
    };
    let (rest, path, name, mime, cap) = prepared;
    let ticket = own::begin(actor, Job::Avatar { reply, task: None });
    let task = tokio::spawn(async move {
        let read =
            tokio::task::spawn_blocking(move || read_avatar(&path, cap, mime.is_some())).await;
        let result = match (read, mime) {
            (Ok(Ok(bytes)), Some(mime)) => rest
                .users_set_avatar(&name, mime, bytes)
                .await
                .map_err(|e| FfiError::of_action(&e)),
            (Ok(Ok(_)), None) => Err(type_not_allowed()),
            (Ok(Err(e)), _) => Err(e),
            (Err(_), _) => Err(FfiError::internal("the file read stopped")),
        };
        ticket.send(Outcome::Avatar(result));
    });
    own::hold(actor, task.abort_handle());
}

type PreparedAvatar = (
    rocketchat::RestClient,
    PathBuf,
    String,
    Option<&'static str>,
    u64,
);

fn prepare_avatar(actor: &Actor, file: FileToSend) -> Result<PreparedAvatar, FfiError> {
    let rest = own::sendable(actor)?;
    let ws = &actor.ws;
    if !Allowed::from(ws).avatar {
        return Err(not_allowed());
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
    let path = PathBuf::from(file.path);
    let raw = match file.name.trim() {
        "" => path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        n => n.to_owned(),
    };
    let mut name = download::clean_name(&raw);
    if name.is_empty() {
        "avatar".clone_into(&mut name);
    }
    let mime = file
        .mime
        .as_deref()
        .and_then(crate::dto::attachment::clean_mime)
        .unwrap_or_else(|| rustket_core::files::mime_for(&name).to_owned());
    Ok((rest, path, name, avatar_type(&mime), max_avatar_bytes(ws)))
}

fn unreadable() -> FfiError {
    FfiError::invalid_argument("the file cannot be read")
}

fn type_not_allowed() -> FfiError {
    FfiError::Refused {
        refusal: Refusal::FileTypeNotAllowed,
    }
}

fn too_large() -> FfiError {
    FfiError::Refused {
        refusal: Refusal::FileTooLarge,
    }
}

/// The avatar file at `path`, on a blocking thread: a regular file the app
/// can read (looked at before it is opened: opening a pipe would wait), not
/// empty, at most `cap` bytes and of a type the server takes (`type_ok`),
/// in this order, before anything of it is read; then read, never past
/// `cap`.
fn read_avatar(path: &Path, cap: u64, type_ok: bool) -> Result<Vec<u8>, FfiError> {
    if !std::fs::metadata(path).map_err(|_| unreadable())?.is_file() {
        return Err(unreadable());
    }
    let f = std::fs::File::open(path).map_err(|_| unreadable())?;
    let meta = f.metadata().map_err(|_| unreadable())?;
    if !meta.is_file() {
        return Err(unreadable());
    }
    if meta.len() == 0 {
        return Err(FfiError::Refused {
            refusal: Refusal::FileEmpty,
        });
    }
    if meta.len() > cap {
        return Err(too_large());
    }
    if !type_ok {
        return Err(type_not_allowed());
    }
    read_at_most(f, cap, meta.len())
}

/// Reads `r` whole, but never more than `cap` bytes plus one: a longer one
/// (a file that grew after its size was looked at) is `FileTooLarge`.
fn read_at_most(r: impl Read, cap: u64, expected: u64) -> Result<Vec<u8>, FfiError> {
    let mut bytes = Vec::with_capacity(usize::try_from(expected.min(cap)).unwrap_or(0));
    r.take(cap.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| unreadable())?;
    if bytes.len() as u64 > cap {
        return Err(too_large());
    }
    if bytes.is_empty() {
        return Err(FfiError::Refused {
            refusal: Refusal::FileEmpty,
        });
    }
    Ok(bytes)
}

/// `reset_avatar` at its turn in the queue.
pub(super) fn reset_avatar(actor: &mut Actor, reply: Reply<()>) {
    let prepared = own::sendable(actor).and_then(|rest| {
        if !Allowed::from(&actor.ws).avatar {
            return Err(not_allowed());
        }
        let uid = actor
            .ws
            .user_id()
            .filter(|u| u.len() <= MAX_ID_LEN)
            .ok_or(FfiError::NotConnected)?
            .to_owned();
        Ok((rest, uid))
    });
    let (rest, uid) = match prepared {
        Ok(p) => p,
        Err(e) => return answer(actor, reply, Err(e)),
    };
    let ticket = own::begin(actor, Job::Avatar { reply, task: None });
    let task = tokio::spawn(async move {
        let result = rest
            .users_reset_avatar(&uid)
            .await
            .map_err(|e| FfiError::of_action(&e));
        ticket.send(Outcome::Avatar(result));
    });
    own::hold(actor, task.abort_handle());
}

/// The end of `set_avatar` or `reset_avatar`: on success the own avatar's
/// notice (its address does not change, so the host reloads it), then the
/// answer.
pub(super) fn avatar_done(actor: &mut Actor, result: Result<(), FfiError>, reply: Reply<()>) {
    match result {
        Ok(()) => {
            let id = |s: Option<&str>| s.filter(|s| s.len() <= MAX_ID_LEN).map(str::to_owned);
            let (username, user_id) = (id(actor.ws.username()), id(actor.ws.user_id()));
            if username.is_some() || user_id.is_some() {
                actor.shared.notice(AccountNotice::AvatarChanged {
                    username,
                    user_id,
                    rid: None,
                    discussions: Vec::new(),
                });
            }
            answer(actor, reply, Ok(()));
        }
        Err(e) => {
            tracing::debug!(
                server = %actor.sid,
                kind = ?ErrorInfo::from(&e).kind,
                "an avatar write failed"
            );
            answer(actor, reply, Err(e));
        }
    }
}

#[uniffi::export]
impl Account {
    /// The own profile: name, nickname and bio with whether each can
    /// change, the user name and e-mail address (shown only), the avatar's
    /// rights and limit, and the rights of the e-mail address and the
    /// password. Read from what the account holds; asks the server nothing.
    /// `NotSignedIn` signed out; `NotConnected` before the own record
    /// arrived.
    pub async fn profile(&self) -> Result<OwnProfile, FfiError> {
        self.ask(|reply| Cmd::Own(OwnCmd::Profile { reply })).await
    }

    /// Checks `edits` by the rules `save_profile` applies, without asking
    /// the server: per field `Required` (an empty name), `NameChars`,
    /// `TooLong { max }` (UTF-16 code units of the trimmed text, Kotlin's
    /// `String.length`), `Locked` (changed, but `Locked` or
    /// `Cut`); `changes` whether a save would send something. Synchronous
    /// and quick: call it as the user types. `NotSignedIn` signed out;
    /// `NotConnected` before the own record arrived.
    pub fn check_profile(&self, edits: ProfileEdits) -> Result<ProfileCheck, FfiError> {
        match self.shared.profile_base() {
            Some(base) => Ok(check(&base, &edits).0),
            None if self.shared.is_signed_in() => Err(FfiError::NotConnected),
            None => Err(FfiError::NotSignedIn),
        }
    }

    /// Saves `edits`: only the fields that changed (trimmed), may change and
    /// were not cut, in one request. Checked again first as `check_profile`
    /// checks: any field error is `InvalidArgument` with nothing sent;
    /// nothing to send answers the current profile with nothing sent. On
    /// success the answer is applied (`Me.name` may change) and published,
    /// then the new profile is returned. The server takes one save a minute:
    /// a second is `RateLimited` with its wait. A write: see
    /// `set_status_text` (same queue, same checks, same errors).
    pub async fn save_profile(&self, edits: ProfileEdits) -> Result<OwnProfile, FfiError> {
        self.ask(|reply| Cmd::Own(OwnCmd::Write(OwnWrite::Profile { edits, reply })))
            .await
    }

    /// Sets the own avatar to `file` (sent as it is: png, jpeg, gif or
    /// webp). Refused before the file is read, in this order:
    /// `Refused { NotAllowed }` without `avatar.change`; `InvalidArgument`
    /// for an empty or relative path or a path or name over 4 KiB, or a
    /// file that is not a regular file the app can read; `Refused
    /// { FileEmpty }`; `Refused { FileTooLarge }` over `avatar.max_bytes`;
    /// `Refused { FileTypeNotAllowed }` (`mime`, else the name's
    /// extension). On success `AccountNotice::AvatarChanged` names the own
    /// user (the picture's address stays the same: reload it). A write: see
    /// `set_status_text`.
    pub async fn set_avatar(&self, file: FileToSend) -> Result<(), FfiError> {
        self.ask(|reply| Cmd::Own(OwnCmd::Write(OwnWrite::Avatar { file, reply })))
            .await
    }

    /// Goes back to the default avatar. `Refused { NotAllowed }` without
    /// `avatar.change`; on success `AccountNotice::AvatarChanged` as
    /// `set_avatar`. A write: see `set_status_text`.
    pub async fn reset_avatar(&self) -> Result<(), FfiError> {
        self.ask(|reply| Cmd::Own(OwnCmd::Write(OwnWrite::ResetAvatar { reply })))
            .await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A reader that fails the test when read past `limit` bytes.
    struct Endless {
        given: u64,
        limit: u64,
    }

    impl Read for Endless {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            assert!(self.given <= self.limit, "read past the limit");
            let n = buf.len().min(7);
            buf[..n].fill(b'x');
            self.given += n as u64;
            Ok(n)
        }
    }

    /// A user name over 255 bytes is not shown, never cut (the protocol's
    /// gate drops one already; this is the profile's own bound).
    #[test]
    fn a_user_name_over_255_bytes_is_not_shown() {
        let of = |username: String| {
            let mut ws = Workspace::new();
            ws.apply_initial(rustket_core::sync::InitialData {
                me: User {
                    id: "me".into(),
                    username: Some(username),
                    ..Default::default()
                },
                ..Default::default()
            });
            ProfileBase::of(&ws).unwrap().view.username
        };
        assert_eq!(of("u".repeat(256)), None);
        assert_eq!(of("u".repeat(255)), Some("u".repeat(255)));
    }

    /// A file that grew after its size was looked at is not read past the
    /// limit: `FileTooLarge`.
    #[test]
    fn a_growing_file_is_not_read_past_the_limit() {
        let r = Endless {
            given: 0,
            limit: 101,
        };
        assert_eq!(
            read_at_most(r, 100, 50),
            Err(FfiError::Refused {
                refusal: Refusal::FileTooLarge
            })
        );
        let exact = std::io::Cursor::new(vec![1u8; 100]);
        assert_eq!(read_at_most(exact, 100, 100).unwrap().len(), 100);
        let empty = std::io::Cursor::new(Vec::new());
        assert_eq!(
            read_at_most(empty, 100, 10),
            Err(FfiError::Refused {
                refusal: Refusal::FileEmpty
            })
        );
    }
}
