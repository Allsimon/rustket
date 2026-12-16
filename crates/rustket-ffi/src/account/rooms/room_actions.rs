//! The room actions of a room's handle: `Room.set_favorite`, `Room.hide` and
//! `Room.leave` (the core's `RoomAction::run`: `rooms.favorite`,
//! `rooms.hide`, `rooms.leave`), offered by the desktop's rule
//! (`room_action_allowed`).
//!
//! They are writes, so they are actor commands that run to their end
//! whatever the caller does: the actor checks the call, the request runs in
//! a task of its own and posts its end back, and the reply waits in
//! `RoomsState::answers` until the state that shows the action is published
//! (`set_favorite`: the user's subscription carries the mark; `hide`: the
//! subscription is closed or gone; `leave`: it is gone). The server's
//! subscription change normally arrives on the session's stream within
//! moments of its answer, before or after it: the action is done once both
//! are in ([`check`], where the workspace's changes are published). When
//! the change has not arrived [`ACTION_WAIT`] after the server's answer, or
//! the app is suspended (no session brings it), the facade applies what the
//! server confirmed to its own copy of the subscription, when that copy is
//! still the one the request started from, and answers; the next sync
//! replaces it with the server's. When a newer copy came meanwhile, that
//! copy (the server's later word) stays and the call answers `Ok`. The
//! server's "already hidden" and "not in the room" answers change nothing on
//! the server, so no change will come: they are applied at once.
//!
//! One action of a room at a time: a call while one runs is answered with
//! it when it is the same action and nothing waits behind it, and otherwise
//! waits and runs after the ones before it (checked again then, its handle
//! too: `UnknownRoom` once the room is gone). A sign-out answers every call
//! `NotSignedIn`, the account's end `AccountStopped`; a request already sent
//! still reaches the server.

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use rocketchat::{RcDate, RestClient};
use rustket_core::Change;
use rustket_core::room_details::{RoomAction, room_action_allowed};
use tokio::task::AbortHandle;

use super::super::Account;
use super::super::actor::{Actor, Cmd, Done, Reply};
use super::super::lifecycle;
use super::{RoomCmd, RoomDone, answer, handle_of};
use crate::FfiError;
use crate::error::Refusal;

/// How long an action the server carried out waits for its subscription
/// change before the facade applies it itself.
const ACTION_WAIT: Duration = Duration::from_secs(5);

/// Ends of this area's requests and waits.
pub(crate) enum ActionDone {
    /// The request `seq` of room `rid` ended.
    Ended {
        epoch: u64,
        seq: u64,
        rid: String,
        result: rocketchat::Result<()>,
    },
    /// The wait of the run `seq` of room `rid` is over.
    WaitOver { epoch: u64, seq: u64, rid: String },
}

/// The action running on each room, and the ones waiting behind it.
#[derive(Default)]
pub(in crate::account) struct Actions {
    runs: HashMap<String, Run>,
    /// How long a wait lasts: [`ACTION_WAIT`] unless the tests set one.
    wait: Option<Duration>,
    /// Numbers the runs.
    next: u64,
}

/// A call waiting for its turn.
struct Asked {
    /// The handle it was made on: checked again at its turn.
    handle: u64,
    action: RoomAction,
    reply: Reply<()>,
}

/// The action running on a room: its request, then (the server carried it
/// out) the wait for its subscription change.
struct Run {
    seq: u64,
    action: RoomAction,
    /// The `_updatedAt` of the user's subscription when the request started:
    /// the copy the account may apply the action to.
    before: Option<RcDate>,
    /// The callers of this action.
    waiters: Vec<Reply<()>>,
    /// The server carried the action out: the run answers once the state
    /// shows it ([`check`]).
    confirmed: bool,
    /// The wait for the change, while it runs.
    timer: Option<Timer>,
    /// Other calls made meanwhile, run in turn after this one.
    queued: VecDeque<Asked>,
}

/// A wait's timer task, stopped when the run goes.
struct Timer(AbortHandle);

