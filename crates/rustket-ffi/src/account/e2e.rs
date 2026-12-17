//! The account's end-to-end encryption keys (`docs/mobile.md`, "End-to-end
//! encryption"): the core's `E2eManager` driven as the desktop's
//! `crates/rustket/src/e2e/mod.rs` drives it.
//!
//! One manager per session: made in the first step of `Actor::after_batch`
//! ([`after_batch`]) once the account is signed in, the session is up (its
//! handle, so its REST client: no new path from an address to traffic), the
//! first sync is in and the secret store is open; stopped wherever the
//! session stops (`session::stop`: suspension, sign-out, shutdown, a new
//! session) and when the session's handle goes. A resume starts a session
//! and with it a fresh manager. Nothing of a stopped manager runs on: its
//! worker and event tasks are aborted, its distribution loop ends with
//! `E2eManager::stop`, its in-flight operations end at the manager's checks.
//!
//! The actor never awaits the manager: one worker task per manager takes its
//! inputs in order (rooms, subscriptions, settings, key requests, starts),
//! a second forwards its events; both post [`E2eDone`]s tagged with the
//! manager's generation, and a result of an older manager is dropped. The
//! calls (`Account.encryption_*`) run their key operation in a task of
//! their own and are answered once the state that shows the outcome is
//! published (`rooms::answer`).
//!
//! Secrets: the manager writes the private key and a generated passphrase
//! through [`GuardedStore`], which holds `AppShared::secret_writes` around
//! each write and refuses it once the account signed out since the manager
//! was made (the rule of `login::store_token`). A typed passphrase is a
//! `Zeroizing` value from the call on and dropped at the end of its task;
//! the generated one reaches the host only as the answer of
//! `encryption_passphrase`. No passphrase or key in a log line, an error
//! text or a snapshot: failures are kinds.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rocketchat::e2e::{RoomE2eKeyRequest, Zeroizing};
use rocketchat::models::{Room, RoomType, Setting, Subscription};
use rocketchat::session::ChangeKind;
use rocketchat::{RcDate, SessionEvent};
use rustket_core::e2e::status::{self, PendingPassphrase};
use rustket_core::e2e::{
    AccountE2eState, E2E_SETTING_IDS, E2eConfig, E2eEvent, E2eFailureKind, E2eManager,
    E2eManagerError, E2eSecrets, E2eSettings,
};
use rustket_core::secrets::{SecretBackend, SecretError, SecretStore, SwitchableStore};
use tokio::sync::mpsc;
use tokio::task::AbortHandle;

use super::Account;
use super::actor::{Actor, Cmd, Done, Reply};
use super::lifecycle;
use super::rooms::answer;
use crate::FfiError;
use crate::dto::account::{AccountPhase, Encryption, EncryptionFailure};
use crate::error::Refusal;

/// Commands of the encryption calls. No `Debug`: `Unlock` carries a
/// passphrase.
pub(crate) enum E2eCmd {
    /// `Account.encryption_unlock`.
    Unlock {
        passphrase: Zeroizing<String>,
        reply: Reply<()>,
    },
    /// `Account.encryption_passphrase`.
    Passphrase { reply: Reply<String> },
    /// `Account.encryption_passphrase_saved`.
    Saved { reply: Reply<()> },
    /// `Account.encryption_retry`.
    Retry { reply: Reply<()> },
    /// `Account.encryption_pending_passphrase`.
    Pending { reply: Reply<bool> },
}

/// Results of the manager's tasks, tagged with its generation.
pub(crate) enum E2eDone {
    /// A start ended; the failure's kind, if it failed.
    Started {
        generation: u64,
        failure: Option<StartFailure>,
    },
    /// The manager's state changed (`None`: events were lost; the state is
    /// read again all the same).
    Event {
        generation: u64,
        event: Option<E2eEvent>,
    },
    /// `submit_password` ended.
    Unlocked {
        generation: u64,
        result: Result<(), KeyError>,
        reply: Reply<()>,
    },
    /// `confirm_passphrase_saved` ended.
    Saved {
        generation: u64,
        result: Result<(), KeyError>,
        reply: Reply<()>,
    },
    /// The backoff of an automatic retry ran out.
    AutoRetry { generation: u64 },
    /// The E2E settings were fetched again (they were missing).
    Settings {
        epoch: u64,
        result: rocketchat::Result<Vec<Setting>>,
    },
}

/// A failed start: its kind, and whether it is retried by itself (a
/// failure of the secret store is not: each attempt may ask the person to
/// unlock the device's storage again).
#[derive(Debug, Clone, Copy)]
pub(crate) struct StartFailure {
    kind: E2eFailureKind,
    auto_retry: bool,
}

