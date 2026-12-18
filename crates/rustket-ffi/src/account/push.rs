//! The registration of the device's push token (`Rustket.set_push_token`)
//! with the account's server, and its state (`AccountSnapshot.push`).
//!
//! The actor reads the app's token when told it changed and keeps it with
//! what it registered under this login. Rules:
//! - at every session start (the first sync of the session that completes,
//!   when the server's settings are known), with a token and `Push_enable`
//!   not off: register, unless this login registered the same token less
//!   than an hour ago in this process (the monotonic clock);
//! - a token that differs from the registered one: register at once with a
//!   session, otherwise at the next session start;
//! - one request in flight per account (a registration or a removal); a
//!   token that changed meanwhile is registered after it; an answer of an
//!   earlier login (another epoch) changes nothing;
//! - a failure: one more attempt [`RETRY_DELAY`] later while the session
//!   lives, then at the next session start; a 401 or 403 is not retried in
//!   the session; a failure of a request sent in an earlier session changes
//!   nothing;
//! - a cleared token: a registered one is removed from the server once, best
//!   effort, with a session (none without: the server forgets it with the
//!   login); a registration that succeeds for a token cleared or replaced
//!   while it was in flight is removed again the same way;
//! - a sign-out sends nothing (the server removes the login's record); the
//!   registered mark goes with the login ([`workspace_replaced`]);
//! - after a registration, once per session, `push.info` for the gateway
//!   hint; its failure leaves the hint as it was.
//!
//! Requests run in spawned tasks that post a [`PushDone`]; the client is the
//! account's (`session::client`), used only with a session that completed a
//! sync, not while suspended and not for a cleartext server the host does
//! not allow. Nothing of the token reaches a log line or the state.

use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::oneshot;

use rocketchat::RestClient;
use rocketchat::rest::{PushInfo, PushTokenRemoved};

use super::actor::{Actor, Cmd, Done};
use super::{lifecycle, view};
use crate::dto::push::{PushState, PushStatus};
use crate::error::ErrorInfo;
use crate::push::DeviceToken;
use crate::{Account, FfiError};

/// The wait before the one retry of a failed registration in a session.
pub(crate) const RETRY_DELAY: Duration = Duration::from_secs(60);
/// A session start does not register again a token this login registered
/// this recently.
pub(crate) const FRESH_FOR: Duration = Duration::from_secs(60 * 60);
/// The public setting that says whether the server sends pushes.
const PUSH_ENABLE: &str = "Push_enable";

/// A command of this area.
pub(crate) enum PushCmd {
    /// The app's token was set or cleared: read it again; the reply goes
    /// once the state that shows it is published.
    TokenChanged(Option<oneshot::Sender<()>>),
    /// The facade's tests: moves this account's push clock forward.
    TestAdvanceClock(Duration),
    /// The facade's tests: the delay of the retry.
    TestRetryDelay(Duration),
}

/// The end of a request of this area, or its retry timer.
pub(crate) enum PushDone {
    Registered {
        epoch: u64,
        seq: u64,
        /// The session generation it was sent in.
        generation: u64,
        result: rocketchat::Result<()>,
    },
    Removed {
        epoch: u64,
        seq: u64,
        result: rocketchat::Result<PushTokenRemoved>,
    },
    Info {
        epoch: u64,
        result: rocketchat::Result<PushInfo>,
    },
    Retry {
        epoch: u64,
        generation: u64,
        seq: u64,
    },
}

/// What this login registered, and when (the push clock).
struct Mark {
    token: Arc<DeviceToken>,
    at: Instant,
}

enum Job {
    Register(Arc<DeviceToken>),
    Remove,
}

struct Busy {
    seq: u64,
    job: Job,
}

/// The account's side. No `Debug`: it holds the token.
pub(super) struct PushAcct {
    /// The app's token as the actor last read it.
    token: Option<Arc<DeviceToken>>,
    /// The token this login registered last, and when.
    registered: Option<Mark>,
    /// The session start asked for a registration.
    due: bool,
    /// The request in flight.
    busy: Option<Busy>,
    /// A token registered after it was cleared or replaced: removed from the
    /// server with this session, or not at all.
    stale: Option<Arc<DeviceToken>>,
    /// Numbers the requests and the retry timers.
    next: u64,
    /// The session generation whose start was handled.
    session: Option<u64>,
    /// The session's one retry was used.
    retried: bool,
    /// After a failure: nothing until the retry's timer or the next session
    /// start (or another token).
    held: bool,
    /// A 401 or 403 in this session: no more attempts in it.
    refused: bool,
    /// The last attempt for the current token failed.
    failed: bool,
    /// The retry timer armed, by number.
    retry: Option<u64>,
    /// The session generation `push.info` was asked in.
    info_session: Option<u64>,
    official: Option<bool>,
    /// Added to the monotonic clock (the facade's tests).
    clock: Duration,
    /// Replaces [`RETRY_DELAY`] (the facade's tests).
    retry_delay: Option<Duration>,
}