impl Drop for Timer {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// What the state says of `action` on `rid`: `Some(Ok)` once it shows it,
/// `Some(Err)` when it never will (a favourite of a room the user left
/// meanwhile), `None` while it does not.
fn shown(actor: &Actor, rid: &str, action: RoomAction) -> Option<Result<(), FfiError>> {
    let sub = actor.ws.subscription(rid);
    match action {
        RoomAction::Favorite(on) => match sub {
            None => Some(Err(FfiError::UnknownRoom)),
            Some(s) => (s.f == on).then_some(Ok(())),
        },
        RoomAction::Hide => sub.is_none_or(|s| !s.open).then_some(Ok(())),
        _ => sub.is_none().then_some(Ok(())),
    }
}

/// The server carried out the run on `rid` and its change did not come
/// (in time, or at all): applies it to the workspace's copy of the user's
/// subscription when that copy is still the one the request started from;
/// when a newer copy came meanwhile, that copy stands and the run answers
/// `Ok`. [`check`] answers an applied run once the batch's changes are in.
fn settle(actor: &mut Actor, rid: &str, action: RoomAction) {
    let Some(before) = actor.rooms.actions.runs.get(rid).map(|r| r.before) else {
        return;
    };
    let Some(sub) = actor.ws.subscription(rid) else {
        return;
    };
    if sub.updated_at != before {
        return finish(actor, rid, Ok(()));
    }
    let mut sub = sub.clone();
    match action {
        RoomAction::Favorite(on) => {
            sub.f = on;
            actor.ws.apply_subscription(Change::Updated, sub);
        }
        RoomAction::Hide => {
            sub.open = false;
            actor.ws.apply_subscription(Change::Updated, sub);
        }
        _ => actor.ws.apply_subscription(Change::Removed, sub),
    }
}

/// The checks of an action on `rid` asked now: `None` when the state shows
/// it already (nothing to ask), else the client to ask with.
fn step(actor: &Actor, handle: u64, action: RoomAction) -> Result<Option<RestClient>, FfiError> {
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    let (rid, _) = handle_of(actor, handle)?;
    let rid = rid.as_str();
    // Gone in the batch that is still running: its handles end at its end.
    if actor.ws.room(rid).is_none() {
        return Err(FfiError::UnknownRoom);
    }
    if !room_action_allowed(&actor.ws, rid, action) {
        return Err(FfiError::Refused {
            refusal: Refusal::NotAllowed,
        });
    }
    if let Some(r) = shown(actor, rid, action) {
        return r.map(|()| None);
    }
    actor.check_cleartext()?;
    actor.rest.clone().ok_or(FfiError::NotConnected).map(Some)
}

/// `RoomCmd::Action`.
pub(super) fn start(actor: &mut Actor, handle: u64, action: RoomAction, reply: Reply<()>) {
    let rid = match handle_of(actor, handle) {
        Ok((rid, _)) => rid,
        Err(e) => return answer(actor, reply, Err(e)),
    };
    if !actor.is_signed_in() {
        return answer(actor, reply, Err(FfiError::NotSignedIn));
    }
    let asked = Asked {
        handle,
        action,
        reply,
    };
    if let Some(run) = actor.rooms.actions.runs.get_mut(&rid) {
        // The same action joins the run only when nothing waits behind it:
        // the calls keep their order (on, off, on ends on).
        if run.action == action && run.queued.is_empty() {
            run.waiters.push(asked.reply);
        } else {
            run.queued.push_back(asked);
        }
        return;
    }
    begin(actor, rid, VecDeque::from([asked]));
}

/// Runs the calls of `queue` on `rid` in turn, each unless its checks
/// answer it, until one runs.
fn begin(actor: &mut Actor, rid: String, mut queue: VecDeque<Asked>) {
    while let Some(a) = queue.pop_front() {
        match step(actor, a.handle, a.action) {
            Ok(Some(rest)) => return run(actor, rest, rid, a, queue),
            Ok(None) => answer(actor, a.reply, Ok(())),
            Err(e) => answer(actor, a.reply, Err(e)),
        }
    }
}

fn run(actor: &mut Actor, rest: RestClient, rid: String, asked: Asked, queued: VecDeque<Asked>) {
    let action = asked.action;
    let before = actor.ws.subscription(&rid).and_then(|s| s.updated_at);
    let a = &mut actor.rooms.actions;
    a.next += 1;
    let seq = a.next;
    a.runs.insert(
        rid.clone(),
        Run {
            seq,
            action,
            before,
            waiters: vec![asked.reply],
            confirmed: false,
            timer: None,
            queued,
        },
    );
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    tokio::spawn(async move {
        let result = action.run(rest, rid.clone()).await;
        let _ = tx.send(Done::Room(RoomDone::Action(ActionDone::Ended {
            epoch,
            seq,
            rid,
            result,
        })));
    });
}

pub(super) fn done(actor: &mut Actor, done: ActionDone) {
    match done {
        ActionDone::Ended {
            epoch,
            seq,
            rid,
            result,
        } => {
            if epoch == actor.epoch && is_run(actor, &rid, seq) {
                ended(actor, rid, result);
            }
        }
        ActionDone::WaitOver { epoch, seq, rid } => {
            if epoch == actor.epoch
                && is_run(actor, &rid, seq)
                && let Some(action) = confirmed(actor, &rid)
            {
                tracing::debug!(server = %actor.sid, rid, "a room action's change did not arrive in time");
                settle(actor, &rid, action);
            }
        }
    }
}

fn is_run(actor: &Actor, rid: &str, seq: u64) -> bool {
    actor
        .rooms
        .actions
        .runs
        .get(rid)
        .is_some_and(|r| r.seq == seq)
}

/// The action of the run on `rid` once the server carried it out.
fn confirmed(actor: &Actor, rid: &str) -> Option<RoomAction> {
    actor
        .rooms
        .actions
        .runs
        .get(rid)
        .filter(|r| r.confirmed)
        .map(|r| r.action)
}

/// The request of the run on `rid` ended.
fn ended(actor: &mut Actor, rid: String, result: rocketchat::Result<()>) {
    let Some(action) = actor.rooms.actions.runs.get(&rid).map(|r| r.action) else {
        return;
    };
    match result.map_err(|e| failure(action, &e)) {
        // Carried out (or already so on the server). [`check`] answers once
        // the state shows it, at the latest after this batch's changes.
        r @ (Ok(()) | Err(None)) => {
            let Some(run) = actor.rooms.actions.runs.get_mut(&rid) else {
                return;
            };
            run.confirmed = true;
            if shown(actor, &rid, action).is_some() {
                return;
            }
            // The server changed nothing ("already so": no change will
            // come), or no session brings the change now.
            if r.is_err() || lifecycle::is_suspended(actor) {
                return settle(actor, &rid, action);
            }
            let length = actor.rooms.actions.wait.unwrap_or(ACTION_WAIT);
            let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
            let Some(run) = actor.rooms.actions.runs.get_mut(&rid) else {
                return;
            };
            let seq = run.seq;
            let key = rid.clone();
            let timer = tokio::spawn(async move {
                tokio::time::sleep(length).await;
                let _ = tx.send(Done::Room(RoomDone::Action(ActionDone::WaitOver {
                    epoch,
                    seq,
                    rid: key,
                })));
            })
            .abort_handle();
            run.timer = Some(Timer(timer));
        }
        Err(Some(e)) => {
            tracing::debug!(server = %actor.sid, rid, error = %e, "a room action failed");
            finish(actor, &rid, Err(e));
        }
    }
}

/// The error of a failed action, `None` when the server's refusal says the
/// action holds already (a room hidden before, or one the user is not in).
fn failure(action: RoomAction, e: &rocketchat::Error) -> Option<FfiError> {
    match (action, e.api_error_code()) {
        (RoomAction::Hide, Some("error-room-already-hidden"))
        | (RoomAction::Leave, Some("error-user-not-in-room")) => None,
        (_, Some("error-room-not-found" | "error-invalid-room")) => Some(FfiError::UnknownRoom),
        // An archived room, or a favourite of a room the user is not in.
        (_, Some("error-room-archived" | "error-invalid-subscription")) => {
            Some(FfiError::Refused {
                refusal: Refusal::NotAllowed,
            })
        }
        _ => Some(FfiError::of_action(e)),
    }
}

/// Ends the run on `rid`: its callers get `r`, then the queued actions run.
fn finish(actor: &mut Actor, rid: &str, r: Result<(), FfiError>) {
    let Some(run) = actor.rooms.actions.runs.remove(rid) else {
        return;
    };
    for w in run.waiters {
        answer(actor, w, r.clone());
    }
    if !run.queued.is_empty() {
        begin(actor, rid.to_owned(), run.queued);
    }
}

/// Where the workspace's changes are published (after the rooms that left
/// the workspace ended their handles): a run the server carried out whose
/// change is in answers, after the batch is published. The actions queued
/// behind it start.
pub(super) fn check(actor: &mut Actor) {
    let due: Vec<(String, Result<(), FfiError>)> = actor
        .rooms
        .actions
        .runs
        .iter()
        .filter(|(_, r)| r.confirmed)
        .filter_map(|(rid, r)| shown(actor, rid, r.action).map(|s| (rid.clone(), s)))
        .collect();
    for (rid, r) in due {
        finish(actor, &rid, r);
    }
}

/// The app is suspended: no session brings a change now, so a run waiting
/// for one is settled ([`settle`]).
pub(super) fn suspended(actor: &mut Actor) {
    let due: Vec<(String, RoomAction)> = actor
        .rooms
        .actions
        .runs
        .iter()
        .filter(|(rid, r)| r.confirmed && shown(actor, rid, r.action).is_none())
        .map(|(rid, r)| (rid.clone(), r.action))
        .collect();
    for (rid, action) in due {
        settle(actor, &rid, action);
    }
}

/// The workspace is about to be replaced: every caller answers
/// `NotSignedIn` now; the results of the old workspace are dropped.
pub(super) fn workspace_replaced(actor: &mut Actor) {
    let runs = std::mem::take(&mut actor.rooms.actions.runs);
    for (_, run) in runs {
        let all = run
            .waiters
            .into_iter()
            .chain(run.queued.into_iter().map(|a| a.reply));
        for w in all.collect::<Vec<_>>() {
            answer(actor, w, Err(FfiError::NotSignedIn));
        }
    }
}

/// The facade's tests: the length of a wait.
pub(super) fn set_wait(actor: &mut Actor, wait: Duration) {
    actor.rooms.actions.wait = Some(wait);
}

// --- the exported calls -----------------------------------------------------

/// For the facade's own tests (Rust only, not exported to the apps).
impl Account {
    /// Sets how long a room action the server carried out waits for its
    /// subscription change before the facade applies it (five seconds by
    /// default).
    #[doc(hidden)]
    pub fn set_room_action_wait_for_tests(&self, wait: Duration) {
        let _ = self.send(Cmd::Room(RoomCmd::TestActionWait { wait }));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::account::actor::tests::{app, bare_actor};
    use crate::account::rooms;
    use rocketchat::Credentials;
    use rocketchat::models::{Room as RcRoom, Subscription};
    use rustket_core::ServerId;
    use serde_json::json;

    fn sub(rid: &str, f: bool) -> Subscription {
        sub_at(rid, f, 1_000)
    }

    /// The subscription as the server's copy of time `ms` has it.
    fn sub_at(rid: &str, f: bool, ms: i64) -> Subscription {
        serde_json::from_value(json!({
            "_id": format!("s-{rid}"), "rid": rid, "name": "r", "t": "c", "open": true,
            "f": f, "u": {"_id": "u1", "username": "me"}, "_updatedAt": {"$date": ms},
        }))
        .unwrap()
    }

    fn room(rid: &str) -> RcRoom {
        serde_json::from_value(json!({"_id": rid, "t": "c", "name": "r"})).unwrap()
    }

    fn running(
        actor: &mut Actor,
        rid: &str,
        action: RoomAction,
    ) -> tokio::sync::oneshot::Receiver<Result<(), FfiError>> {
        let (reply, rx) = tokio::sync::oneshot::channel();
        let before = actor.ws.subscription(rid).and_then(|s| s.updated_at);
        actor.rooms.actions.next += 1;
        let seq = actor.rooms.actions.next;
        actor.rooms.actions.runs.insert(
            rid.into(),
            Run {
                seq,
                action,
                before,
                waiters: vec![reply],
                confirmed: false,
                timer: None,
                queued: VecDeque::new(),
            },
        );
        rx
    }

    /// An action the server carried out answers only when the batch is
    /// flushed, after the state that shows it was published: at once when
    /// the change came first, else when it arrives; never from the result's
    /// handler.
    #[test]
    fn replies_wait_for_the_publish() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _rt = rt.enter();
        let (_rk, app, _listener) = app();
        let (mut actor, _cmd_tx) = bare_actor(&app, ServerId("s1".into()), "http://127.0.0.1:1");
        actor.credentials = Some(Credentials::new("u1", "token-1"));
        for rid in ["r-a", "r-b"] {
            actor.ws.apply_room(Change::Updated, room(rid));
            actor
                .ws
                .apply_subscription(Change::Updated, sub(rid, false));
        }
        // The change came first.
        let mut first = running(&mut actor, "r-a", RoomAction::Favorite(true));
        actor
            .ws
            .apply_subscription(Change::Updated, sub("r-a", true));
        let seq = actor.rooms.actions.runs["r-a"].seq;
        done(
            &mut actor,
            ActionDone::Ended {
                epoch: 0,
                seq,
                rid: "r-a".into(),
                result: Ok(()),
            },
        );
        rooms::flush(&mut actor);
        assert!(first.try_recv().is_err());
        check(&mut actor);
        assert!(first.try_recv().is_err());
        rooms::flush(&mut actor);
        assert_eq!(first.try_recv().unwrap(), Ok(()));
        // The answer came first: it waits for the change.
        let mut second = running(&mut actor, "r-b", RoomAction::Leave);
        let seq = actor.rooms.actions.runs["r-b"].seq;
        done(
            &mut actor,
            ActionDone::Ended {
                epoch: 0,
                seq,
                rid: "r-b".into(),
                result: Ok(()),
            },
        );
        check(&mut actor);
        rooms::flush(&mut actor);
        assert!(second.try_recv().is_err());
        actor
            .ws
            .apply_subscription(Change::Removed, sub("r-b", false));
        check(&mut actor);
        assert!(second.try_recv().is_err());
        rooms::flush(&mut actor);
        assert_eq!(second.try_recv().unwrap(), Ok(()));
        assert!(actor.rooms.actions.runs.is_empty());
    }