/// How a key operation ended, without any text of the error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyError {
    WrongPassphrase,
    /// The manager's state did not fit (it changed meanwhile).
    NotWaiting,
    /// The manager stopped meanwhile.
    Cancelled,
    Failed(E2eFailureKind),
}

impl From<E2eManagerError> for KeyError {
    fn from(e: E2eManagerError) -> Self {
        match e {
            E2eManagerError::WrongPassword
            | E2eManagerError::Crypto(rocketchat::e2e::E2eError::WrongPassword) => {
                Self::WrongPassphrase
            }
            E2eManagerError::NotReady => Self::NotWaiting,
            E2eManagerError::Cancelled => Self::Cancelled,
            other => Self::Failed(other.failure_kind()),
        }
    }
}

/// Work for the manager, taken in order by its worker.
enum Input {
    Load(Vec<Room>, Vec<Subscription>),
    Start,
    Room(Box<Room>),
    Sub(Box<Subscription>),
    Forget(String),
    Event(Box<SessionEvent>),
    Settings(E2eSettings),
}

/// The manager of the running session.
struct Running {
    mgr: E2eManager,
    input: mpsc::UnboundedSender<Input>,
    /// The worker and the event forwarder.
    tasks: [AbortHandle; 2],
    /// `SessionState::generation` of the session it was made for.
    session: u64,
}

/// The encryption part of the actor.
#[derive(Default)]
pub(super) struct E2eState {
    running: Option<Running>,
    /// Grows with every manager made and stopped: results of an older one
    /// are dropped.
    generation: u64,
    /// The settings last given to the manager.
    settings: Option<E2eSettings>,
    /// `Workspace::last_sync` seen by the last batch (a resync retries a
    /// failed start).
    seen_sync: Option<RcDate>,
    /// Failed starts in a row (backoff of the automatic retry).
    start_failures: u32,
    /// The timer of the automatic retry of a failed start.
    retry: Option<AbortHandle>,
    /// The last start failed on the secret store: only `encryption_retry`
    /// starts again.
    manual_retry_only: bool,
    /// Starts queued for the worker and starts it finished.
    starts_queued: u64,
    starts_done: u64,
    /// `encryption_retry` callers, answered once the start they queued (by
    /// its number) ended.
    retry_waiters: Vec<(u64, Reply<()>)>,
    /// The fetch of the E2E settings while they are unknown.
    settings_fetch: Option<AbortHandle>,
    settings_failures: u32,
}

/// The secret store the manager writes through: `set` holds the app's
/// `secret_writes` (on the blocking thread `E2eSecrets` runs it on, with no
/// other lock held) and refuses once the account has signed out since the
/// manager was made, so that a purge never leaves a key written after it
/// read its list (`login::store_token`'s rule). Reads and deletes pass
/// through.
pub(crate) struct GuardedStore {
    store: Arc<SwitchableStore>,
    writes: Arc<tokio::sync::Mutex<()>>,
    signouts: Arc<AtomicU64>,
    seen: u64,
}

impl GuardedStore {
    pub(crate) fn new(
        store: Arc<SwitchableStore>,
        writes: Arc<tokio::sync::Mutex<()>>,
        signouts: Arc<AtomicU64>,
    ) -> Self {
        let seen = signouts.load(Ordering::SeqCst);
        Self {
            store,
            writes,
            signouts,
            seen,
        }
    }
}

impl SecretStore for GuardedStore {
    fn get(&self, key: &str) -> rustket_core::secrets::Result<Option<String>> {
        self.store.get(key)
    }

    fn set(&self, key: &str, value: &str) -> rustket_core::secrets::Result<()> {
        // A blocking thread (`E2eSecrets`): the async lock is waited for here.
        let _writing = self.writes.blocking_lock();
        if self.signouts.load(Ordering::SeqCst) != self.seen {
            return Err(SecretError::Keyring(
                "the account signed out; the secret is not stored".to_owned(),
            ));
        }
        self.store.set(key, value)
    }

    fn delete(&self, key: &str) -> rustket_core::secrets::Result<()> {
        self.store.delete(key)
    }

    fn list_entries(
        &self,
    ) -> rustket_core::secrets::Result<Option<std::collections::BTreeMap<String, String>>> {
        self.store.list_entries()
    }
}

/// Delay before the next automatic attempt after `failures` failures in a
/// row: 5 s, doubling, at most 5 min (the desktop's).
fn backoff(failures: u32) -> Duration {
    let secs = 5u64.saturating_mul(1 << failures.min(6));
    Duration::from_secs(secs.min(300))
}

