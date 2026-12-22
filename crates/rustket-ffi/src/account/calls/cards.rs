//! What the account knows of the calls its rows show: a small cache of
//! `video-conference.info` for a phone, beside the core's
//! [`VideoConfStore`], with which it shares only the request budget. Rows
//! reported on screen ask ([`CallCards::look`]); a call nobody looks at
//! costs nothing. No I/O and no clock here: every method takes `now`.
//!
//! An entry keeps a call's [`CallCard`] with its texts bounded
//! ([`bounded`]), never the document. What a row shows changes only through
//! [`CallCards::finish`] and [`CallCards::refuse`], which say so: a question
//! asked again leaves the row as it is until an answer comes.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use rustket_core::videoconf::{
    CallCard, CallFace, CallState, INFO_RETRY, VerifyError, VideoConfStore,
};

use crate::dto::text::{MAX_ID_LEN, MAX_LABEL, label};

/// A look asks again when the last answer is older than this.
const LOOK_FRESH: Duration = Duration::from_secs(15);
/// Calls kept: the ones looked at longest ago go.
const MAX_CALLS: usize = 256;
/// The most recently looked at calls that a call's event and a new session
/// ask about; the others wait for the next look.
const RECENT: usize = 32;
/// An event asks no earlier than this after the call's last request.
const EVENT_PAUSE: Duration = Duration::from_secs(3);
/// A wake-up is at least this far away.
const MIN_WAKE: Duration = Duration::from_millis(50);

/// What a row shows of its call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CardState<'a> {
    /// No answer yet.
    Loading,
    /// Refused by the server, or the repetitions are spent.
    Unavailable,
    Card(&'a CallCard),
}

/// What is known of a call.
#[derive(Debug, PartialEq, Eq)]
enum Known {
    /// Not answered yet.
    Nothing,
    Card(CallCard),
    /// The server does not know the call or does not show it to the user.
    Refused,
    /// Never answered, and the repetitions are spent.
    Spent,
}

#[derive(Debug)]
struct Entry {
    known: Known,
    /// Orders the entries by their last look.
    looked: u64,
    /// The last request.
    asked: Option<Instant>,
    /// The last end of a request, whatever it was.
    answered: Option<Instant>,
    /// The number of the request in flight.
    in_flight: Option<u64>,
    /// To be asked, from then on.
    ask_at: Option<Instant>,
    /// Asked once more after the request in flight, from then on.
    again: Option<Instant>,
    /// To be asked at once under this number, for a join.
    check: Option<u64>,
    /// The call may have changed since the last request: the next look asks.
    old: bool,
    /// Passing failures since the last answer or start over.
    failures: usize,
}

impl Entry {
    fn new(looked: u64) -> Self {
        Self {
            known: Known::Nothing,
            looked,
            asked: None,
            answered: None,
            in_flight: None,
            ask_at: None,
            again: None,
            check: None,
            old: false,
            failures: 0,
        }
    }

    /// Ended: final, never asked again.
    fn ended(&self) -> bool {
        matches!(&self.known, Known::Card(c) if matches!(c.state, CallState::Ended { .. }))
    }

    /// Neither ended nor refused: events and new sessions may ask about it.
    fn open(&self) -> bool {
        !self.ended() && self.known != Known::Refused
    }

    fn busy(&self) -> bool {
        self.in_flight.is_some() || self.check.is_some()
    }
}

/// The calls of an account's rows (module doc).
#[derive(Debug, Default)]
pub(crate) struct CallCards {
    entries: HashMap<String, Entry>,
    looks: u64,
    /// Numbers the requests.
    next: u64,
}