impl PushAcct {
    pub(super) fn new(token: Option<Arc<DeviceToken>>) -> Self {
        Self {
            token,
            registered: None,
            due: false,
            busy: None,
            stale: None,
            next: 0,
            session: None,
            retried: false,
            held: false,
            refused: false,
            failed: false,
            retry: None,
            info_session: None,
            official: None,
            clock: Duration::ZERO,
            retry_delay: None,
        }
    }

    fn now(&self) -> Instant {
        Instant::now() + self.clock
    }

    /// Whether this login registered the current token.
    fn current(&self) -> bool {
        match (&self.registered, &self.token) {
            (Some(m), Some(t)) => m.token.same(t),
            _ => false,
        }
    }
}

pub(super) fn handle(actor: &mut Actor, cmd: PushCmd) {
    match cmd {
        PushCmd::TokenChanged(reply) => {
            token_changed(actor);
            actor.publish_state();
            if let Some(reply) = reply {
                let _ = reply.send(());
            }
        }
        PushCmd::TestAdvanceClock(by) => actor.push.clock += by,
        PushCmd::TestRetryDelay(d) => actor.push.retry_delay = Some(d),
    }
}

fn token_changed(actor: &mut Actor) {
    // Once the `Rustket` is gone nothing is read (and nothing removed).
    let Some(token) = actor.with_app(|app| app.push.token()) else {
        return;
    };
    let same = match (&token, &actor.push.token) {
        (Some(a), Some(b)) => a.same(b),
        (None, None) => true,
        _ => false,
    };
    if same {
        return;
    }
    let p = &mut actor.push;
    p.token = token;
    p.failed = false;
    p.held = false;
    p.retry = None;
    drive(actor);
}

/// A sync of the current session completed: the first one is the session's
/// start for this area.
pub(super) fn session_synced(actor: &mut Actor) {
    let generation = actor.session.generation;
    if actor.push.session == Some(generation) {
        return;
    }
    let now = actor.push.now();
    let p = &mut actor.push;
    p.session = Some(generation);
    p.retried = false;
    p.held = false;
    p.refused = false;
    p.retry = None;
    let fresh = p.current()
        && p.registered
            .as_ref()
            .is_some_and(|m| now.saturating_duration_since(m.at) < FRESH_FOR);
    p.due = !fresh;
    drive(actor);
}

/// The workspace is replaced (a sign-in, a sign-out): what this login
/// registered and every request's answer go with it.
pub(super) fn workspace_replaced(actor: &mut Actor) {
    let p = &mut actor.push;
    let (token, clock, retry_delay) = (p.token.take(), p.clock, p.retry_delay);
    *p = PushAcct {
        clock,
        retry_delay,
        ..PushAcct::new(token)
    };
}

/// The client to send with now: signed in, a session whose start was
/// handled (a sync of it completed), not suspended, the server allowed.
fn sendable(actor: &Actor) -> Option<RestClient> {
    // The suspension check stays although a suspension also ends the
    // session: the rule "nothing while suspended" does not rest on it.
    if !view::is_loaded(actor)
        || lifecycle::is_suspended(actor)
        || actor.push.session != Some(actor.session.generation)
        || actor.check_cleartext().is_err()
    {
        return None;
    }
    actor.rest.clone()
}

fn server_off(actor: &Actor) -> bool {
    actor.ws.settings().bool(PUSH_ENABLE) == Some(false)
}

/// Starts what is due, when nothing is in flight.
fn drive(actor: &mut Actor) {
    if actor.push.busy.is_some() || !actor.is_signed_in() {
        return;
    }
    let Some(rest) = sendable(actor) else {
        // No session now: nothing is sent (best effort; after a sign-out
        // the server forgets the token with the login, after a suspension
        // it keeps it).
        actor.push.stale = None;
        if actor.push.token.is_none() {
            actor.push.registered = None;
        }
        return;
    };
    if let Some(stale) = actor.push.stale.take() {
        remove(actor, rest, &stale);
        return;
    }
    match actor.push.token.clone() {
        None => {
            if let Some(mark) = actor.push.registered.take() {
                remove(actor, rest, &mark.token);
            }
        }
        Some(token) => {
            let p = &actor.push;
            if p.held || p.refused || (p.current() && !p.due) || server_off(actor) {
                return;
            }
            register(actor, rest, token);
        }
    }
}

