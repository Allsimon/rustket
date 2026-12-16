//! Helpers of the tests of the search of every room (`tests/search_all.rs`):
//! the mock's `rocketchatSearch.getProvider` and `rocketchatSearch.search`
//! routes over `method.call` (answers scripted per room), `chat.search`, a
//! few rooms with distinct activity times, and an observer of the search.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

use rustket_ffi::{
    Account, FfiError, MessageSearch, MessageSearchObserver, MessageSearchSnapshot,
    SearchClosedReason, SearchPhase,
};
use serde_json::{Value, json};

use super::account::{online, wait_until};
use super::find::serve_rooms;
use super::mock_rc::{MockRc, Reply, UID, WAIT, fixture, method_path};
use super::rooms::{BOB, Setup, T0, call, iso, room, setup_with, sub};

pub const PROVIDER: &str = "rocketchatSearch.getProvider";
pub const SEARCH: &str = "rocketchatSearch.search";
pub const CHAT_SEARCH: &str = "/api/v1/chat.search";

/// The rooms of these tests, most recently active first: [`B`], [`A`],
/// [`C`]; [`E`] is end-to-end encrypted.
pub const A: &str = "r-alpha";
pub const B: &str = "r-beta";
pub const C: &str = "r-gamma";
pub const E: &str = "r-secret";

/// The name of one of the rooms (what the room list shows, and `in:`
/// takes): "alpha-room" for [`A`].
pub fn name(rid: &str) -> String {
    format!("{}-room", rid.trim_start_matches("r-"))
}

/// The display name of one of the rooms (its `fname`): "Room Alpha" for
/// [`A`].
pub fn title(rid: &str) -> String {
    let name = rid.trim_start_matches("r-");
    let mut c = name.chars();
    let first = c
        .next()
        .map(|f| f.to_uppercase().collect::<String>())
        .unwrap_or_default();
    format!("Room {first}{}", c.as_str())
}

/// The time of the last message of each room of [`rooms`].
fn activity(rid: &str) -> i64 {
    match rid {
        B => T0 + 30_000,
        A => T0 + 20_000,
        C => T0 + 10_000,
        _ => T0,
    }
}

/// The subscriptions and rooms of these tests: [`A`], [`B`], [`C`], [`E`]
/// and `extra` more channels named `r-x000`…, active before them.
pub fn rooms(extra: usize) -> (Vec<Value>, Vec<Value>) {
    let mut subs = Vec::new();
    let mut all = Vec::new();
    for rid in [A, B, C, E] {
        let t = if rid == E { "p" } else { "c" };
        let mut s = sub(rid, t, 0, None);
        s["name"] = json!(name(rid));
        s["fname"] = json!(title(rid));
        subs.push(s);
        let mut extra = json!({"lm": iso(activity(rid)), "name": name(rid), "fname": title(rid)});
        if rid == E {
            extra["encrypted"] = json!(true);
        }
        all.push(room(rid, t, extra));
    }
    for i in 0..extra {
        let rid = format!("r-x{i:03}");
        subs.push(sub(&rid, "c", 0, None));
        all.push(room(
            &rid,
            "c",
            json!({"lm": iso(T0 - 1_000 * (i as i64 + 1))}),
        ));
    }
    (subs, all)
}

/// The provider's answer: the default provider, with or without its
/// server-wide search (the fixture captured from the dev server).
pub fn provider(global: bool) -> Reply {
    let body = fixture("method_call_search_provider.json");
    let body = if global {
        body.replace(
            "\\\"GlobalSearchEnabled\\\":false",
            "\\\"GlobalSearchEnabled\\\":true",
        )
    } else {
        body
    };
    Reply::raw(200, "application/json", body)
}

/// Another provider than the default one: searched with `chat.search`.
pub fn other_provider() -> Reply {
    Reply::method_result(json!({"key": "chatpalProvider", "settings": {}}))
}