    /// The documented bound: five seconds after the server's answer.
    #[test]
    fn the_bound_is_five_seconds() {
        assert_eq!(ACTION_WAIT, Duration::from_secs(5));
        assert_eq!(Actions::default().wait, None);
    }

    /// At the bound the account applies what the server confirmed only to
    /// the copy of the subscription the request started from; a newer copy
    /// that came meanwhile (the server's later word) stays, and the call
    /// answers `Ok` all the same.
    #[test]
    fn the_bound_applies_only_to_the_copy_the_request_started_from() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _rt = rt.enter();
        let (_rk, app, _listener) = app();
        let (mut actor, _cmd_tx) = bare_actor(&app, ServerId("s1".into()), "http://127.0.0.1:1");
        actor.credentials = Some(Credentials::new("u1", "token-1"));
        for rid in ["r-a", "r-b"] {
            actor.ws.apply_room(Change::Updated, room(rid));
            actor
                .ws
                .apply_subscription(Change::Updated, sub_at(rid, false, 1_000));
        }
        let over = |actor: &mut Actor, rid: &str| {
            let seq = actor.rooms.actions.runs[rid].seq;
            for d in [
                ActionDone::Ended {
                    epoch: 0,
                    seq,
                    rid: rid.into(),
                    result: Ok(()),
                },
                ActionDone::WaitOver {
                    epoch: 0,
                    seq,
                    rid: rid.into(),
                },
            ] {
                done(actor, d);
            }
            check(actor);
            rooms::flush(actor);
        };
        // The copy the request started from: applied.
        let mut a = running(&mut actor, "r-a", RoomAction::Favorite(true));
        over(&mut actor, "r-a");
        assert_eq!(a.try_recv().unwrap(), Ok(()));
        assert!(actor.ws.subscription("r-a").unwrap().f);
        // A newer copy came (another client cleared the mark after this
        // one's change, which was lost): it stays.
        let mut b = running(&mut actor, "r-b", RoomAction::Favorite(true));
        actor
            .ws
            .apply_subscription(Change::Updated, sub_at("r-b", false, 2_000));
        over(&mut actor, "r-b");
        assert_eq!(b.try_recv().unwrap(), Ok(()));
        let kept = actor.ws.subscription("r-b").unwrap();
        assert!(!kept.f);
        assert_eq!(kept.updated_at, sub_at("r-b", false, 2_000).updated_at);
        assert!(actor.rooms.actions.runs.is_empty());
    }