fn begin(actor: &mut Actor, job: Job) -> u64 {
    actor.push.next += 1;
    let seq = actor.push.next;
    actor.push.busy = Some(Busy { seq, job });
    seq
}

fn register(actor: &mut Actor, rest: RestClient, token: Arc<DeviceToken>) {
    actor.push.due = false;
    let seq = begin(actor, Job::Register(token.clone()));
    let (tx, epoch, generation) = (actor.done_tx.clone(), actor.epoch, actor.session.generation);
    tokio::spawn(async move {
        let result = rest
            .push_token_register(token.kind.into(), &token.value, &token.app_name)
            .await;
        drop(token);
        let _ = tx.send(Done::Push(PushDone::Registered {
            epoch,
            seq,
            generation,
            result,
        }));
    });
}

fn remove(actor: &mut Actor, rest: RestClient, token: &Arc<DeviceToken>) {
    let seq = begin(actor, Job::Remove);
    let (tx, epoch, token) = (actor.done_tx.clone(), actor.epoch, token.clone());
    tokio::spawn(async move {
        let result = rest.push_token_remove(&token.value).await;
        drop(token);
        let _ = tx.send(Done::Push(PushDone::Removed { epoch, seq, result }));
    });
}

/// `push.info`, once per session.
fn read_info(actor: &mut Actor, rest: RestClient) {
    let generation = actor.session.generation;
    if actor.push.info_session == Some(generation) {
        return;
    }
    actor.push.info_session = Some(generation);
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    tokio::spawn(async move {
        let result = rest.push_info().await;
        let _ = tx.send(Done::Push(PushDone::Info { epoch, result }));
    });
}

/// Takes the request in flight when `epoch` and `seq` name it.
fn finish(actor: &mut Actor, epoch: u64, seq: u64) -> Option<Job> {
    if epoch != actor.epoch || actor.push.busy.as_ref().is_none_or(|b| b.seq != seq) {
        return None;
    }
    actor.push.busy.take().map(|b| b.job)
}

/// A 401 or 403: not retried in the session.
fn refused(e: &rocketchat::Error) -> bool {
    use rocketchat::Error as E;
    e.is_unauthorized()
        || matches!(
            e,
            E::Api { status: 403, .. } | E::Status { status: 403, .. }
        )
}

pub(super) fn done(actor: &mut Actor, done: PushDone) {
    match done {
        PushDone::Registered {
            epoch,
            seq,
            generation,
            result,
        } => {
            let Some(Job::Register(token)) = finish(actor, epoch, seq) else {
                return;
            };
            registered(actor, token, generation, result);
        }
        PushDone::Removed { epoch, seq, result } => {
            if finish(actor, epoch, seq).is_none() {
                return;
            }
            match result {
                Ok(PushTokenRemoved::Removed) => {
                    tracing::debug!(server = %actor.sid, "push token removed");
                }
                Ok(PushTokenRemoved::NoneThere) => {
                    tracing::debug!(server = %actor.sid, "push token was not registered");
                }
                Err(e) => {
                    let kind = ErrorInfo::from(&FfiError::of_action(&e)).kind;
                    tracing::debug!(server = %actor.sid, ?kind, "push token removal failed");
                }
            }
            drive(actor);
        }
        PushDone::Info { epoch, result } => {
            if epoch != actor.epoch {
                return;
            }
            match result {
                Ok(info) => {
                    if let Some(official) = info.default_push_gateway {
                        actor.push.official = Some(official);
                    }
                }
                Err(e) => {
                    let kind = ErrorInfo::from(&FfiError::of_action(&e)).kind;
                    tracing::debug!(server = %actor.sid, ?kind, "push info not read");
                }
            }
        }
        PushDone::Retry {
            epoch,
            generation,
            seq,
        } => {
            // The generation check stays although a suspension aborts the
            // timers: a timer must not lift a later session's hold.
            let p = &mut actor.push;
            if epoch != actor.epoch
                || generation != actor.session.generation
                || p.retry != Some(seq)
            {
                return;
            }
            p.retry = None;
            p.held = false;
            drive(actor);
        }
    }
}

fn registered(
    actor: &mut Actor,
    token: Arc<DeviceToken>,
    generation: u64,
    result: rocketchat::Result<()>,
) {
    let still = actor.push.token.as_ref().is_some_and(|t| t.same(&token));
    match result {
        Ok(()) => {
            tracing::debug!(server = %actor.sid, "push token registered");
            if !still {
                // Cleared or replaced meanwhile: taken off the server again
                // (`drive`).
                actor.push.registered = None;
                actor.push.stale = Some(token);
            } else {
                let at = actor.push.now();
                actor.push.registered = Some(Mark { token, at });
                actor.push.failed = false;
                if generation == actor.session.generation
                    && let Some(rest) = sendable(actor)
                {
                    read_info(actor, rest);
                }
            }
        }
        Err(e) => {
            let kind = ErrorInfo::from(&FfiError::of_action(&e)).kind;
            tracing::debug!(server = %actor.sid, ?kind, "push token registration failed");
            if still {
                failed(actor, generation, refused(&e));
            }
        }
    }
    drive(actor);
}