/// The first step of `Actor::after_batch`: a manager whose session is gone
/// stops; one is made once everything it needs is there; a running one is
/// fed with the batch's changed rooms and settings. Then the E2E settings
/// are fetched again while unknown.
pub(super) fn after_batch(actor: &mut Actor) {
    let stale = actor.e2e.running.as_ref().is_some_and(|r| {
        !actor.is_signed_in()
            || actor.session.handle.is_none()
            || r.session != actor.session.generation
    });
    if stale {
        stop(actor);
    }
    if actor.e2e.running.is_some() {
        feed(actor);
    } else {
        start(actor);
    }
    actor.e2e.seen_sync = actor.ws.last_sync();
    fetch_settings(actor);
}

/// Makes the manager when the account is signed in, the session is up, the
/// first sync is in, the app is not suspended and the secret store is open.
fn start(actor: &mut Actor) {
    let Some(uid) = actor.credentials.as_ref().map(|c| c.user_id.clone()) else {
        return;
    };
    let Some(rest) = actor.session.handle.as_ref().map(|h| h.rest().clone()) else {
        return;
    };
    if actor.ws.last_sync().is_none() || lifecycle::is_suspended(actor) {
        return;
    }
    let Some((store, writes)) = actor
        .with_app(|app| app.secrets.store().map(|s| (s, app.secret_writes.clone())))
        .flatten()
    else {
        return;
    };
    let store: Arc<dyn SecretStore> = Arc::new(GuardedStore::new(
        store,
        writes,
        actor.shared.signouts.clone(),
    ));
    let settings = E2eSettings::from_settings(actor.ws.settings());
    let mgr = E2eManager::new(
        rest,
        store,
        &actor.sid,
        &uid,
        settings.clone(),
        E2eConfig {
            server_url: Some(actor.url.clone()),
            ..Default::default()
        },
    );
    actor.ws.set_e2e(Some(mgr.clone()));
    let (rooms, subs): (Vec<Room>, Vec<Subscription>) = {
        let entries = || actor.ws.rooms().values().filter(|e| !e.is_service_room());
        (
            entries().filter_map(|e| e.room.clone()).collect(),
            entries().filter_map(|e| e.sub.clone()).collect(),
        )
    };
    let (input, rx) = mpsc::unbounded_channel();
    let _ = input.send(Input::Load(rooms, subs));
    let st = &mut actor.e2e;
    st.generation += 1;
    st.settings = Some(settings);
    let generation = st.generation;
    // Subscribed before the first input is taken: no event is missed.
    let events = mgr.subscribe();
    let worker =
        tokio::spawn(work(mgr.clone(), rx, actor.done_tx.clone(), generation)).abort_handle();
    let forward = tokio::spawn(forward(events, actor.done_tx.clone(), generation)).abort_handle();
    st.running = Some(Running {
        mgr,
        input,
        tasks: [worker, forward],
        session: actor.session.generation,
    });
    queue_start(actor);
    tracing::debug!(server = %actor.sid, "end-to-end encryption started");
}

/// Feeds the running manager: settings that changed (a start when
/// `E2E_Enable` turned on), a start again after a resync while it failed,
/// and every room and subscription the batch changed or removed.
fn feed(actor: &mut Actor) {
    let now = E2eSettings::from_settings(actor.ws.settings());
    let mut starts = 0;
    if actor.e2e.settings.as_ref() != Some(&now) {
        let was_enabled = actor.e2e.settings.as_ref().is_some_and(|s| s.enabled);
        send(actor, Input::Settings(now.clone()));
        if now.enabled && !was_enabled {
            // Turned on at runtime (§11.12): load or create the keys.
            starts += 1;
        }
        actor.e2e.settings = Some(now);
    }
    let failed = actor
        .e2e
        .running
        .as_ref()
        .is_some_and(|r| matches!(r.mgr.account_state(), AccountE2eState::Error(_)));
    if failed && !actor.e2e.manual_retry_only && actor.ws.last_sync() != actor.e2e.seen_sync {
        starts += 1;
    }
    let changed: Vec<String> = actor.ws.pending_changes().rooms.iter().cloned().collect();
    for rid in changed {
        let input = match actor.ws.room(&rid) {
            // Rustket's service room holds no messages: no keys.
            Some(e) if e.is_service_room() => continue,
            Some(e) => {
                if let Some(r) = &e.room {
                    let r = Input::Room(Box::new(r.clone()));
                    send(actor, r);
                }
                match &actor.ws.room(&rid).and_then(|e| e.sub.clone()) {
                    Some(sub) => Input::Sub(Box::new(sub.clone())),
                    None => continue,
                }
            }
            None => Input::Forget(rid),
        };
        send(actor, input);
    }
    if starts > 0 {
        queue_start(actor);
    }
}

fn send(actor: &Actor, input: Input) {
    if let Some(r) = &actor.e2e.running {
        let _ = r.input.send(input);
    }
}