impl CallCards {
    /// What a row with call `id` shows.
    pub(crate) fn state(&self, id: &str) -> CardState<'_> {
        match self.entries.get(id).map(|e| &e.known) {
            None | Some(Known::Nothing) => CardState::Loading,
            Some(Known::Refused | Known::Spent) => CardState::Unavailable,
            Some(Known::Card(c)) => CardState::Card(c),
        }
    }

    pub(super) fn has_ended(&self, id: &str) -> bool {
        self.entries.get(id).is_some_and(Entry::ended)
    }

    /// A row with call `id` is on screen: a call not known is to be asked,
    /// a known one again when its last answer is older than [`LOOK_FRESH`]
    /// or an event made it old, with its repetitions started over. Nothing
    /// for a call that ended, is asked now or is to be asked already.
    pub(super) fn look(&mut self, id: &str, now: Instant) {
        let e = self.touch(id, true);
        if e.ended() || e.busy() || e.ask_at.is_some() {
            return;
        }
        let stale = e
            .answered
            .is_none_or(|at| now.duration_since(at) >= LOOK_FRESH);
        if e.old || stale {
            e.ask_at = Some(now);
            e.failures = 0;
        }
    }

    /// The entry of `id`, made when there is none; `look` counts as a look
    /// at one that is there. Past [`MAX_CALLS`] the one looked at longest
    /// ago goes, never one in flight or to be checked, nor the new one.
    fn touch(&mut self, id: &str, look: bool) -> &mut Entry {
        self.looks += 1;
        let looks = self.looks;
        if !self.entries.contains_key(id) && self.entries.len() >= MAX_CALLS {
            let oldest = self
                .entries
                .iter()
                .filter(|(_, e)| !e.busy())
                .min_by_key(|(_, e)| e.looked)
                .map(|(id, _)| id.clone());
            if let Some(oldest) = oldest {
                self.entries.remove(&oldest);
            }
        }
        let e = self
            .entries
            .entry(id.to_owned())
            .or_insert_with(|| Entry::new(looks));
        if look {
            e.looked = looks;
        }
        e
    }

    /// The look from which on an open entry is one of the [`RECENT`] most
    /// recently looked at.
    fn recent_from(&self) -> u64 {
        let mut looks: Vec<u64> = self
            .entries
            .values()
            .filter(|e| e.open())
            .map(|e| e.looked)
            .collect();
        looks.sort_unstable_by(|a, b| b.cmp(a));
        looks.get(RECENT - 1).copied().unwrap_or(0)
    }

    /// `{rid}/videoconf`: call `id` changed. One of the recent ones is to be
    /// asked, no earlier than [`EVENT_PAUSE`] after its last request (one in
    /// flight once more after that); any other only becomes old.
    pub(super) fn event(&mut self, id: &str, now: Instant) {
        let from = self.recent_from();
        let Some(e) = self.entries.get_mut(id).filter(|e| !e.ended()) else {
            return;
        };
        if !e.open() || e.looked < from {
            e.old = true;
            return;
        }
        let at = e.asked.map_or(now, |asked| (asked + EVENT_PAUSE).max(now));
        e.failures = 0;
        if e.in_flight.is_some() {
            e.again = Some(e.again.map_or(at, |a| a.min(at)));
        } else {
            e.ask_at = Some(e.ask_at.map_or(at, |a| a.min(at)));
        }
    }

    /// A new session, or one that reconnected: events were missed. The
    /// recent open calls are asked now with their repetitions started over,
    /// every other one only when it is looked at again: at most [`RECENT`]
    /// requests.
    pub(super) fn resync(&mut self, now: Instant) {
        let from = self.recent_from();
        for e in self.entries.values_mut().filter(|e| !e.ended()) {
            if !e.open() || e.looked < from {
                e.old = true;
                e.ask_at = None;
                e.again = None;
                continue;
            }
            e.failures = 0;
            if e.in_flight.is_some() {
                e.again = Some(now);
            } else {
                e.ask_at = Some(now);
            }
        }
    }

    /// The app is suspended: the answers of the requests in flight are not
    /// waited for (their connections may be dead when it comes back), their
    /// calls are to be asked again.
    pub(super) fn suspended(&mut self, now: Instant) {
        for e in self.entries.values_mut() {
            e.check = None;
            e.again = None;
            if e.in_flight.take().is_some() {
                e.ask_at = Some(now);
            }
        }
    }

    /// A room is no longer watched: a call of it can end with no event, so
    /// the next look at any call asks. Of every call, since one whose first
    /// answer is still on its way does not know its room.
    pub(super) fn unwatched(&mut self) {
        for e in self.entries.values_mut() {
            e.old = true;
        }
    }

    /// The answer about call `id` came while nobody watches its room: old at
    /// once, for the reason of [`Self::unwatched`].
    pub(super) fn answered_unwatched(&mut self, id: &str) {
        if let Some(e) = self.entries.get_mut(id) {
            e.old = true;
        }
    }

    /// Whether a question waits, now or later.
    pub(super) fn waiting(&self) -> bool {
        self.entries
            .values()
            .any(|e| e.check.is_some() || e.ask_at.is_some())
    }

    /// The calls to ask now with the numbers of their requests, within the
    /// budget of `store`: checks first, then the most recently looked at.
    /// Report each with [`Self::finish`]. With `checks_only` (no live
    /// session) nothing but the checks.
    pub(super) fn take(
        &mut self,
        now: Instant,
        store: &mut VideoConfStore,
        checks_only: bool,
    ) -> Vec<(String, u64)> {
        let mut due: Vec<(bool, u64, String)> = self
            .entries
            .iter()
            .filter(|(_, e)| {
                e.check.is_some() || (!checks_only && e.ask_at.is_some_and(|at| at <= now))
            })
            .map(|(id, e)| (e.check.is_some(), e.looked, id.clone()))
            .collect();
        due.sort_unstable_by(|a, b| b.cmp(a));
        let mut out = Vec::new();
        for (_, _, id) in due {
            let Some(e) = self.entries.get_mut(&id) else {
                continue;
            };
            if !store.try_acquire(now) {
                break;
            }
            let number = e.check.take().unwrap_or_else(|| {
                self.next += 1;
                self.next
            });
            e.in_flight = Some(number);
            e.asked = Some(now);
            e.ask_at = None;
            e.again = None;
            e.old = false;
            out.push((id, number));
        }
        out
    }

    /// When [`Self::take`] has something to do again: the earliest question
    /// that waits, not before the budget of `store` refills.
    pub(super) fn next_wakeup(
        &self,
        now: Instant,
        store: &VideoConfStore,
        checks_only: bool,
    ) -> Option<Instant> {
        let due = self
            .entries
            .values()
            .filter_map(|e| match e.check {
                Some(_) => Some(now),
                None => e.ask_at.filter(|_| !checks_only),
            })
            .min()?;
        Some(
            due.max(store.refills_at(now).unwrap_or(now))
                .max(now + MIN_WAKE),
        )
    }

    /// Request `number` of call `id` ended (its card already [`bounded`]).
    /// Returns whether what a row shows changed. An answer nobody waits for
    /// any more (an older number) is dropped.
    pub(super) fn finish(
        &mut self,
        id: &str,
        number: u64,
        result: Result<CallCard, VerifyError>,
        now: Instant,
    ) -> bool {
        let Some(e) = self
            .entries
            .get_mut(id)
            .filter(|e| e.in_flight == Some(number))
        else {
            return false;
        };
        e.in_flight = None;
        e.answered = Some(now);
        let known = match result {
            Ok(card) => {
                e.failures = 0;
                Some(Known::Card(card))
            }
            Err(VerifyError::Refused) => {
                e.failures = 0;
                Some(Known::Refused)
            }
            Err(VerifyError::Transient) => {
                let retry = INFO_RETRY.get(e.failures);
                e.failures += 1;
                e.ask_at = retry.map(|pause| now + *pause);
                (retry.is_none() && e.known == Known::Nothing).then_some(Known::Spent)
            }
        };
        let changed = known.as_ref().is_some_and(|k| *k != e.known);
        if let Some(known) = known {
            e.known = known;
        }
        if let Some(at) = e.again.take() {
            if e.open() {
                let at = at.max(now);
                e.ask_at = Some(e.ask_at.map_or(at, |a| a.min(at)));
            } else {
                e.old = true;
            }
        }
        changed
    }

    /// The server refused call `id` in answer to a join. Returns whether
    /// what a row shows changed.
    pub(super) fn refuse(&mut self, id: &str, now: Instant) -> bool {
        let Some(e) = self.entries.get_mut(id) else {
            return false;
        };
        let changed = e.known != Known::Refused;
        e.known = Known::Refused;
        // An answer still on its way is older than this one.
        e.in_flight = None;
        e.ask_at = None;
        e.again = None;
        e.check = None;
        e.failures = 0;
        e.answered = Some(now);
        changed
    }

    /// A join was refused without a reason: call `id` is to be asked at once,
    /// before every other. Returns the number of the request that answers:
    /// the first one sent from now on (an answer still on its way is
    /// dropped, it may be older than the refusal).
    pub(super) fn check(&mut self, id: &str) -> u64 {
        self.next += 1;
        let number = self.next;
        let e = self.touch(id, false);
        if let Some(reserved) = e.check {
            return reserved;
        }
        e.in_flight = None;
        e.check = Some(number);
        number
    }
}