/// A message as `rocketchatSearch.search` returns it (DDP dates).
pub fn doc(rid: &str, id: &str, ts: i64, text: &str) -> Value {
    json!({
        "_id": id, "rid": rid, "msg": text, "ts": {"$date": ts},
        "_updatedAt": {"$date": ts},
        "u": {"_id": BOB, "username": "bob", "name": "Bob"},
        "r": {"name": rid.trim_start_matches("r-"), "t": "c"},
    })
}

/// `n` messages of `rid`, newest first, ids `{rid}-h{i}`, the newest at
/// `t0 + n - 1` seconds.
pub fn docs_of(rid: &str, n: usize, t0: i64) -> Vec<Value> {
    (0..n)
        .rev()
        .map(|i| {
            doc(
                rid,
                &format!("{rid}-h{i:05}"),
                t0 + i as i64 * 1000,
                "found",
            )
        })
        .collect()
}

/// A `rocketchatSearch.search` answer of `docs`.
pub fn found(docs: Vec<Value>) -> Reply {
    Reply::method_result(json!({"message": {"docs": docs}}))
}

/// A `chat.search` answer of `messages`.
pub fn chat_page(messages: Vec<Value>) -> Reply {
    Reply::json(200, json!({"messages": messages, "success": true}))
}

/// One request of a search, as the mock read it.
#[derive(Clone, Debug)]
pub struct Asked {
    /// The room asked; empty for a server-wide search.
    pub rid: String,
    pub text: String,
    /// The limit (`rocketchatSearch.search`) or count (`chat.search`).
    pub limit: u64,
    pub at: Instant,
}

/// Answers scripted per room: a room's queue, then the default answer.
#[derive(Default)]
pub struct PerRoom {
    queues: Mutex<HashMap<String, VecDeque<Reply>>>,
    default: Mutex<Option<Reply>>,
}

impl PerRoom {
    /// The answer to the next request of `rid` (`""`: the server-wide one).
    pub fn push(&self, rid: &str, reply: Reply) {
        self.queues
            .lock()
            .unwrap()
            .entry(rid.to_owned())
            .or_default()
            .push_back(reply);
    }

    pub fn set_default(&self, reply: Reply) {
        *self.default.lock().unwrap() = Some(reply);
    }

    fn next(&self, rid: &str, empty: impl FnOnce() -> Reply) -> Reply {
        let queued = self
            .queues
            .lock()
            .unwrap()
            .get_mut(rid)
            .and_then(VecDeque::pop_front);
        queued
            .or_else(|| self.default.lock().unwrap().clone())
            .unwrap_or_else(empty)
    }
}

/// The routes of the search of every room.
pub struct Routes {
    /// `rocketchatSearch.getProvider`: queued answers, then `provider(false)`.
    pub provider: Arc<Mutex<VecDeque<Reply>>>,
    /// `rocketchatSearch.search`, by room (`""` for the server-wide one).
    pub search: Arc<PerRoom>,
    /// `chat.search`, by room.
    pub chat: Arc<PerRoom>,
}

impl Routes {
    pub fn install(mock: &MockRc) -> Self {
        let provider: Arc<Mutex<VecDeque<Reply>>> = Arc::default();
        let p = provider.clone();
        mock.route_fn("POST", &method_path(PROVIDER), move |_| {
            p.lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| self::provider(false))
        });
        let search: Arc<PerRoom> = Arc::default();
        let s = search.clone();
        mock.route_fn("POST", &method_path(SEARCH), move |r| {
            let frame = r.method_frame();
            let rid = frame["params"][1]["rid"].as_str().unwrap_or_default();
            s.next(rid, || found(Vec::new()))
        });
        let chat: Arc<PerRoom> = Arc::default();
        let c = chat.clone();
        mock.route_fn("GET", CHAT_SEARCH, move |r| {
            let rid = r.query_param("roomId").unwrap_or_default();
            c.next(&rid, || chat_page(Vec::new()))
        });
        Self {
            provider,
            search,
            chat,
        }
    }

    /// The provider's next answer.
    pub fn push_provider(&self, reply: Reply) {
        self.provider.lock().unwrap().push_back(reply);
    }
}