/// Queues a start of the running manager; returns its number.
fn queue_start(actor: &mut Actor) -> u64 {
    if actor.e2e.running.is_some() {
        send(actor, Input::Start);
        actor.e2e.starts_queued += 1;
    }
    actor.e2e.starts_queued
}

/// A room key request of the session (`{rid}/e2e.keyRequest`): the manager
/// hands the room's key to the members waiting for it.
pub(super) fn key_request(actor: &Actor, ev: &SessionEvent) {
    if RoomE2eKeyRequest::from_event(ev).is_some() {
        send(actor, Input::Event(Box::new(ev.clone())));
    }
}

/// Stops the manager (`session::stop`, and after the session's handle went):
/// in-flight operations end at the manager's checks, its tasks are aborted,
/// a scheduled retry and the settings fetch stop, and `encryption_retry`
/// callers still waiting get `NotConnected` (`NotSignedIn` once signed out).
pub(super) fn stop(actor: &mut Actor) {
    let st = &mut actor.e2e;
    let had = stop_running(st);
    if had {
        actor.ws.set_e2e(None);
        tracing::debug!(server = %actor.sid, "end-to-end encryption stopped");
    }
    let st = &mut actor.e2e;
    if let Some(t) = st.settings_fetch.take() {
        t.abort();
    }
    st.settings = None;
    st.start_failures = 0;
    st.manual_retry_only = false;
    st.starts_queued = 0;
    st.starts_done = 0;
    st.settings_failures = 0;
    let waiters = std::mem::take(&mut st.retry_waiters);
    let e = gone(actor);
    for (_, reply) in waiters {
        answer(actor, reply, Err(e.clone()));
    }
}

/// Stops the running manager and its tasks; whether one ran. No await, no
/// log: also the actor's destructor.
fn stop_running(st: &mut E2eState) -> bool {
    if let Some(t) = st.retry.take() {
        t.abort();
    }
    let Some(r) = st.running.take() else {
        return false;
    };
    r.mgr.stop();
    for t in r.tasks {
        t.abort();
    }
    st.generation += 1;
    true
}

/// The actor ends: the manager stops (its store is the core's `Arc`; no
/// foreign object is dropped here).
pub(super) fn on_drop(st: &mut E2eState) {
    stop_running(st);
    if let Some(t) = st.settings_fetch.take() {
        t.abort();
    }
}

/// The error of a call made while no manager runs.
fn gone(actor: &Actor) -> FfiError {
    if actor.is_signed_in() {
        FfiError::NotConnected
    } else {
        FfiError::NotSignedIn
    }
}

/// The running manager, or why a call cannot be made now.
fn manager(actor: &Actor) -> Result<E2eManager, FfiError> {
    actor
        .e2e
        .running
        .as_ref()
        .map(|r| r.mgr.clone())
        .ok_or_else(|| gone(actor))
}

fn not_waiting() -> FfiError {
    FfiError::Refused {
        refusal: Refusal::EncryptionNotWaiting,
    }
}

/// A failure as an error of a call: its kind, never the error's text.
fn failure_error(kind: E2eFailureKind) -> FfiError {
    match kind {
        E2eFailureKind::Network => FfiError::Network {
            reason: "the server could not be reached".to_owned(),
        },
        E2eFailureKind::Server => FfiError::Server {
            reason: "the server did not accept the request".to_owned(),
        },
        E2eFailureKind::Storage => FfiError::internal("the secure storage failed"),
        E2eFailureKind::KeysUnusable => FfiError::internal("the encryption keys cannot be used"),
        E2eFailureKind::Internal => FfiError::internal("end-to-end encryption failed"),
    }
}

fn key_result(r: Result<(), KeyError>) -> Result<(), FfiError> {
    match r {
        Ok(()) => Ok(()),
        Err(KeyError::WrongPassphrase) => Err(FfiError::Refused {
            refusal: Refusal::EncryptionPassphraseWrong,
        }),
        Err(KeyError::NotWaiting) => Err(not_waiting()),
        Err(KeyError::Cancelled) => Err(FfiError::Cancelled),
        Err(KeyError::Failed(kind)) => Err(failure_error(kind)),
    }
}

