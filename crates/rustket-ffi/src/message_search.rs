//! The `MessageSearch` object: one search of every room of an
//! [`Account`](crate::Account) (`Account.open_message_search`), and the
//! [`MessageSearchObserver`] that receives its results.
//!
//! The run lives in the account's actor (`account/search.rs`): the object
//! only sends commands and reads what the actor last published (the
//! snapshot from its slot, a room's hits from its map).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::oneshot;

use crate::account::search::SearchCmd;
use crate::account::{AccountShared, Cmd, Reply};
use crate::dto::find::too_long;
use crate::dto::search::{MessageSearchSnapshot, SearchClosedReason, SearchHit};
use crate::dto::text::MAX_ID_LEN;
use crate::notify::{NotifyHandle, ObserverCell, Slot};
use crate::room::NEXT_HANDLE;
use crate::{FfiError, runtime};

/// Receives one search of every room. Implemented by the host app; called on
/// the Rust thread `rustket-cb` (the account observer's thread), one call at
/// a time, never on the UI thread. An error a method returns is logged and
/// otherwise ignored.
#[uniffi::export(foreign)]
pub trait MessageSearchObserver: Send + Sync {
    /// The latest results. Coalesced: a slow observer gets only the newest.
    fn on_search(&self, snapshot: MessageSearchSnapshot) -> Result<(), FfiError>;
    /// The search ended without `MessageSearch.detach`: `SignedOut` when the
    /// account signed out, the server ended its session or it signed in
    /// again; `Replaced` when the account opened another search. The last
    /// call, at most once; not started once `detach` returned, nor when the
    /// account stops with its `Rustket` or after a failure.
    fn on_closed(&self, reason: SearchClosedReason) -> Result<(), FfiError>;
}

pub(crate) type SnapshotSlot = Slot<MessageSearchSnapshot, dyn MessageSearchObserver>;

/// What a search object and the actor share: the observer, the published
/// snapshot, each room's published hits and whether the search ended.
pub(crate) struct SearchShared {
    pub(crate) observer: Arc<ObserverCell<dyn MessageSearchObserver>>,
    pub(crate) snapshot: Arc<SnapshotSlot>,
    /// Every hit of each room with hits, newest first, of the query the
    /// last publish showed. The snapshot's slot is put under this lock (a
    /// reader sees lists and a snapshot of one publish, or lists newer than
    /// the snapshot); otherwise a leaf lock: a reader clones one `Arc` out.
    rooms: Mutex<RoomLists>,
    notify: NotifyHandle,
    /// Closed by the host, or ended by the actor (`on_closed`).
    closed: AtomicBool,
}

/// The rooms' lists of one query.
#[derive(Default)]
struct RoomLists {
    /// The serial of the query they are of.
    serial: u64,
    rooms: HashMap<String, Arc<Vec<SearchHit>>>,
}

impl SearchShared {
    pub(crate) fn new(notify: NotifyHandle, observer: Arc<dyn MessageSearchObserver>) -> Arc<Self> {
        let cell = ObserverCell::<dyn MessageSearchObserver>::new();
        cell.set(Some(observer));
        Arc::new(Self {
            snapshot: Slot::new(notify.clone(), cell.clone(), "on_search", |o, s| {
                o.on_search(s)
            }),
            observer: cell,
            rooms: Mutex::default(),
            notify,
            closed: AtomicBool::new(false),
        })
    }