/// The `rocketchatSearch.search` requests so far, in order.
pub fn searches(mock: &MockRc) -> Vec<Asked> {
    mock.requests_to("POST", &method_path(SEARCH))
        .iter()
        .map(|r| {
            let frame = r.method_frame();
            let p = &frame["params"];
            Asked {
                rid: p[1]["rid"].as_str().unwrap_or_default().to_owned(),
                text: p[0].as_str().unwrap_or_default().to_owned(),
                limit: p[2]["limit"].as_u64().unwrap_or_default(),
                at: r.at,
            }
        })
        .collect()
}

/// The `chat.search` requests so far, in order.
pub fn chat_searches(mock: &MockRc) -> Vec<Asked> {
    mock.requests_to("GET", CHAT_SEARCH)
        .iter()
        .map(|r| {
            let p = |k: &str| r.query_param(k).unwrap_or_default();
            Asked {
                rid: p("roomId"),
                text: p("searchText"),
                limit: p("count").parse().unwrap_or_default(),
                at: r.at,
            }
        })
        .collect()
}

/// The provider's lookups so far.
pub fn lookups(mock: &MockRc) -> usize {
    mock.requests_to("POST", &method_path(PROVIDER)).len()
}

/// A signed-in account with the rooms of [`rooms`] (`extra` more) and the
/// routes; `prepare` scripts the routes before the login.
pub fn setup_search(name: &str, extra: usize, prepare: impl FnOnce(&Routes)) -> (Setup, Routes) {
    let mut routes = None;
    let s = setup_with(name, |mock| {
        let (subs, all) = rooms(extra);
        serve_rooms(mock, subs, all);
        let r = Routes::install(mock);
        prepare(&r);
        routes = Some(r);
    });
    (s, routes.unwrap())
}

/// What a search observer received, in order.
#[derive(Default)]
pub struct SearchSeen {
    pub snapshots: Vec<MessageSearchSnapshot>,
    pub closed: Vec<SearchClosedReason>,
}

#[derive(Default)]
pub struct SearchRec {
    pub seen: Mutex<SearchSeen>,
    pub changed: Condvar,
}

impl SearchRec {
    pub fn new() -> Arc<Self> {
        Arc::default()
    }

    fn record(&self, f: impl FnOnce(&mut SearchSeen)) {
        f(&mut self.seen.lock().unwrap());
        self.changed.notify_all();
    }

    /// Waits (at most [`WAIT`]) until `f` finds something in what was seen.
    pub fn wait<R>(&self, what: &str, f: impl Fn(&SearchSeen) -> Option<R>) -> R {
        let deadline = Instant::now() + WAIT;
        let mut seen = self.seen.lock().unwrap();
        loop {
            if let Some(r) = f(&seen) {
                return r;
            }
            let left = deadline
                .checked_duration_since(Instant::now())
                .unwrap_or_else(|| {
                    let last = seen.snapshots.last().map(|s| {
                        format!(
                            "{:?} {}/{} failed {} hits {}",
                            s.phase, s.rooms_done, s.rooms_total, s.rooms_failed, s.hits_total
                        )
                    });
                    panic!("timed out waiting for {what}; last snapshot: {last:?}")
                });
            seen = self.changed.wait_timeout(seen, left).unwrap().0;
        }
    }

    /// The newest snapshot matching `pred`, waited for.
    pub fn wait_snapshot(
        &self,
        what: &str,
        pred: impl Fn(&MessageSearchSnapshot) -> bool,
    ) -> MessageSearchSnapshot {
        self.wait(what, |s| {
            s.snapshots.iter().rev().find(|x| pred(x)).cloned()
        })
    }

    pub fn closed(&self) -> Vec<SearchClosedReason> {
        self.seen.lock().unwrap().closed.clone()
    }

    pub fn count(&self) -> usize {
        self.seen.lock().unwrap().snapshots.len()
    }
}

impl MessageSearchObserver for SearchRec {
    fn on_search(&self, snapshot: MessageSearchSnapshot) -> Result<(), FfiError> {
        self.record(|s| s.snapshots.push(snapshot));
        Ok(())
    }