pub(super) fn handle(actor: &mut Actor, cmd: E2eCmd) {
    match cmd {
        E2eCmd::Unlock { passphrase, reply } => {
            let mgr = match manager(actor) {
                Ok(m) => m,
                Err(e) => return answer(actor, reply, Err(e)),
            };
            if !matches!(mgr.account_state(), AccountE2eState::EnterPassword { .. }) {
                return answer(actor, reply, Err(not_waiting()));
            }
            let (tx, generation) = (actor.done_tx.clone(), actor.e2e.generation);
            // A task of its own: a caller that leaves never stops it.
            tokio::spawn(async move {
                let result = mgr.submit_password(&passphrase).await;
                drop(passphrase);
                let result = result.map_err(KeyError::from);
                let _ = tx.send(Done::E2e(E2eDone::Unlocked {
                    generation,
                    result,
                    reply,
                }));
            });
        }
        E2eCmd::Passphrase { reply } => {
            let r = manager(actor).and_then(|mgr| {
                if mgr.account_state() != AccountE2eState::SavePassword {
                    return Err(not_waiting());
                }
                mgr.pending_passphrase()
                    .map(|p| p.as_str().to_owned())
                    .ok_or_else(not_waiting)
            });
            answer(actor, reply, r);
        }
        E2eCmd::Saved { reply } => {
            let mgr = match manager(actor) {
                Ok(m) => m,
                Err(e) => return answer(actor, reply, Err(e)),
            };
            if mgr.account_state() != AccountE2eState::SavePassword {
                return answer(actor, reply, Err(not_waiting()));
            }
            let (tx, generation) = (actor.done_tx.clone(), actor.e2e.generation);
            tokio::spawn(async move {
                let result = mgr.confirm_passphrase_saved().await.map_err(KeyError::from);
                let _ = tx.send(Done::E2e(E2eDone::Saved {
                    generation,
                    result,
                    reply,
                }));
            });
        }
        E2eCmd::Retry { reply } => {
            let mgr = match manager(actor) {
                Ok(m) => m,
                Err(e) => return answer(actor, reply, Err(e)),
            };
            if !matches!(mgr.account_state(), AccountE2eState::Error(_)) {
                return answer(actor, reply, Err(not_waiting()));
            }
            let st = &mut actor.e2e;
            st.start_failures = 0;
            st.manual_retry_only = false;
            if let Some(t) = st.retry.take() {
                t.abort();
            }
            let n = queue_start(actor);
            actor.e2e.retry_waiters.push((n, reply));
        }
        E2eCmd::Pending { reply } => pending(actor, reply),
    }
}

/// `encryption_pending_passphrase`: the passphrase the manager holds, or
/// else the stored entry, read on a blocking thread in a task of its own (a
/// read error counts as waiting, so that the host warns).
fn pending(actor: &mut Actor, reply: Reply<bool>) {
    let uid = if actor.is_signed_in() {
        actor.credentials.as_ref().map(|c| c.user_id.clone())
    } else if matches!(
        actor.phase,
        AccountPhase::Restoring | AccountPhase::WaitingForSecrets
    ) {
        actor
            .with_app(|app| {
                app.config
                    .read(|c| c.server(&actor.sid).and_then(|e| e.user_id.clone()))
                    .ok()
                    .flatten()
            })
            .flatten()
    } else {
        None
    };
    let Some(uid) = uid else {
        return answer(actor, reply, Err(FfiError::NotSignedIn));
    };
    let in_memory = actor
        .e2e
        .running
        .as_ref()
        .and_then(|r| r.mgr.pending_passphrase());
    // Without a passphrase in memory the stored entry decides (as the
    // desktop's sign-out check), whatever state the manager is in.
    if let PendingPassphrase::Waiting(_) =
        status::pending_passphrase::<_, SecretError>(in_memory, None)
    {
        return answer(actor, reply, Ok(true));
    }
    let store = actor.with_app(|app| app.secrets.store()).flatten();
    // Not open, or the platform store failed and secrets are kept in memory
    // meanwhile: the entry cannot be read, so it counts as waiting.
    let Some(store) = store.filter(|s| !matches!(s.backend(), SecretBackend::MemoryForced)) else {
        return answer(actor, reply, Ok(true));
    };
    let store: Arc<dyn SecretStore> = store;
    let secrets = E2eSecrets::new(store, &actor.sid, &uid);
    tokio::spawn(async move {
        let stored = secrets.pending_passphrase().await;
        let waiting = !matches!(
            status::pending_passphrase(None, Some(stored)),
            PendingPassphrase::None
        );
        let _ = reply.send(Ok(waiting));
    });
}