    /// The actor ended the search: queues `on_closed` behind the snapshots
    /// already queued; the observer is released right after that call.
    pub(crate) fn end(&self, reason: SearchClosedReason) {
        if self.shut() {
            return;
        }
        let cell = self.observer.clone();
        self.notify.notice(&self.observer, "on_closed", move |o| {
            // `o` is the job's own reference: the cell lets go of its one
            // first, with no lock held.
            cell.set(None);
            o.on_closed(reason)
        });
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// Marks the search closed, then drops the rooms' lists (a publish
    /// after it does nothing). Whether it was closed already.
    fn shut(&self) -> bool {
        let was = self.closed.swap(true, Ordering::AcqRel);
        let old = std::mem::take(&mut self.rooms().rooms);
        drop(old);
        was
    }

    fn rooms(&self) -> std::sync::MutexGuard<'_, RoomLists> {
        self.rooms.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Publishes query `serial`: the hits of the rooms in `changed` (`None`:
    /// the room has none now), every room dropped first when `clear` (a new
    /// query), then the snapshot through `put`, under the same lock. Nothing
    /// once the search is closed. The old lists are dropped after the lock
    /// is released.
    pub(crate) fn publish(
        &self,
        serial: u64,
        clear: bool,
        changed: Vec<(String, Option<Arc<Vec<SearchHit>>>)>,
        put: impl FnOnce(&Arc<SnapshotSlot>),
    ) {
        let mut old = Vec::new();
        {
            let mut lists = self.rooms();
            if self.is_closed() {
                return;
            }
            if clear {
                old.extend(std::mem::take(&mut lists.rooms).into_values());
            }
            lists.serial = serial;
            for (rid, hits) in changed {
                let before = match hits {
                    Some(h) => lists.rooms.insert(rid, h),
                    None => lists.rooms.remove(&rid),
                };
                old.extend(before);
            }
            put(&self.snapshot);
        }
        drop(old);
    }

    /// Room `rid`'s hits of query `serial`; none when the lists are of
    /// another query.
    fn room_hits(&self, rid: &str, serial: u64) -> Option<Arc<Vec<SearchHit>>> {
        let lists = self.rooms();
        if lists.serial != serial {
            return None;
        }
        lists.rooms.get(rid).cloned()
    }
}

/// One search of the messages of every room of an account (see
/// `Account.open_message_search`). End it when its screen goes for good: in
/// Kotlin with the generated `close()` of the object or `use {}`, in Swift
/// with `detach()` (an observer that refers to its `MessageSearch` would
/// otherwise keep both alive). Releasing the last reference ends it too.
#[derive(uniffi::Object)]
pub struct MessageSearch {
    handle: u64,
    account: Arc<AccountShared>,
    shared: Arc<SearchShared>,
}

impl MessageSearch {
    pub(crate) fn new(account: Arc<AccountShared>, shared: Arc<SearchShared>) -> Self {
        Self {
            handle: NEXT_HANDLE.fetch_add(1, Ordering::Relaxed),
            account,
            shared,
        }
    }

    pub(crate) fn handle(&self) -> u64 {
        self.handle
    }

    /// Sends the command `make` builds and waits for its reply; only the
    /// wait stops when the caller stops waiting.
    async fn ask<T: Send + 'static>(
        &self,
        make: impl FnOnce(Reply<T>) -> SearchCmd,
    ) -> Result<T, FfiError> {
        if self.shared.is_closed() {
            return Err(FfiError::UnknownRoom);
        }
        let (reply, rx) = oneshot::channel();
        self.account.send(Cmd::Search(make(reply)))?;
        runtime::run(async move { rx.await.map_err(|_| FfiError::AccountStopped)? }).await
    }

    /// The snapshot before the actor published one.
    fn placeholder() -> MessageSearchSnapshot {
        MessageSearchSnapshot::idle(0)
    }
}

#[uniffi::export]
impl MessageSearch {
    /// Searches every room for `text` (Rocket.Chat's search language: words,
    /// `"a phrase"`, `/regex/`, `from:user`, `in:room`, `before:`, `after:`,
    /// `on:` with dates as `dd/mm/yyyy`, `has:star`, `is:pinned`, …) and
    /// returns the new query's serial (`MessageSearchSnapshot.serial`). The
    /// query before it ends at once: its requests in flight are dropped and
    /// its answers ignored. A text that is empty once read (white space)
    /// clears the results (`SearchPhase::Idle`). Answers once the snapshot
    /// of the new query is published. Refused with nothing changed:
    /// `InvalidArgument` for a text longer than 256 characters (before
    /// anything reads it); `NotConnected` while the app is suspended or the
    /// account has no client; `CleartextNotAllowed`; `UnknownRoom` once the
    /// search is closed or ended. Call it after a pause in the typing: most
    /// servers are asked room by room under their rate limits.
    pub async fn set_query(&self, text: String) -> Result<u64, FfiError> {
        if too_long(&text) {
            return Err(FfiError::invalid_argument(
                "the text is longer than 256 characters",
            ));
        }
        let handle = self.handle;
        self.ask(|reply| SearchCmd::Query {
            handle,
            text,
            reply,
        })
        .await
    }