    fn on_closed(&self, reason: SearchClosedReason) -> Result<(), FfiError> {
        self.record(|s| s.closed.push(reason));
        Ok(())
    }
}

pub fn open_search(
    account: &Arc<Account>,
    obs: &Arc<SearchRec>,
) -> Result<Arc<MessageSearch>, FfiError> {
    let (a, o) = (account.clone(), obs.clone());
    call("open_message_search", async move {
        a.open_message_search(o).await
    })
}

pub fn set_query(search: &Arc<MessageSearch>, text: &str) -> Result<u64, FfiError> {
    let (s, t) = (search.clone(), text.to_owned());
    call("set_query", async move { s.set_query(t).await })
}

/// The snapshot of query `serial` once it is over (`Done` or `Stopped`).
pub fn wait_over(obs: &SearchRec, serial: u64) -> MessageSearchSnapshot {
    obs.wait_snapshot("the search over", |s| {
        s.serial == serial && matches!(s.phase, SearchPhase::Done | SearchPhase::Stopped { .. })
    })
}

/// The ids of a snapshot's groups.
pub fn group_rids(s: &MessageSearchSnapshot) -> Vec<&str> {
    s.groups.iter().map(|g| g.rid.as_str()).collect()
}

/// Waits until the mock has read `n` `rocketchatSearch.search` requests.
pub fn wait_searches(mock: &MockRc, n: usize) -> Vec<Asked> {
    wait_until("the search requests", || searches(mock).len() >= n);
    searches(mock)
}

/// The user of the mock (for messages of the user's own).
pub fn me() -> (&'static str, &'static str) {
    (UID, "alice")
}

/// A search observer that counts how often it was dropped (released).
pub struct Counted {
    pub rec: Arc<SearchRec>,
    drops: Arc<AtomicUsize>,
}

impl Counted {
    /// The observer, what it records and its drop count.
    pub fn new() -> (Arc<Self>, Arc<SearchRec>, Arc<AtomicUsize>) {
        let rec = SearchRec::new();
        let drops = Arc::new(AtomicUsize::new(0));
        let c = Arc::new(Self {
            rec: rec.clone(),
            drops: drops.clone(),
        });
        (c, rec, drops)
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::SeqCst);
    }
}

impl MessageSearchObserver for Counted {
    fn on_search(&self, snapshot: MessageSearchSnapshot) -> Result<(), FfiError> {
        self.rec.on_search(snapshot)
    }

    fn on_closed(&self, reason: SearchClosedReason) -> Result<(), FfiError> {
        self.rec.on_closed(reason)
    }
}

pub fn open_counted(account: &Arc<Account>, obs: &Arc<Counted>) -> Arc<MessageSearch> {
    let (a, o) = (account.clone(), obs.clone());
    call("open_message_search", async move {
        a.open_message_search(o).await
    })
    .unwrap()
}

pub fn suspend(s: &Setup) {
    let rk = s.rk.clone();
    call("suspend", async move { rk.suspend().await }).unwrap();
}

/// Resumes the app and waits until the account is online again.
pub fn resume(s: &Setup) {
    let states = s.rec.seen.lock().unwrap().states.len();
    s.rk.resume();
    s.rec.wait("online again", |x| {
        x.states[states..].iter().find(|st| online(st)).cloned()
    });
}

/// Refuses the session's socket and closes the live one: waits until the
/// account is no longer online (REST still answers).
pub fn go_offline(s: &Setup) {
    let states = s.rec.seen.lock().unwrap().states.len();
    s.mock.refuse_websocket(true);
    s.mock.kill();
    s.rec.wait("offline", |x| {
        x.states[states..].iter().find(|st| !online(st)).cloned()
    });
}

/// Whether `x` is query `serial` stopped for want of a client.
pub fn not_connected(x: &MessageSearchSnapshot, serial: u64) -> bool {
    x.serial == serial
        && x.phase
            == SearchPhase::Stopped {
                why: rustket_ffi::SearchStop::NotConnected,
            }
}