    /// The stream's removal of the room and the running request's failure in
    /// one batch: the call queued behind it, answered before the batch's end
    /// ends the room's handles, is `UnknownRoom`.
    #[test]
    fn removed_and_failed_in_one_batch() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _rt = rt.enter();
        let (_rk, app, _listener) = app();
        let (mut actor, _cmd_tx) = bare_actor(&app, ServerId("s1".into()), "http://127.0.0.1:1");
        actor.credentials = Some(Credentials::new("u1", "token-1"));
        actor.ws.apply_room(Change::Updated, room("r-a"));
        actor
            .ws
            .apply_subscription(Change::Updated, sub("r-a", false));
        actor
            .rooms
            .handles
            .insert(7, crate::account::rooms::HandleOf::Room("r-a".into()));
        let _first = running(&mut actor, "r-a", RoomAction::Favorite(true));
        let (reply, mut queued) = tokio::sync::oneshot::channel();
        actor
            .rooms
            .actions
            .runs
            .get_mut("r-a")
            .unwrap()
            .queued
            .push_back(Asked {
                handle: 7,
                action: RoomAction::Hide,
                reply,
            });
        actor
            .ws
            .apply_subscription(Change::Removed, sub("r-a", false));
        let seq = actor.rooms.actions.runs["r-a"].seq;
        done(
            &mut actor,
            ActionDone::Ended {
                epoch: 0,
                seq,
                rid: "r-a".into(),
                result: Err(rocketchat::Error::Api {
                    status: 500,
                    error: None,
                    error_type: None,
                    message: None,
                    details: None,
                }),
            },
        );
        rooms::flush(&mut actor);
        assert_eq!(queued.try_recv().unwrap(), Err(FfiError::UnknownRoom));
    }

    /// The server's refusals by their code; an answer that says the action
    /// holds already is no failure.
    #[test]
    fn failures_by_code() {
        let api = |code: &str| rocketchat::Error::Api {
            status: 400,
            error: Some(format!("secret [{code}]")),
            error_type: Some(code.to_owned()),
            message: None,
            details: None,
        };
        assert_eq!(
            failure(RoomAction::Hide, &api("error-room-already-hidden")),
            None
        );
        assert_eq!(
            failure(RoomAction::Leave, &api("error-user-not-in-room")),
            None
        );
        assert_eq!(
            failure(RoomAction::Leave, &api("error-you-are-last-owner")),
            Some(FfiError::Refused {
                refusal: Refusal::LastOwner
            })
        );
        assert_eq!(
            failure(RoomAction::Leave, &api("error-not-allowed")),
            Some(FfiError::Refused {
                refusal: Refusal::NotAllowed
            })
        );
        assert_eq!(
            failure(
                RoomAction::Favorite(true),
                &api("error-invalid-subscription")
            ),
            Some(FfiError::Refused {
                refusal: Refusal::NotAllowed
            })
        );
        assert_eq!(
            failure(RoomAction::Leave, &api("error-room-archived")),
            Some(FfiError::Refused {
                refusal: Refusal::NotAllowed
            })
        );
        assert_eq!(
            failure(RoomAction::Hide, &api("error-room-not-found")),
            Some(FfiError::UnknownRoom)
        );
        assert_eq!(
            failure(
                RoomAction::Favorite(false),
                &api("error-room-already-hidden")
            ),
            Some(FfiError::Refused {
                refusal: Refusal::Other
            })
        );
    }
}