    /// The latest snapshot, as last published to the observer (the first
    /// one, `Idle`, is published before `Account.open_message_search`
    /// returns).
    pub fn snapshot(&self) -> MessageSearchSnapshot {
        self.shared.snapshot.get().unwrap_or_else(Self::placeholder)
    }

    /// Every hit the search holds of room `rid` for the query of `serial`
    /// (pass the `serial` of the snapshot on screen), newest first: at most
    /// 25 (a room asked on its own) or 100 (a server-wide search). Empty
    /// for a room without hits, when `serial` is not the query last
    /// published (a newer snapshot is on its way: it rebuilds the screen),
    /// after `detach` and once the search ended.
    pub fn room_hits(&self, rid: String, serial: u64) -> Vec<SearchHit> {
        if rid.len() > MAX_ID_LEN || self.shared.is_closed() {
            return Vec::new();
        }
        self.shared
            .room_hits(&rid, serial)
            .map(|h| h.as_ref().clone())
            .unwrap_or_default()
    }

    /// Ends the search; idempotent. Its requests in flight are dropped. No
    /// callback starts afterwards (one being delivered may still complete);
    /// later calls answer `UnknownRoom`. In Kotlin, the generated `close()`
    /// (or `use {}`) releases the object, which ends the search once no call
    /// on it is still in flight; call `detach()` when callbacks must stop at
    /// once. In Swift always call it, because an observer that refers to
    /// its `MessageSearch` would otherwise keep both alive.
    pub fn detach(&self) {
        // Released here, with no lock held, in every case: an `on_closed`
        // not yet running finds no observer.
        self.shared.observer.set(None);
        if self.shared.shut() {
            return;
        }
        let _ = self.account.send(Cmd::Search(SearchCmd::Close {
            handle: self.handle,
        }));
    }
}

impl Drop for MessageSearch {
    fn drop(&mut self) {
        self.detach();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::dto::timeline::Author;
    use crate::notify::Notifier;

    struct Quiet;

    impl MessageSearchObserver for Quiet {
        fn on_search(&self, _: MessageSearchSnapshot) -> Result<(), FfiError> {
            Ok(())
        }
        fn on_closed(&self, _: SearchClosedReason) -> Result<(), FfiError> {
            Ok(())
        }
    }

    fn hits() -> Arc<Vec<SearchHit>> {
        Arc::new(vec![SearchHit {
            message_id: "m1".into(),
            thread_id: None,
            ts_ms: 1,
            author: Author {
                user_id: "u".into(),
                username: None,
                name: String::new(),
                avatar_url: None,
                is_me: false,
            },
            text: String::new(),
            files: 0,
            edited: false,
        }])
    }

    /// A room's hits are those of the query last published, and none once
    /// the search is closed: a publish of a batch still running then keeps
    /// nothing (no list, no snapshot). Seen to catch: `publish` not checking
    /// `closed`; the serial not checked by `room_hits`.
    #[test]
    fn a_publish_after_the_end_keeps_nothing() {
        let notifier = Notifier::new().unwrap();
        let shared = SearchShared::new(notifier.handle(), Arc::new(Quiet));
        shared.publish(1, false, vec![("r1".into(), Some(hits()))], |_| {});
        assert!(shared.room_hits("r1", 1).is_some());
        assert!(shared.room_hits("r1", 2).is_none());
        assert!(!shared.shut());
        assert!(shared.room_hits("r1", 1).is_none());
        shared.publish(1, false, vec![("r1".into(), Some(hits()))], |s| {
            s.put(MessageSearchSnapshot::idle(1));
        });
        assert!(shared.room_hits("r1", 1).is_none());
        assert!(shared.snapshot.get().is_none());
        assert!(shared.shut());
    }
}