/// `card` with its texts bounded, as an entry keeps it: the names one-line
/// labels, a user name or a creator over [`MAX_ID_LEN`] absent (an empty
/// user name). A room id over it cannot be compared with a row's room: such
/// a call counts as refused.
pub(super) fn bounded(card: CallCard) -> Result<CallCard, VerifyError> {
    if card.rid.len() > MAX_ID_LEN {
        return Err(VerifyError::Refused);
    }
    let face = |f: CallFace| {
        let name = Some(label(&f.name, MAX_LABEL))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| label(&f.username, MAX_LABEL));
        CallFace {
            name,
            username: Some(f.username)
                .filter(|u| u.len() <= MAX_ID_LEN)
                .unwrap_or_default(),
        }
    };
    Ok(CallCard {
        creator: card.creator.filter(|c| c.len() <= MAX_ID_LEN),
        faces: card.faces.into_iter().map(face).collect(),
        ..card
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustket_core::videoconf::{INFO_RATE, INFO_WINDOW};

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn card(state: CallState) -> CallCard {
        CallCard {
            rid: "r".into(),
            state,
            creator: Some("u".into()),
            faces: Vec::new(),
            joined: 0,
        }
    }

    fn running() -> CallCard {
        card(CallState::Ongoing)
    }

    fn ended() -> CallCard {
        card(CallState::Ended {
            not_answered: false,
            direct: false,
        })
    }

    /// `take` with a budget of its own, never empty.
    fn take(c: &mut CallCards, now: Instant) -> Vec<(String, u64)> {
        let mut out = Vec::new();
        loop {
            let more = c.take(now, &mut VideoConfStore::default(), false);
            if more.is_empty() {
                return out;
            }
            out.extend(more);
        }
    }

    /// Looks at `id` at `now`, takes its one request and answers it.
    fn answered(
        c: &mut CallCards,
        id: &str,
        r: Result<CallCard, VerifyError>,
        now: Instant,
    ) -> bool {
        c.look(id, now);
        let taken = take(c, now);
        assert_eq!(taken.len(), 1, "{taken:?}");
        assert_eq!(taken[0].0, id);
        c.finish(id, taken[0].1, r, now)
    }

    #[test]
    fn a_look_asks_once() {
        let t = Instant::now();
        let mut c = CallCards::default();
        assert_eq!(c.state("a"), CardState::Loading);
        assert!(!c.waiting());
        c.look("a", t);
        assert!(c.waiting());
        // Already to be asked, then in flight.
        c.look("a", t);
        let first = take(&mut c, t);
        assert_eq!(first.len(), 1);
        c.look("a", t + LOOK_FRESH);
        assert!(take(&mut c, t + LOOK_FRESH).is_empty());
        assert!(c.finish("a", first[0].1, Ok(running()), t));
        assert_eq!(c.state("a"), CardState::Card(&running()));
        // Fresh, then older than the bound.
        c.look("a", t + LOOK_FRESH - ms(1));
        assert!(!c.waiting());
        c.look("a", t + LOOK_FRESH);
        assert_eq!(take(&mut c, t + LOOK_FRESH).len(), 1);
    }

    /// An answer that is old by the clock or by an event: a running, a
    /// refused and a spent call are asked again, an ended one never.
    #[test]
    fn a_look_at_an_old_answer() {
        let t = Instant::now();
        let later = t + LOOK_FRESH;
        let mut c = CallCards::default();
        answered(&mut c, "ended", Ok(ended()), t);
        c.event("ended", t);
        c.look("ended", later);
        assert!(!c.waiting(), "an ended call is final");

        assert!(answered(&mut c, "no", Err(VerifyError::Refused), t));
        assert_eq!(c.state("no"), CardState::Unavailable);
        c.look("no", t);
        assert!(!c.waiting(), "a fresh refusal");
        // An event does not ask about a refused call; the look after it does.
        c.event("no", t);
        assert!(!c.waiting());
        c.look("no", t);
        let taken = take(&mut c, t);
        assert_eq!(taken.len(), 1);
        assert!(!c.finish("no", taken[0].1, Err(VerifyError::Refused), t));
        c.look("no", later);
        assert_eq!(take(&mut c, later).len(), 1);
    }

    /// A closed room: every open call is asked at its next look, however
    /// fresh its answer, also one whose answer was still on its way; an ended
    /// one is not.
    #[test]
    fn a_look_after_a_room_was_closed() {
        let t = Instant::now();
        let mut c = CallCards::default();
        answered(&mut c, "run", Ok(running()), t);
        answered(&mut c, "ended", Ok(ended()), t);
        c.look("held", t);
        let held = take(&mut c, t);
        c.unwatched();
        assert!(!c.waiting(), "nothing by itself");
        assert!(c.finish("held", held[0].1, Ok(running()), t));
        for id in ["ended", "run", "held"] {
            c.look(id, t);
        }
        let ids: Vec<String> = take(&mut c, t).into_iter().map(|(id, _)| id).collect();
        assert_eq!(ids, ["held", "run"]);
    }

    #[test]
    fn the_longest_unlooked_go() {
        let t = Instant::now();
        let mut c = CallCards::default();
        c.look("held", t);
        let held = take(&mut c, t);
        for i in 0..300 {
            c.look(&format!("c{i}"), t);
            if i == 10 {
                c.look("c0", t);
            }
        }
        assert_eq!(c.entries.len(), MAX_CALLS);
        assert!(c.entries.contains_key("held"), "one in flight stays");
        assert!(c.finish("held", held[0].1, Ok(running()), t));
        assert!(!c.entries.contains_key("c1"));
        assert!(c.entries.contains_key("c299"));
        // 255 beside `held`: c45..c299.
        assert!(c.entries.contains_key("c45") && !c.entries.contains_key("c44"));
        // Looked at again, kept longer.
        c.look("c45", t);
        c.look("new", t);
        assert!(c.entries.contains_key("c45"));
        assert!(!c.entries.contains_key("held"));
    }

    /// 40 rows: the budget's worth at once, the last looked at first, the
    /// rest when it refills.
    #[test]
    fn the_budget_is_shared_newest_first() {
        let t = Instant::now();
        let mut c = CallCards::default();
        let mut store = VideoConfStore::default();
        for i in 0..40 {
            c.look(&format!("c{i}"), t);
        }
        let first = c.take(t, &mut store, false);
        let ids: Vec<&str> = first.iter().map(|(id, _)| id.as_str()).collect();
        let want: Vec<String> = (0..INFO_RATE).map(|i| format!("c{}", 39 - i)).collect();
        assert_eq!(ids, want);
        let now = t + ms(1000);
        assert!(c.take(now, &mut store, false).is_empty());
        let wake = c.next_wakeup(now, &store, false);
        assert_eq!(wake, Some(t + INFO_WINDOW));
        let second = c.take(t + INFO_WINDOW, &mut store, false);
        assert_eq!(second.len(), INFO_RATE);
        assert_eq!(second[0].0, "c27");
        // Due and affordable: soon, never in the past.
        let mut c = CallCards::default();
        c.look("a", t);
        let now = t + ms(5000);
        let wake = c.next_wakeup(now, &VideoConfStore::default(), false);
        assert_eq!(wake, Some(now + MIN_WAKE));
        // Nothing but checks is asked without a session.
        assert_eq!(c.next_wakeup(now, &store, true), None);
        assert!(c.take(now, &mut store, true).is_empty());
        take(&mut c, now);
        assert_eq!(c.next_wakeup(now, &store, false), None);
    }

    /// 200 people join within two seconds: one request, and one more after
    /// the pause.
    #[test]
    fn a_burst_of_events_asks_twice() {
        let t = Instant::now();
        let mut c = CallCards::default();
        answered(&mut c, "a", Ok(running()), t);
        let t = t + ms(60_000);
        let mut asked = Vec::new();
        for i in 0..200 {
            let now = t + ms(i * 10);
            c.event("a", now);
            for (id, n) in take(&mut c, now) {
                asked.push(now);
                // Answered 50 events later: events come before and after.
                assert_eq!(id, "a");
                assert_eq!(n, 2);
            }
            if i == 50 {
                assert!(!c.finish("a", 2, Ok(running()), now));
            }
        }
        assert_eq!(asked, [t]);
        assert!(take(&mut c, t + EVENT_PAUSE - ms(1)).is_empty());
        assert_eq!(take(&mut c, t + EVENT_PAUSE).len(), 1);
        // One that comes while the last request is out is not lost.
        c.event("a", t + EVENT_PAUSE);
        assert!(!c.finish("a", 3, Ok(running()), t + ms(9_000)));
        assert_eq!(take(&mut c, t + ms(9_000)).len(), 1);
        // The call ended: nothing more, whatever comes.
        c.event("a", t + ms(9_100));
        assert!(c.finish("a", 4, Ok(ended()), t + ms(9_200)));
        c.event("a", t + ms(9_300));
        assert!(!c.waiting());
    }

    #[test]
    fn events_ask_about_the_recent_ones_only() {
        let t = Instant::now();
        let mut c = CallCards::default();
        c.event("unknown", t);
        assert!(!c.waiting());
        for i in 0..=RECENT {
            answered(&mut c, &format!("c{i}"), Ok(running()), t);
        }
        // Neither of them takes a place among the recent.
        answered(&mut c, "ended", Ok(ended()), t);
        answered(&mut c, "no", Err(VerifyError::Refused), t);
        let now = t + EVENT_PAUSE;
        c.event("c0", now);
        c.event("ended", now);
        c.event("no", now);
        assert!(!c.waiting(), "the 33rd only becomes old");
        c.look("c0", now);
        assert_eq!(take(&mut c, now)[0].0, "c0");
        // `c1` is the 33rd now.
        c.event("c1", now);
        assert!(!c.waiting());
        c.event("c2", now);
        assert_eq!(take(&mut c, now)[0].0, "c2");
    }

    #[test]
    fn a_new_session_asks_at_most_the_recent() {
        let t = Instant::now();
        let mut c = CallCards::default();
        for i in 0..40 {
            answered(&mut c, &format!("run{i}"), Ok(running()), t);
        }
        for i in 0..210 {
            answered(&mut c, &format!("no{i}"), Err(VerifyError::Refused), t);
        }
        c.resync(t);
        let taken = take(&mut c, t);
        assert_eq!(taken.len(), RECENT);
        assert!(taken.iter().all(|(id, _)| id.starts_with("run")));
        assert_eq!(taken[0].0, "run39");
        // Rows looked at while there was no connection count too.
        let mut c = CallCards::default();
        for i in 0..100 {
            c.look(&format!("c{i}"), t);
        }
        c.resync(t);
        assert_eq!(take(&mut c, t).len(), RECENT);
        c.look("c0", t);
        assert_eq!(take(&mut c, t).len(), 1, "the next look asks");
        // One in flight is asked once more, without the pause.
        c.resync(t);
        assert!(!c.finish("c99", 1, Err(VerifyError::Transient), t));
        assert_eq!(take(&mut c, t)[0].0, "c99");
    }

    #[test]
    fn a_refusal_is_final_until_the_next_look() {
        let t = Instant::now();
        let mut c = CallCards::default();
        assert!(answered(&mut c, "a", Err(VerifyError::Refused), t));
        assert_eq!(c.state("a"), CardState::Unavailable);
        assert!(!c.waiting());
        // After a card too.
        let mut c = CallCards::default();
        answered(&mut c, "a", Ok(running()), t);
        assert!(answered(
            &mut c,
            "a",
            Err(VerifyError::Refused),
            t + LOOK_FRESH
        ));
        assert_eq!(c.state("a"), CardState::Unavailable);
        assert!(!c.waiting());
        // By a join: an info answer still on its way is older.
        let mut c = CallCards::default();
        c.look("a", t);
        let taken = take(&mut c, t);
        assert!(c.refuse("a", t));
        assert!(!c.refuse("a", t) && !c.refuse("unknown", t));
        assert!(!c.finish("a", taken[0].1, Ok(running()), t));
        assert_eq!(c.state("a"), CardState::Unavailable);
    }

    #[test]
    fn passing_failures_are_repeated() {
        let mut now = Instant::now();
        let mut c = CallCards::default();
        assert!(!answered(&mut c, "a", Err(VerifyError::Transient), now));
        for pause in INFO_RETRY {
            assert_eq!(c.state("a"), CardState::Loading);
            c.look("a", now);
            assert!(take(&mut c, now + pause - ms(1)).is_empty());
            now += pause;
            let taken = take(&mut c, now);
            assert_eq!(taken.len(), 1);
            let changed = c.finish("a", taken[0].1, Err(VerifyError::Transient), now);
            assert_eq!(changed, pause == INFO_RETRY[2]);
        }
        assert_eq!(c.state("a"), CardState::Unavailable);
        assert!(!c.waiting(), "spent");
        // A look starts over; the row stays until an answer comes.
        now += LOOK_FRESH;
        assert!(!answered(&mut c, "a", Err(VerifyError::Transient), now));
        assert_eq!(c.state("a"), CardState::Unavailable);
        now += INFO_RETRY[0];
        let taken = take(&mut c, now);
        assert!(c.finish("a", taken[0].1, Ok(running()), now));
        // A failure after a card leaves it.
        now += LOOK_FRESH;
        assert!(!answered(&mut c, "a", Err(VerifyError::Transient), now));
        assert_eq!(c.state("a"), CardState::Card(&running()));
        // The same card again changes nothing, another one does.
        now += INFO_RETRY[0];
        let taken = take(&mut c, now);
        assert!(!c.finish("a", taken[0].1, Ok(running()), now));
        now += LOOK_FRESH;
        assert!(answered(&mut c, "a", Ok(ended()), now));
    }

    /// A join's check goes first, without the pause and without a session;
    /// only the request sent after it answers.
    #[test]
    fn a_check_goes_first() {
        let t = Instant::now();
        let mut c = CallCards::default();
        c.look("a", t);
        let old = take(&mut c, t)[0].1;
        for i in 0..20 {
            c.look(&format!("c{i}"), t);
        }
        let number = c.check("a");
        assert_eq!(c.check("a"), number, "not sent yet: the same one");
        // Sent before the refusal.
        assert!(!c.finish("a", old, Ok(running()), t));
        assert_eq!(c.state("a"), CardState::Loading);
        let unknown = c.check("x");
        let mut store = VideoConfStore::default();
        let store_empty = VideoConfStore::default();
        assert_eq!(
            c.next_wakeup(t, &store_empty, true),
            Some(t + MIN_WAKE),
            "a check wakes without a session"
        );
        let mut taken = c.take(t, &mut store, true);
        taken.sort();
        assert_eq!(taken, [("a".to_owned(), number), ("x".to_owned(), unknown)]);
        assert!(c.finish("a", number, Ok(ended()), t));
        assert!(c.has_ended("a") && !c.has_ended("x"));
        // First among the others too.
        c.check("c0");
        assert_eq!(c.take(t, &mut store, false)[0].0, "c0");
    }

    #[test]
    fn a_suspension_asks_again_later() {
        let t = Instant::now();
        let mut c = CallCards::default();
        c.look("a", t);
        let old = take(&mut c, t)[0].1;
        c.look("b", t);
        c.check("x");
        c.suspended(t);
        assert!(!c.finish("a", old, Ok(running()), t));
        let mut ids: Vec<String> = take(&mut c, t).into_iter().map(|(id, _)| id).collect();
        ids.sort();
        assert_eq!(ids, ["a", "b"]);
    }

    #[test]
    fn texts_are_bounded() {
        let long = "x".repeat(MAX_ID_LEN + 1);
        let face = |username: &str, name: &str| CallFace {
            username: username.into(),
            name: name.into(),
        };
        let given = CallCard {
            creator: Some(long.clone()),
            faces: vec![
                face("bob", " Bob\n\u{202e}B "),
                face(&long, &"n".repeat(1 << 20)),
                face("ann", ""),
            ],
            ..running()
        };
        let kept = bounded(given.clone()).unwrap_or_else(|_| running());
        assert_eq!(kept.creator, None);
        assert_eq!(kept.faces[0], face("bob", "Bob B"));
        assert_eq!(kept.faces[1].username, "");
        assert_eq!(kept.faces[1].name.chars().count(), MAX_LABEL);
        assert_eq!(kept.faces[2], face("ann", "ann"));
        assert_eq!(
            bounded(CallCard { rid: long, ..given }),
            Err(VerifyError::Refused)
        );
    }
}