pub(super) fn done(actor: &mut Actor, done: E2eDone) {
    match done {
        E2eDone::Started {
            generation,
            failure,
        } => {
            if generation != actor.e2e.generation {
                return;
            }
            started(actor, failure);
        }
        // The account's state is read from the manager when it is
        // published; the rooms' events are for the reading of the rows.
        E2eDone::Event { generation, event } => {
            if generation != actor.e2e.generation {
                return;
            }
            let kind = match &event {
                Some(E2eEvent::AccountState(_)) => "account",
                Some(E2eEvent::RoomState { .. }) => "room",
                Some(E2eEvent::KeysChanged { .. }) => "keys",
                None => "lagged",
            };
            tracing::trace!(server = %actor.sid, kind, "e2e event");
        }
        E2eDone::Unlocked {
            generation,
            result,
            reply,
        }
        | E2eDone::Saved {
            generation,
            result,
            reply,
        } => {
            let r = if generation == actor.e2e.generation {
                key_result(result)
            } else {
                Err(gone(actor))
            };
            answer(actor, reply, r);
        }
        E2eDone::AutoRetry { generation } => {
            if generation != actor.e2e.generation {
                return;
            }
            actor.e2e.retry = None;
            let failed = actor
                .e2e
                .running
                .as_ref()
                .is_some_and(|r| matches!(r.mgr.account_state(), AccountE2eState::Error(_)));
            if failed && !actor.e2e.manual_retry_only {
                queue_start(actor);
            }
        }
        E2eDone::Settings { epoch, result } => {
            actor.e2e.settings_fetch = None;
            if epoch != actor.epoch {
                return;
            }
            match result {
                Ok(list) => {
                    for setting in list {
                        actor
                            .ws
                            .apply_setting(rustket_core::Change::Updated, setting);
                    }
                    actor.e2e.settings_failures = if E2eSettings::loaded(actor.ws.settings()) {
                        0
                    } else {
                        actor.e2e.settings_failures.saturating_add(1)
                    };
                }
                Err(_) => {
                    tracing::debug!(server = %actor.sid, "E2E settings not available");
                    actor.e2e.settings_failures = actor.e2e.settings_failures.saturating_add(1);
                }
            }
        }
    }
}

/// A start ended: a failure is retried with backoff unless the secret store
/// failed; the `encryption_retry` callers of the starts done are answered.
fn started(actor: &mut Actor, failure: Option<StartFailure>) {
    actor.e2e.starts_done += 1;
    let failed = actor
        .e2e
        .running
        .as_ref()
        .is_some_and(|r| matches!(r.mgr.account_state(), AccountE2eState::Error(_)));
    match failure {
        Some(f) if failed => {
            tracing::warn!(server = %actor.sid, kind = ?f.kind, "end-to-end encryption failed to start");
            actor.e2e.manual_retry_only = !f.auto_retry;
            if f.auto_retry {
                schedule_retry(actor);
            }
        }
        Some(_) => {}
        None => {
            actor.e2e.start_failures = 0;
            actor.e2e.manual_retry_only = false;
        }
    }
    let done = actor.e2e.starts_done;
    let (ready, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut actor.e2e.retry_waiters)
        .into_iter()
        .partition(|(n, _)| *n <= done);
    actor.e2e.retry_waiters = waiting;
    for (_, reply) in ready {
        answer(actor, reply, Ok(()));
    }
}

fn schedule_retry(actor: &mut Actor) {
    if actor.e2e.retry.is_some() {
        return;
    }
    let delay = backoff(actor.e2e.start_failures);
    actor.e2e.start_failures = actor.e2e.start_failures.saturating_add(1);
    let (tx, generation) = (actor.done_tx.clone(), actor.e2e.generation);
    let timer = actor.timers.spawn(async move {
        tokio::time::sleep(delay).await;
        let _ = tx.send(Done::E2e(E2eDone::AutoRetry { generation }));
    });
    actor.e2e.retry = Some(timer);
}

/// While the E2E settings are unknown (`settings.public` failed during the
/// load, or the server does not publish them) and a manager runs, they are
/// fetched again with the desktop's backoff over the session's client.
fn fetch_settings(actor: &mut Actor) {
    if actor.e2e.running.is_none()
        || actor.e2e.settings_fetch.is_some()
        || E2eSettings::loaded(actor.ws.settings())
    {
        return;
    }
    let Some(rest) = actor.session.handle.as_ref().map(|h| h.rest().clone()) else {
        return;
    };
    let delay = backoff(actor.e2e.settings_failures);
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    let task = tokio::spawn(async move {
        tokio::time::sleep(delay).await;
        let result = rest.settings_public_by_ids(&E2E_SETTING_IDS).await;
        let _ = tx.send(Done::E2e(E2eDone::Settings { epoch, result }));
    });
    actor.e2e.settings_fetch = Some(task.abort_handle());
}

/// The manager's worker: takes its inputs in order and awaits the manager.
async fn work(
    mgr: E2eManager,
    mut rx: mpsc::UnboundedReceiver<Input>,
    tx: mpsc::UnboundedSender<Done>,
    generation: u64,
) {
    while let Some(input) = rx.recv().await {
        match input {
            Input::Load(rooms, subs) => mgr.load(&rooms, &subs).await,
            Input::Start => {
                let failure = mgr.start().await.err().map(|e| StartFailure {
                    kind: e.failure_kind(),
                    auto_retry: !matches!(e, E2eManagerError::Secret(_)),
                });
                let _ = tx.send(Done::E2e(E2eDone::Started {
                    generation,
                    failure,
                }));
            }
            Input::Room(r) => mgr.update_room(&r).await,
            Input::Sub(s) => mgr.update_subscription(&s).await,
            Input::Forget(rid) => {
                let room = Room {
                    id: rid,
                    t: RoomType::Private,
                    ..Default::default()
                };
                mgr.handle_event(&SessionEvent::RoomChanged {
                    kind: ChangeKind::Removed,
                    room: Box::new(room),
                })
                .await;
            }
            Input::Event(ev) => {
                mgr.handle_event(&ev).await;
            }
            Input::Settings(s) => mgr.set_settings(s),
        }
    }
}