/// A registration of the current token sent in session `generation` failed.
/// One of an earlier session changes nothing: the current session's start
/// decides.
fn failed(actor: &mut Actor, generation: u64, refused: bool) {
    if generation != actor.session.generation {
        return;
    }
    let p = &mut actor.push;
    p.failed = true;
    p.held = true;
    // The retry registers again also the token this login registered.
    p.due = true;
    if refused {
        p.refused = true;
        return;
    }
    if p.retried {
        return;
    }
    p.retried = true;
    p.next += 1;
    let seq = p.next;
    p.retry = Some(seq);
    let delay = p.retry_delay.unwrap_or(RETRY_DELAY);
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    actor.timers.spawn(async move {
        tokio::time::sleep(delay).await;
        let _ = tx.send(Done::Push(PushDone::Retry {
            epoch,
            generation,
            seq,
        }));
    });
}

/// `AccountSnapshot.push`.
pub(super) fn state(actor: &Actor) -> PushState {
    let p = &actor.push;
    let status = if p.token.is_none() {
        PushStatus::NoToken
    } else if actor.is_signed_in() && server_off(actor) {
        PushStatus::ServerOff
    } else if p.failed && p.busy.is_none() {
        PushStatus::Failed
    } else if p.current() {
        PushStatus::Registered
    } else {
        PushStatus::Waiting
    };
    PushState {
        status,
        official_gateway: p.official,
    }
}

/// For the facade's own tests (Rust only, not exported to the apps).
impl Account {
    /// Moves this account's push clock forward by `by` (the hour after
    /// which a session start registers the same token again).
    #[doc(hidden)]
    pub fn advance_push_clock_for_tests(&self, by: Duration) {
        let _ = self.send(Cmd::Push(PushCmd::TestAdvanceClock(by)));
    }

    /// Replaces the 60 s before a failed registration's retry.
    #[doc(hidden)]
    pub fn set_push_retry_delay_for_tests(&self, delay: Duration) {
        let _ = self.send(Cmd::Push(PushCmd::TestRetryDelay(delay)));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll, Wake, Waker};

    use rustket_core::ServerId;
    use tokio::sync::oneshot;

    use super::{PushCmd, handle};
    use crate::account::AccountShared;
    use crate::account::actor::tests::{app, bare_actor};
    use crate::dto::push::{PushStatus, PushTokenKind};

    /// Reads the account's published push status when the reply wakes it
    /// (a oneshot's send wakes its receiver on the sending thread).
    struct SeenAtReply {
        shared: Arc<AccountShared>,
        seen: Mutex<Option<PushStatus>>,
    }

    impl Wake for SeenAtReply {
        fn wake(self: Arc<Self>) {
            self.wake_by_ref();
        }

        fn wake_by_ref(self: &Arc<Self>) {
            let status = self.shared.state.get().map(|s| s.push.status);
            *self.seen.lock().unwrap() = status;
        }
    }

    /// The token command's reply goes only once the state that shows the
    /// token is published. Seen red with the handler's own publish removed,
    /// and with the reply sent before the token is read.
    #[test]
    fn the_reply_follows_the_published_state() {
        let (rk, app, _listener) = app();
        let (mut actor, _cmd) = bare_actor(&app, ServerId("s1".into()), "http://127.0.0.1:1");
        actor.publish_state();
        futures::executor::block_on(rk.set_push_token(
            PushTokenKind::Fcm,
            "tok-a".to_owned(),
            "app".to_owned(),
        ))
        .unwrap();
        assert_eq!(
            actor.shared.state.get().map(|s| s.push.status),
            Some(PushStatus::NoToken)
        );
        let see = Arc::new(SeenAtReply {
            shared: actor.shared.clone(),
            seen: Mutex::new(None),
        });
        let waker = Waker::from(see.clone());
        let (tx, mut rx) = oneshot::channel();
        assert!(
            Pin::new(&mut rx)
                .poll(&mut Context::from_waker(&waker))
                .is_pending()
        );
        handle(&mut actor, PushCmd::TokenChanged(Some(tx)));
        assert!(matches!(
            Pin::new(&mut rx).poll(&mut Context::from_waker(&waker)),
            Poll::Ready(Ok(()))
        ));
        assert_eq!(*see.seen.lock().unwrap(), Some(PushStatus::Waiting));
    }
}