/// Forwards the manager's events to the actor (which then publishes).
async fn forward(
    mut events: tokio::sync::broadcast::Receiver<E2eEvent>,
    tx: mpsc::UnboundedSender<Done>,
    generation: u64,
) {
    use tokio::sync::broadcast::error::RecvError;
    loop {
        let event = match events.recv().await {
            Ok(e) => Some(e),
            Err(RecvError::Lagged(_)) => None,
            Err(RecvError::Closed) => return,
        };
        if tx
            .send(Done::E2e(E2eDone::Event { generation, event }))
            .is_err()
        {
            return;
        }
    }
}

/// The account's encryption as the snapshot shows it.
pub(super) fn encryption(actor: &Actor) -> Encryption {
    if !actor.is_signed_in() {
        return Encryption::Off;
    }
    let loaded = E2eSettings::loaded(actor.ws.settings());
    let enabled = E2eSettings::from_settings(actor.ws.settings()).enabled;
    let off = loaded && !enabled;
    let Some(r) = &actor.e2e.running else {
        return if off {
            Encryption::Off
        } else {
            Encryption::Loading
        };
    };
    let (state, kind) = r.mgr.account_state_with_failure();
    match state {
        AccountE2eState::Disabled if off => Encryption::Off,
        AccountE2eState::Disabled | AccountE2eState::LoadingKeys => Encryption::Loading,
        AccountE2eState::DisabledReadOnly => Encryption::ReadOnly,
        AccountE2eState::EnterPassword { .. } if off => Encryption::Off,
        AccountE2eState::EnterPassword { failed } => {
            Encryption::PassphraseNeeded { last_wrong: failed }
        }
        AccountE2eState::SavePassword | AccountE2eState::Ready if off => Encryption::ReadOnly,
        AccountE2eState::SavePassword => Encryption::PassphraseToSave,
        AccountE2eState::Ready => Encryption::Ready,
        AccountE2eState::Error(_) => Encryption::Failed {
            failure: match kind.unwrap_or(E2eFailureKind::Internal) {
                E2eFailureKind::Network => EncryptionFailure::Network,
                E2eFailureKind::Server => EncryptionFailure::Server,
                E2eFailureKind::Storage => EncryptionFailure::Storage,
                E2eFailureKind::KeysUnusable => EncryptionFailure::KeysUnusable,
                E2eFailureKind::Internal => EncryptionFailure::Internal,
            },
            retrying: actor.e2e.retry.is_some(),
        },
    }
}

/// Whether the snapshot warns of an unprotected connection.
pub(super) fn insecure(actor: &Actor, encryption: Encryption) -> bool {
    encryption != Encryption::Off && status::insecure_url(actor.url.url())
}

#[uniffi::export]
impl Account {
    /// Unlocks the account's encryption keys with the person's encryption
    /// passphrase, while `AccountSnapshot.encryption` is `PassphraseNeeded`.
    /// Returns once the keys are unlocked and `state()` shows `Ready`. A
    /// wrong passphrase is `Refused { EncryptionPassphraseWrong }`, with the
    /// state already `PassphraseNeeded { last_wrong: true }`. In another
    /// state `Refused { EncryptionNotWaiting }`; `NotSignedIn`; `NotConnected`
    /// while no session runs (suspended, offline, starting); `Cancelled`
    /// when the session stopped meanwhile (ask again once it is back);
    /// `Network`, `Server` or `Internal` when the unlock failed otherwise
    /// (fixed texts). The unlock runs to its end even when the caller stops
    /// waiting. The passphrase is never stored, logged or shown.
    pub async fn encryption_unlock(&self, passphrase: String) -> Result<(), FfiError> {
        let passphrase = Zeroizing::new(passphrase);
        self.ask(|reply| Cmd::E2e(E2eCmd::Unlock { passphrase, reply }))
            .await
    }

    /// The passphrase generated for the person's new keys, while
    /// `AccountSnapshot.encryption` is `PassphraseToSave`: show it once for
    /// the person to save, keep it only while it is shown, and copy it only
    /// as sensitive. `Refused { EncryptionNotWaiting }` in another state;
    /// `NotSignedIn`; `NotConnected` while no session runs.
    pub async fn encryption_passphrase(&self) -> Result<String, FfiError> {
        self.ask(|reply| Cmd::E2e(E2eCmd::Passphrase { reply }))
            .await
    }

    /// The person saved the generated passphrase: this device forgets it
    /// and the state becomes `Ready`. Returns once `state()` shows it.
    /// `Refused { EncryptionNotWaiting }` unless the state is
    /// `PassphraseToSave`; `NotSignedIn`; `NotConnected`; `Internal` when
    /// the secure storage could not delete it (the state stays). Runs to
    /// its end even when the caller stops waiting.
    pub async fn encryption_passphrase_saved(&self) -> Result<(), FfiError> {
        self.ask(|reply| Cmd::E2e(E2eCmd::Saved { reply })).await
    }

    /// Loads the keys again after `Failed`: returns once that attempt ended
    /// and `state()` shows how (`Failed` again, or the state it reached).
    /// `Refused { EncryptionNotWaiting }` in another state; `NotSignedIn`;
    /// `NotConnected` while no session runs (also when the session stops
    /// before the attempt ended).
    pub async fn encryption_retry(&self) -> Result<(), FfiError> {
        self.ask(|reply| Cmd::E2e(E2eCmd::Retry { reply })).await
    }

    /// Whether a generated passphrase still waits to be saved: ask before
    /// `logout` or `Rustket.remove_server`, which delete it with the keys
    /// (warn first, and show it with `encryption_passphrase` while the state
    /// is `PassphraseToSave`). Reads the device's secure storage when the
    /// keys are not loaded; `true` when it cannot be read. Works while
    /// signed in, `Restoring` and `WaitingForSecrets`; `NotSignedIn`
    /// otherwise.
    pub async fn encryption_pending_passphrase(&self) -> Result<bool, FfiError> {
        self.ask(|reply| Cmd::E2e(E2eCmd::Pending { reply })).await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use rustket_core::secrets::{MemoryStore, SecretBackend};

    fn guarded() -> (GuardedStore, Arc<AtomicU64>, Arc<tokio::sync::Mutex<()>>) {
        let store = Arc::new(SwitchableStore::new(
            Box::new(MemoryStore::new()),
            SecretBackend::Memory,
            None,
        ));
        let (signouts, writes) = (Arc::new(AtomicU64::new(3)), Arc::default());
        let g = GuardedStore::new(store, Arc::clone(&writes), signouts.clone());
        (g, signouts, writes)
    }

    /// A write after a sign-out since the store was made stores nothing;
    /// reads and deletes still pass.
    #[test]
    fn a_write_after_a_sign_out_is_refused() {
        let (g, signouts, _) = guarded();
        g.set("k", "v1").unwrap();
        assert_eq!(g.get("k").unwrap().as_deref(), Some("v1"));
        signouts.fetch_add(1, Ordering::SeqCst);
        assert!(g.set("k2", "v2").is_err());
        assert_eq!(g.get("k2").unwrap(), None);
        g.delete("k").unwrap();
        assert_eq!(g.get("k").unwrap(), None);
    }

    /// A write waits while `secret_writes` is held (a purge reading its list
    /// and deleting), and a sign-out counted meanwhile refuses it.
    #[test]
    fn a_write_waits_for_the_purge_and_sees_its_sign_out() {
        let (g, signouts, writes) = guarded();
        let held = writes.clone().try_lock_owned().unwrap();
        let g = Arc::new(g);
        let writer = {
            let g = g.clone();
            std::thread::spawn(move || g.set("k", "v"))
        };
        // A fixed wait only bounds the window in which the write must not
        // happen.
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(g.get("k").unwrap(), None, "written past the lock");
        signouts.fetch_add(1, Ordering::SeqCst);
        drop(held);
        assert!(writer.join().unwrap().is_err());
        assert_eq!(g.get("k").unwrap(), None);
    }

    #[test]
    fn backoff_grows_to_five_minutes() {
        assert_eq!(backoff(0), Duration::from_secs(5));
        assert_eq!(backoff(1), Duration::from_secs(10));
        assert_eq!(backoff(30), Duration::from_secs(300));
    }

    #[test]
    fn key_errors_carry_no_text() {
        let e = KeyError::from(E2eManagerError::Rest(rocketchat::Error::Api {
            status: 400,
            error: Some("server words".into()),
            error_type: None,
            message: Some("server words".into()),
            details: None,
        }));
        assert_eq!(e, KeyError::Failed(E2eFailureKind::Server));
        let ffi = key_result(Err(e)).unwrap_err();
        assert!(!format!("{ffi:?} {ffi}").contains("server words"));
        assert_eq!(
            KeyError::from(E2eManagerError::WrongPassword),
            KeyError::WrongPassphrase
        );
    }
}
