use std::sync::{Arc, Mutex};

use iced::futures::StreamExt;
use rocketchat::ServerUrl;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;

/// A blip at the due time of an unattended message (scheduled, written
/// offline) is tried again with a growing wait; a refusal is not.
#[test]
fn transient_send_failures_are_tried_again() {
    let blip = rocketchat::Error::Timeout("chat.sendMessage");
    let refused = rocketchat::Error::Api {
        status: 400,
        error: Some("error-not-allowed".into()),
        error_type: None,
        message: None,
        details: None,
    };
    assert!(retries(&blip, true, 0));
    assert!(retries(&blip, true, MAX_SEND_TRIES - 1));
    assert!(!retries(&blip, true, MAX_SEND_TRIES), "given up");
    assert!(retries(&blip, false, MAX_SEND_TRIES), "skipped: not a try");
    assert!(!retries(&refused, true, 0));
    assert!(!retries(&refused, false, 0));
    assert_eq!(retry_delay_ms(1, &blip), 15_000);
    assert_eq!(retry_delay_ms(2, &blip), 30_000);
    assert_eq!(retry_delay_ms(30, &blip), 300_000);
    let limited = rocketchat::Error::RateLimited {
        retry_after: Some(Duration::from_secs(600)),
        message: None,
    };
    assert_eq!(retry_delay_ms(1, &limited), 600_000);
}

type Log = Arc<Mutex<Vec<(String, String)>>>;

/// A local HTTP server answering with `answer(path, body)` (status,
/// JSON) and logging every request in order.
async fn stub(answer: fn(&str, &str) -> (u16, String)) -> (ServerUrl, Log) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let log: Log = Arc::default();
    let log2 = log.clone();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let log = log2.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let head_end = loop {
                    if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break p + 4;
                    }
                    match sock.read(&mut chunk).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                };
                let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                let len = head
                    .lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().ok())?
                    })
                    .unwrap_or(0);
                while buf.len() < head_end + len {
                    match sock.read(&mut chunk).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
                let path = head
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or_default()
                    .to_owned();
                let body = String::from_utf8_lossy(&buf[head_end..head_end + len]).to_string();
                let (status, json) = answer(&path, &body);
                log.lock().unwrap().push((path, body));
                let resp = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
                    json.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });
    (
        ServerUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap(),
        log,
    )
}

fn answer(path: &str, body: &str) -> (u16, String) {
    let fail = (400, r#"{"success":false,"error":"boom"}"#.to_owned());
    if path.contains("chat.sendMessage") {
        let v: serde_json::Value = serde_json::from_str(body).unwrap();
        let m = &v["message"];
        if m["_id"] == "bad" {
            return fail;
        }
        let msg = serde_json::json!({"_id": m["_id"], "rid": m["rid"], "msg": m["msg"]});
        return (
            200,
            serde_json::json!({"success": true, "message": msg}).to_string(),
        );
    }
    if path.contains("chat.syncMessages") {
        return (
            200,
            r#"{"success":true,"result":{"updated":[],"deleted":[{"_id":"gone"}]}}"#.to_owned(),
        );
    }
    fail
}

fn queued(id: &str, rid: &str, ms: i64, check_deleted: bool) -> QueuedSend {
    QueuedSend {
        message: RcMessage {
            id: id.into(),
            rid: rid.into(),
            msg: format!("text {id}"),
            ts: RcDate::from_millis(ms),
            ..Default::default()
        },
        enc: None,
        check_deleted,
    }
}

/// Closing the cache (suspension by the policy) aborts the send of
/// queued messages: no further queued message is posted.
#[test]
fn close_aborts_the_queued_send() {
    let mut s = thread_server();
    let (_task, handle) = Task::<Message>::future(std::future::pending()).abortable();
    s.cache.send_task = Some(handle.clone());
    close(&mut s);
    assert!(handle.is_aborted());
    assert!(s.cache.send_task.is_none());
}

fn thread_server() -> ServerState {
    let entry = rustket_core::config::ServerEntry {
        id: rustket_core::ServerId("s-cache-threads".into()),
        url: "http://localhost:3000".into(),
        ..Default::default()
    };
    let mut s = ServerState::from_entry(&entry, &Default::default()).unwrap();
    s.workspace
        .set_thread_config(rustket_core::config::ThreadsMode::UnreadKept, [("a", "k")]);
    s
}

fn go_live(s: &mut ServerState) {
    s.workspace.apply_initial(rustket_core::sync::InitialData {
        me: rocketchat::models::User {
            id: "me".into(),
            username: Some("me".into()),
            ..Default::default()
        },
        subscriptions: vec![rocketchat::models::Subscription {
            id: "sub-a".into(),
            rid: "a".into(),
            name: "a".into(),
            open: true,
            lr: RcDate::from_millis(10),
            ..Default::default()
        }],
        next_since: RcDate::from_millis(1),
        ..Default::default()
    });
}

fn thread_parent(id: &str, tcount: u64) -> RcMessage {
    RcMessage {
        id: id.into(),
        rid: "a".into(),
        ts: RcDate::from_millis(1),
        tlm: RcDate::from_millis(10),
        tcount: Some(tcount),
        replies: Some(vec!["me".into()]),
        updated_at: RcDate::from_millis(tcount as i64),
        ..Default::default()
    }
}

fn collect(
    s: &mut ServerState,
    full: bool,
    at: Instant,
) -> Option<rustket_core::cache::CachedThreads> {
    if full && live(&s.workspace) {
        s.cache.core.rewrite_all();
    }
    let threads = |ws: &Workspace| crate::workspace::threads::cached_threads(ws, &s.threads);
    s.cache
        .core
        .collect(&s.workspace, at, Some(&threads))
        .threads
}

/// A signed-in server with unencrypted room `a`, its outbox restored.
fn room_a_server() -> ServerState {
    let mut s = thread_server();
    s.workspace.apply_initial(rustket_core::sync::InitialData {
        me: rocketchat::models::User {
            id: "me".into(),
            username: Some("me".into()),
            ..Default::default()
        },
        subscriptions: vec![rocketchat::models::Subscription {
            id: "sub-a".into(),
            rid: "a".into(),
            name: "a".into(),
            open: true,
            ..Default::default()
        }],
        rooms: vec![rocketchat::models::Room {
            id: "a".into(),
            name: Some("a".into()),
            ..Default::default()
        }],
        next_since: RcDate::from_millis(1),
        ..Default::default()
    });
    s.cache.outbox_restored = true;
    s
}

#[test]
fn poll_reactions_survive_a_restart_with_the_outbox() {
    use crate::room::composer::{poll_reactions_restore, poll_reactions_take};
    let mut s = room_a_server();
    let m = s.workspace.new_local_message("a", "poll", None, false);
    let id = m.id.clone();
    s.workspace.add_pending(m);
    poll_reactions_restore(&s.id, &id, &[":one:".into(), ":two:".into()]);
    let mut batch = Batch::default();
    collect_outbox(&mut s, &mut batch);
    let entries = batch.outbox.expect("written");
    assert_eq!(entries[0].reactions, [":one:", ":two:"]);
    // The process ends: the in-memory registry is gone.
    assert!(poll_reactions_take(&s.id, &id).is_some());
    let mut s2 = thread_server();
    let mut stored = entries;
    // Only option reactions come back from the file.
    stored[0].reactions.push(":skull:".into());
    restore_outbox(&mut s2, stored);
    assert_eq!(
        poll_reactions_take(&s2.id, &id),
        Some(vec![":one:", ":two:"])
    );
}

#[test]
fn scheduled_messages_are_persisted_restored_and_queued_when_due() {
    use rustket_core::scheduled::MISSED_GRACE_MS;
    let mut s = room_a_server();
    let m = s
        .workspace
        .new_local_message("a", "later text", None, false);
    let id = m.id.clone();
    s.workspace.schedule_message(m, 5_000);
    let mut batch = Batch::default();
    collect_outbox(&mut s, &mut batch);
    let entries = batch.outbox.expect("written");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].send_at, Some(5_000));
    assert!(!entries[0].queued);
    // Unchanged: not written again; an edited text is.
    let mut batch = Batch::default();
    collect_outbox(&mut s, &mut batch);
    assert!(batch.outbox.is_none());
    s.workspace.set_scheduled_text(&id, "edited");
    let mut batch = Batch::default();
    collect_outbox(&mut s, &mut batch);
    assert_eq!(batch.outbox.unwrap()[0].message.msg, "edited");
    // A restart puts it back in the queue, not in the timeline.
    let mut s2 = thread_server();
    restore_outbox(&mut s2, entries);
    assert_eq!(s2.workspace.scheduled().len(), 1);
    assert_eq!(s2.workspace.outbox_items().count(), 0);
    assert!(!s2.cache.is_queued(&id));
    // Not connected: within the grace time it waits, later it is missed.
    assert!(tick_scheduled(&mut s2, 5_000).is_empty());
    assert_eq!(s2.workspace.scheduled().len(), 1);
    assert_eq!(
        tick_scheduled(&mut s2, 5_001 + MISSED_GRACE_MS),
        Vec::<String>::new(),
        "signed out: nothing happens"
    );
    // Sent now: a queued outbox entry, waiting for the connection.
    let e = s2.workspace.take_scheduled_now(&id, 9_000).unwrap();
    enqueue_scheduled(&mut s2, e.message);
    assert!(s2.cache.is_queued(&id));
    assert!(s2.workspace.scheduled().is_empty());
    let item = s2.workspace.outbox_items().next().unwrap();
    assert!(matches!(item.state, DeliveryState::Failed { .. }));
    // Queued, it stays known as a scheduled one across a restart (its
    // final failure goes back to the scheduled ones).
    s2.cache.outbox_restored = true;
    let mut batch = Batch::default();
    collect_outbox(&mut s2, &mut batch);
    let entries = batch.outbox.expect("written");
    assert!(entries[0].queued && entries[0].scheduled && entries[0].send_at.is_none());
    let mut s3 = thread_server();
    restore_outbox(&mut s3, entries);
    assert!(s3.cache.is_queued(&id) && s3.cache.scheduled.contains(&id));
}

#[test]
fn thread_data_is_written_live_and_throttled() {
    let mut s = thread_server();
    let t0 = Instant::now();
    let min = |m: u64| t0 + Duration::from_secs(m * 60);
    assert!(collect(&mut s, true, t0).is_none(), "not live yet");
    go_live(&mut s);
    assert!(collect(&mut s, false, t0).is_some(), "first live pass");
    assert!(collect(&mut s, false, min(5)).is_none(), "nothing changed");
    s.workspace
        .apply_thread_parents(vec![thread_parent("k", 1)]);
    let at = min(5);
    assert_eq!(collect(&mut s, false, at).unwrap().parents.len(), 1);
    s.workspace
        .apply_thread_parents(vec![thread_parent("k", 2)]);
    assert!(collect(&mut s, false, at).is_none(), "throttled");
    assert!(collect(&mut s, true, at).is_some(), "a full write");
    // A change marked after this pass took the pending changes (the
    // thread config is applied after the cache pass) is still seen.
    s.workspace.take_changes();
    s.workspace.set_thread_config(
        rustket_core::config::ThreadsMode::UnreadKept,
        [("a", "k"), ("a", "k2")],
    );
    s.workspace.take_changes();
    assert!(collect(&mut s, false, min(7)).is_some());
    assert!(collect(&mut s, false, min(9)).is_none());
}

#[test]
fn quitting_writes_the_thread_data_once_live() {
    let mut s = thread_server();
    assert!(quit_batch(&s).threads.is_none());
    go_live(&mut s);
    s.workspace
        .apply_thread_parents(vec![thread_parent("k", 1)]);
    let b = quit_batch(&s);
    let t = b.threads.unwrap();
    assert_eq!(t.parents.len(), 1);
    assert!(b.interrupted_uploads.is_none());
}

/// Quitting records the running uploads (reported at the next start as
/// cut by the quit); a suspension does not: the app names them at once.
#[test]
fn a_suspension_does_not_record_running_uploads() {
    let entry = rustket_core::config::ServerEntry {
        id: rustket_core::ServerId("s-cache-suspend-uploads".into()),
        url: "http://localhost:3000".into(),
        ..Default::default()
    };
    let s = ServerState::from_entry(&entry, &Default::default()).unwrap();
    let handle = crate::room::upload::register_pending(s.id.as_str(), "report.pdf");
    assert_eq!(
        quit_batch(&s).interrupted_uploads,
        Some(vec!["report.pdf".to_owned()])
    );
    assert!(suspend_batch(&s).interrupted_uploads.is_none());
    crate::room::upload::cancel_server(s.id.as_str());
    assert!(handle.is_aborted());
}

#[tokio::test(flavor = "multi_thread")]
async fn queued_messages_go_out_in_order_one_at_a_time() {
    let (server, log) = stub(answer).await;
    let tls = crate::session::tls_for(&[]).unwrap();
    let rest = RestClient::new(server, &tls).unwrap();
    let items = vec![
        queued("a", "R1", 1_000, false),
        queued("bad", "R1", 2_000, false),
        queued("c", "R1", 3_000, false),
        queued("d", "R2", 4_000, false),
        queued("gone", "R3", 5_000_000, true),
    ];
    let results: Vec<Sent> = send_in_order(rest, items).collect().await;
    let got: Vec<(&str, &str)> = results
        .iter()
        .map(|r| {
            let o = match &r.outcome {
                Outcome::Sent(_) => "sent",
                Outcome::Deleted => "deleted",
                Outcome::Failed(_) => "failed",
                Outcome::Skipped(_) => "skipped",
            };
            (r.id.as_str(), o)
        })
        .collect();
    assert_eq!(
        got,
        vec![
            ("a", "sent"),
            ("bad", "failed"),
            ("c", "skipped"),
            ("d", "sent"),
            ("gone", "deleted"),
        ]
    );
    let calls: Vec<String> = log
        .lock()
        .unwrap()
        .iter()
        .map(|(path, body)| {
            let endpoint = path.split('?').next().unwrap_or_default().to_owned();
            match serde_json::from_str::<serde_json::Value>(body) {
                Ok(v) if v["message"]["_id"].is_string() => {
                    format!("{endpoint} {}", v["message"]["_id"].as_str().unwrap())
                }
                _ => endpoint,
            }
        })
        .collect();
    assert_eq!(
        calls,
        vec![
            "/api/v1/chat.sendMessage a",
            "/api/v1/chat.sendMessage bad",
            // A failed send checks whether the message exists.
            "/api/v1/chat.getMessage",
            "/api/v1/chat.sendMessage d",
            // Possibly delivered before quitting: looked up, then the
            // deletions; never sent again.
            "/api/v1/chat.getMessage",
            "/api/v1/chat.syncMessages",
        ]
    );
}

// --- The write, seed and open rules, through `after_update`, `update` and
// a real cache on disk (they move into the core; these tests stay). ---

use rocketchat::models::{Paginated, Room, Subscription, User, UserRef};
use rustket_core::cache::{CacheDb, CachedState};
use rustket_core::secrets::{MemoryStore, SecretBackend, SwitchableStore};
use rustket_core::sync::InitialData;
use rustket_core::workspace::Change;

const UID: &str = "me";
/// Longest wait for the cache worker in these tests.
const WAIT: Duration = Duration::from_secs(10);

/// An app with one server signed in as [`UID`], caching under a temporary
/// directory. Its first update asked for the cache to be opened
/// (`ServerCache::is_opening`); the tests open it themselves ([`Env::open`]).
struct Env {
    tmp: tempfile::TempDir,
    app: App,
    sid: ServerId,
    /// The server's cache directory.
    dir: PathBuf,
}

impl Env {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let cfg_dir = tmp.path().join("config");
        let mut cfg = rustket_core::config::AppConfig::default();
        crate::legal::accept_terms(&mut cfg);
        let mut entry = rustket_core::config::ServerEntry::new("http://localhost:3000", "Local");
        entry.user_id = Some(UID.into());
        let sid = cfg.add_server(entry);
        cfg.active_server = Some(sid.clone());
        cfg.save(&cfg_dir).unwrap();
        let base = tmp.path().join("offline");
        let (mut app, _) = App::new(crate::app::Flags {
            config_dir: Some(cfg_dir),
            cache_dir: Some(tmp.path().join("images")),
            offline_cache: Some(base.clone()),
            secrets: crate::app::SecretsMode::Memory,
            ..Default::default()
        });
        let _ = app.update(Message::SecretsReady(crate::message::SecretsReady {
            store: Arc::new(SwitchableStore::new(
                Box::new(MemoryStore::new()),
                SecretBackend::Memory,
                None,
            )),
            tokens: vec![(sid.clone(), Some("tok".into()))],
            notices: vec![],
        }));
        let dir = server_dir(&base, &sid);
        let e = Self { tmp, app, sid, dir };
        assert!(e.s().cache.is_opening(), "the first update asked to open");
        e
    }

    fn s(&self) -> &ServerState {
        &self.app.servers[&self.sid]
    }

    fn sm(&mut self) -> &mut ServerState {
        self.app.servers.get_mut(&self.sid).unwrap()
    }

    fn ws(&mut self) -> &mut Workspace {
        &mut self.sm().workspace
    }

    /// One cache pass of the server, as `App::after_update` runs it (before
    /// it takes the workspace's changes).
    fn pass(&mut self) -> Task<Message> {
        let s = self.app.servers.get_mut(&self.sid).unwrap();
        after_update(s, &self.app.offline, None)
    }

    /// A pass, then the changes are taken (what the app does next).
    fn pass_and_take(&mut self) {
        let _ = self.pass();
        self.ws().take_changes();
    }

    /// The seeds a pass asks for (its changes are then taken).
    async fn seeds(&mut self) -> Vec<Msg> {
        let task = self.pass();
        self.ws().take_changes();
        outputs(task)
            .await
            .into_iter()
            .filter_map(|m| match m {
                Message::Cache(m @ Msg::Timeline(..)) => Some(m),
                _ => None,
            })
            .collect()
    }

    /// The open the first update asked for arrives.
    async fn open(&mut self) {
        let r = CacheHandle::open(self.dir.clone(), UID.into(), None).await;
        let _ = self.opened(UID, r.map_err(|e| e.to_string()));
        assert!(self.s().cache.is_open());
    }

    fn opened(&mut self, user: &str, r: Result<Opened, String>) -> Task<Message> {
        update(
            &mut self.app,
            Msg::Opened(self.sid.clone(), user.into(), Box::new(r)),
        )
    }

    fn handle(&self) -> CacheHandle {
        self.s().cache.handle().unwrap().clone()
    }

    /// Waits until the writes queued so far are in the file.
    fn flush(&self) {
        assert!(self.handle().flush_blocking(WAIT), "queued writes done");
    }

    /// A second connection to the server's cache file.
    fn db(&self) -> CacheDb {
        CacheDb::open(&self.dir, UID).unwrap().0
    }

    fn stored(&self) -> CachedState {
        self.db().load_state().unwrap()
    }

    fn stored_unread(&self, rid: &str) -> Option<u64> {
        self.stored()
            .subscriptions
            .iter()
            .find(|s| s.rid == rid)
            .map(|s| s.unread)
    }

    fn stored_ids(&self, key: &TimelineKey) -> Option<Vec<String>> {
        self.db()
            .load_timeline(key)
            .unwrap()
            .map(|t| t.messages.into_iter().map(|m| m.id).collect())
    }

    fn stored_keys(&self) -> Vec<TimelineKey> {
        self.db().timeline_keys().unwrap()
    }

    /// Writes `rows` as the stored timeline of `key`, around the rules.
    fn write_stray(&self, key: TimelineKey, rows: &[&str]) {
        let rid = key.rid.clone();
        self.handle().write(Batch {
            timelines: vec![CachedTimeline {
                key,
                parent: None,
                messages: rows.iter().map(|id| msg(id, &rid, 5)).collect(),
            }],
            ..Default::default()
        });
        self.flush();
    }
}

/// Runs `task` to its end and returns the messages it produced.
async fn outputs(task: Task<Message>) -> Vec<Message> {
    let Some(s) = iced_runtime::task::into_stream(task) else {
        return Vec::new();
    };
    tokio::time::timeout(WAIT, s.collect::<Vec<_>>())
        .await
        .expect("the task ends")
        .into_iter()
        .filter_map(|a| match a {
            iced_runtime::Action::Output(m) => Some(m),
            _ => None,
        })
        .collect()
}

/// Waits until `ok` holds (polling), at most [`WAIT`].
async fn wait_until(what: &str, mut ok: impl FnMut() -> bool) {
    let until = Instant::now() + WAIT;
    while !ok() {
        assert!(Instant::now() < until, "timed out waiting: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn sub(rid: &str, unread: u64) -> Subscription {
    Subscription {
        id: format!("s-{rid}"),
        rid: rid.into(),
        name: rid.into(),
        open: true,
        unread,
        ..Default::default()
    }
}

fn room(rid: &str) -> Room {
    Room {
        id: rid.into(),
        name: Some(rid.into()),
        ..Default::default()
    }
}

fn msg(id: &str, rid: &str, ms: i64) -> RcMessage {
    RcMessage {
        id: id.into(),
        rid: rid.into(),
        msg: format!("text {id}"),
        ts: RcDate::from_millis(ms),
        u: UserRef {
            id: "U2".into(),
            username: Some("bob".into()),
            name: None,
        },
        ..Default::default()
    }
}

fn reply(id: &str, rid: &str, tmid: &str, ms: i64) -> RcMessage {
    RcMessage {
        tmid: Some(tmid.into()),
        ..msg(id, rid, ms)
    }
}

fn parent(id: &str, rid: &str, ms: i64) -> RcMessage {
    RcMessage {
        tcount: Some(1),
        tlm: RcDate::from_millis(ms + 1),
        ..msg(id, rid, ms)
    }
}

/// The initial load: subscribed rooms `rids`.
fn load_initial(ws: &mut Workspace, rids: &[&str]) {
    ws.apply_initial(InitialData {
        me: User {
            id: UID.into(),
            username: Some(UID.into()),
            ..Default::default()
        },
        subscriptions: rids.iter().map(|r| sub(r, 0)).collect(),
        rooms: rids.iter().map(|r| room(r)).collect(),
        next_since: RcDate::from_millis(1),
        ..Default::default()
    });
}

/// Opens room `rid` and gives it its first page.
fn first_page(ws: &mut Workspace, rid: &str, page: Vec<RcMessage>) {
    ws.open_room(rid);
    let (cursor, ticket) = ws.begin_load_older_ticket(rid).unwrap();
    assert!(ws.finish_load_older_ticket(rid, ticket, cursor, Ok(page)));
    assert!(ws.timeline(rid).unwrap().pagination.loaded);
}

/// Opens thread `tmid` of `rid` and gives it its first page.
fn thread_page(ws: &mut Workspace, rid: &str, tmid: &str, page: Vec<RcMessage>) {
    ws.open_thread(rid, tmid);
    let (_, ticket) = ws.begin_load_thread_ticket(tmid).unwrap();
    let page = Paginated {
        count: page.len() as u64,
        total: page.len() as u64,
        raw_len: page.len(),
        items: page,
        ..Default::default()
    };
    assert!(ws.finish_load_thread_ticket(tmid, ticket, Ok(page)));
    assert!(ws.thread(tmid).unwrap().pagination.loaded);
}

/// Writes `state` and `timelines` into the cache of [`UID`] in `dir` (a
/// cache left by an earlier run).
fn earlier_run(
    dir: &std::path::Path,
    user: &str,
    state: CachedState,
    timelines: Vec<CachedTimeline>,
) {
    let (mut db, _) = CacheDb::open(dir, user).unwrap();
    db.write(Batch {
        full: Some(Box::new(state)),
        timelines,
        ..Default::default()
    })
    .unwrap();
}

fn cached_rooms(rids: &[&str]) -> CachedState {
    CachedState {
        me: Some(User {
            id: UID.into(),
            username: Some(UID.into()),
            ..Default::default()
        }),
        subscriptions: rids.iter().map(|r| sub(r, 0)).collect(),
        rooms: rids.iter().map(|r| room(r)).collect(),
        ..Default::default()
    }
}

/// The app runs the cache pass before it takes the workspace's changes:
/// documents follow the changes the pass still sees. A change taken before
/// the pass is not written (until it changes again or a full write).
#[tokio::test(flavor = "multi_thread")]
async fn documents_are_written_from_the_changes_the_app_has_not_taken_yet() {
    let mut e = Env::new();
    e.open().await;
    load_initial(e.ws(), &["a", "b"]);
    let _ = e.app.update(Message::Noop);
    e.flush();
    assert_eq!(e.stored_unread("b"), Some(0), "the first live pass");
    e.ws().apply_subscription(Change::Updated, sub("b", 5));
    let _ = e.app.update(Message::Noop);
    e.flush();
    assert_eq!(e.stored_unread("b"), Some(5));
    // Taken before the app's next update: its pass does not see it.
    e.ws().apply_subscription(Change::Updated, sub("b", 7));
    e.ws().take_changes();
    e.ws().apply_subscription(Change::Updated, sub("a", 3));
    let _ = e.app.update(Message::Noop);
    e.flush();
    assert_eq!(e.stored_unread("a"), Some(3), "the pass ran and wrote");
    assert_eq!(
        e.stored_unread("b"),
        Some(5),
        "a taken change is not written"
    );
}

/// Loaded timelines of joined rooms (and loaded threads, with their parent)
/// are written when their epoch or version changed since their last write;
/// pending messages stay out; an unloaded timeline and a previewed room (no
/// subscription) are never written.
#[tokio::test(flavor = "multi_thread")]
async fn timelines_are_written_again_only_when_their_instance_or_version_changed() {
    let mut e = Env::new();
    e.open().await;
    load_initial(e.ws(), &["a", "b", "c"]);
    e.pass_and_take();
    let a = TimelineKey::room("a");
    let b = TimelineKey::room("b");
    let ws = e.ws();
    first_page(
        ws,
        "a",
        vec![msg("m1", "a", 10_000), parent("t1", "a", 11_000)],
    );
    let pending = ws.new_local_message("a", "pending text", None, false);
    ws.add_pending(pending);
    thread_page(ws, "a", "t1", vec![reply("r1", "a", "t1", 12_000)]);
    // Opened without its first page; a realtime message shows in it.
    ws.open_room("c");
    ws.apply_message(msg("c1", "c", 13_000));
    assert_eq!(ws.timeline("c").unwrap().messages().count(), 1);
    // Previewed: no subscription.
    first_page(ws, "p", vec![msg("p1", "p", 14_000)]);
    e.pass_and_take();
    e.flush();
    assert_eq!(e.stored_ids(&a).unwrap(), ["m1", "t1"], "pending excluded");
    let thread = e
        .db()
        .load_timeline(&TimelineKey::thread("a", "t1"))
        .unwrap()
        .unwrap();
    assert_eq!(thread.parent.map(|p| p.id).as_deref(), Some("t1"));
    assert!(thread.messages.iter().any(|m| m.id == "r1"));
    let keys = e.stored_keys();
    assert!(!keys.contains(&TimelineKey::room("c")), "not loaded");
    assert!(!keys.contains(&TimelineKey::room("p")), "previewed");

    // Changed, same instance and version: not written again (the rows
    // written around the rules stay).
    e.write_stray(a.clone(), &["stray"]);
    let before = e
        .s()
        .workspace
        .timeline("a")
        .map(|t| (t.epoch(), t.version()));
    e.ws().open_room("a");
    assert!(e.s().workspace.pending_changes().timelines.contains("a"));
    assert_eq!(
        e.s()
            .workspace
            .timeline("a")
            .map(|t| (t.epoch(), t.version())),
        before
    );
    e.pass_and_take();
    e.flush();
    assert_eq!(e.stored_ids(&a).unwrap(), ["stray"]);

    // A new message (version): written again.
    e.ws().apply_message(msg("m2", "a", 30_000));
    e.pass_and_take();
    e.flush();
    assert_eq!(e.stored_ids(&a).unwrap(), ["m1", "t1", "m2"]);

    // Reset: not loaded, so not written; its new first page is.
    e.ws().reset_room_timelines("a");
    e.pass_and_take();
    e.flush();
    assert_eq!(e.stored_ids(&a).unwrap(), ["m1", "t1", "m2"]);
    first_page(e.ws(), "a", vec![msg("m9", "a", 40_000)]);
    e.pass_and_take();
    e.flush();
    assert_eq!(e.stored_ids(&a).unwrap(), ["m9"]);

    // Another instance at the same version (closed and opened again):
    // written again.
    first_page(e.ws(), "b", vec![msg("b1", "b", 10_000)]);
    e.pass_and_take();
    e.flush();
    assert_eq!(e.stored_ids(&b).unwrap(), ["b1"]);
    let first = e
        .s()
        .workspace
        .timeline("b")
        .map(|t| (t.epoch(), t.version()))
        .unwrap();
    e.write_stray(b.clone(), &["stray"]);
    e.ws().close_room("b");
    first_page(e.ws(), "b", vec![msg("b1", "b", 10_000)]);
    let second = e
        .s()
        .workspace
        .timeline("b")
        .map(|t| (t.epoch(), t.version()))
        .unwrap();
    assert!(
        first.0 != second.0 && first.1 == second.1,
        "{first:?} {second:?}"
    );
    e.pass_and_take();
    e.flush();
    assert_eq!(e.stored_ids(&b).unwrap(), ["b1"]);
}

/// A cache opened after the initial load (and one cleared in Settings)
/// is written in full at the next pass: every document and every loaded
/// room timeline. Loaded thread timelines are not part of a full write: they
/// are written when they change (today's behaviour, kept on purpose).
#[tokio::test(flavor = "multi_thread")]
async fn a_full_write_takes_documents_and_room_timelines_but_not_thread_timelines() {
    let mut e = Env::new();
    let ws = e.ws();
    load_initial(ws, &["a"]);
    first_page(
        ws,
        "a",
        vec![msg("m1", "a", 10_000), parent("t1", "a", 11_000)],
    );
    thread_page(ws, "a", "t1", vec![reply("r1", "a", "t1", 12_000)]);
    ws.take_changes();
    e.open().await;
    let thread = TimelineKey::thread("a", "t1");
    for round in ["opened after the initial load", "cleared"] {
        assert!(e.s().workspace.pending_changes().is_empty());
        e.pass_and_take();
        e.flush();
        assert_eq!(e.stored_unread("a"), Some(0), "{round}");
        assert!(e.stored().me.is_some(), "{round}");
        assert_eq!(
            e.stored_ids(&TimelineKey::room("a")).unwrap(),
            ["m1", "t1"],
            "{round}"
        );
        assert!(!e.stored_keys().contains(&thread), "{round}");
        // Settings → Storage → Clear: written again in full.
        e.handle().clear().await.unwrap();
        assert!(e.stored().subscriptions.is_empty() && e.stored_keys().is_empty());
        let _ = update(&mut e.app, Msg::Cleared(Ok(())));
    }
}

/// Until the workspace holds data the server delivered in this session (no
/// initial load yet, or the cache is what is shown), a pass writes no
/// documents and no timelines; the outbox is written.
#[tokio::test(flavor = "multi_thread")]
async fn before_the_initial_load_only_the_outbox_is_written() {
    // No initial load yet.
    let mut e = Env::new();
    e.open().await;
    let ws = e.ws();
    ws.apply_subscription(Change::Inserted, sub("a", 0));
    ws.apply_room(Change::Inserted, room("a"));
    first_page(ws, "a", vec![msg("m1", "a", 10_000)]);
    let pending = ws.new_local_message("a", "offline text", None, false);
    ws.add_pending(pending);
    e.pass_and_take();
    e.flush();
    let stored = e.stored();
    assert!(stored.subscriptions.is_empty() && stored.rooms.is_empty() && stored.me.is_none());
    assert!(e.stored_keys().is_empty());
    let outbox = e.db().load_outbox().unwrap();
    assert_eq!(outbox.len(), 1, "the pass ran and wrote");
    assert_eq!(outbox[0].message.msg, "offline text");

    // The cache is shown.
    let mut e = Env::new();
    earlier_run(
        &e.dir,
        UID,
        cached_rooms(&["a"]),
        vec![CachedTimeline {
            key: TimelineKey::room("a"),
            parent: None,
            messages: vec![msg("c1", "a", 5_000)],
        }],
    );
    e.open().await;
    assert!(e.s().workspace.from_cache());
    let ws = e.ws();
    // A sync time without the initial load (only a delta sets it so):
    // the cache is still what is shown.
    ws.apply_delta(rustket_core::sync::DeltaData {
        next_since: RcDate::from_millis(1),
        ..Default::default()
    });
    assert!(ws.last_sync().is_some() && ws.from_cache());
    ws.apply_subscription(Change::Updated, sub("a", 9));
    first_page(ws, "a", vec![msg("m1", "a", 10_000)]);
    let pending = ws.new_local_message("a", "offline text", None, false);
    ws.add_pending(pending);
    e.pass_and_take();
    e.flush();
    assert_eq!(e.stored_unread("a"), Some(0));
    assert_eq!(e.stored_ids(&TimelineKey::room("a")).unwrap(), ["c1"]);
    assert_eq!(
        e.db().load_outbox().unwrap().len(),
        1,
        "the pass ran and wrote"
    );
}

/// Later's data is written once live, when it changed, at most every
/// minute (right away with a full write); after the first write only the
/// messages that changed and the ids gone.
#[test]
fn later_is_written_when_changed_at_most_every_minute_and_as_a_delta() {
    let later = |s: &mut ServerState, full: bool, now: Instant| {
        if full && live(&s.workspace) {
            s.cache.core.rewrite_all();
        }
        s.cache.core.collect(&s.workspace, now, None).later
    };
    let ids = |l: &rustket_core::cache::CachedLater| {
        let mut ids: Vec<String> = l.messages.iter().map(|m| m.id.clone()).collect();
        ids.sort();
        ids
    };
    let mut s = thread_server();
    s.workspace.set_later_tracking(true);
    let t0 = Instant::now();
    let at = |secs: u64| t0 + Duration::from_secs(secs);
    assert!(later(&mut s, true, at(0)).is_none(), "not live");
    go_live(&mut s);
    s.workspace
        .set_message_starred(&msg("m1", "a", 1_000), true);
    let l = later(&mut s, false, at(0)).unwrap();
    assert!(!l.delta);
    assert_eq!(ids(&l), ["m1"]);
    assert!(later(&mut s, false, at(120)).is_none(), "unchanged");
    s.workspace
        .set_message_starred(&msg("m2", "a", 2_000), true);
    let l = later(&mut s, false, at(120)).unwrap();
    assert!(l.delta);
    assert_eq!(ids(&l), ["m2"]);
    assert!(l.removed.is_empty());
    s.workspace
        .set_message_starred(&msg("m3", "a", 3_000), true);
    assert!(later(&mut s, false, at(150)).is_none(), "within a minute");
    let l = later(&mut s, false, at(180)).unwrap();
    assert!(l.delta);
    assert_eq!(ids(&l), ["m3"]);
    s.workspace
        .set_message_starred(&msg("m1", "a", 1_000), false);
    let l = later(&mut s, false, at(240)).unwrap();
    assert!(l.delta);
    assert!(l.messages.is_empty());
    assert_eq!(l.removed, ["m1"]);
    let l = later(&mut s, true, at(241)).unwrap();
    assert!(!l.delta, "a full write");
    assert_eq!(ids(&l), ["m2", "m3"]);
}

/// While the cache is shown or the server is not connected, a timeline
/// opened without its first page (in the changes the pass sees, not seeded)
/// asks for its cached rows, once per timeline instance; rows for an older
/// instance seed nothing.
#[tokio::test(flavor = "multi_thread")]
async fn opened_timelines_ask_for_their_cached_rows_once_per_instance_while_offline() {
    let mut e = Env::new();
    earlier_run(
        &e.dir,
        UID,
        cached_rooms(&["a", "b", "c"]),
        vec![
            CachedTimeline {
                key: TimelineKey::room("a"),
                parent: None,
                messages: vec![msg("c1", "a", 5_000), msg("c2", "a", 6_000)],
            },
            CachedTimeline {
                key: TimelineKey::thread("a", "t1"),
                parent: Some(parent("t1", "a", 4_000)),
                messages: vec![reply("r1", "a", "t1", 7_000)],
            },
        ],
    );
    e.open().await;
    assert!(e.s().workspace.from_cache());
    e.ws().take_changes();
    let seeded = |e: &Env, rid: &str| e.s().workspace.timeline(rid).unwrap().has_seeded();

    e.ws().open_room("a");
    e.ws().open_thread("a", "t1");
    let asked = e.seeds().await;
    assert_eq!(asked.len(), 2);
    for m in asked {
        let _ = update(&mut e.app, m);
    }
    let ids: Vec<&str> = e
        .s()
        .workspace
        .timeline("a")
        .unwrap()
        .messages()
        .map(|m| m.id.as_str())
        .collect();
    assert_eq!(ids, ["c1", "c2"]);
    let t = e.s().workspace.thread("t1").unwrap();
    assert!(t.has_seeded());
    assert!(t.messages().any(|m| m.id == "r1"));
    // Seeded: not asked again.
    e.ws().open_room("a");
    assert!(e.seeds().await.is_empty());
    // Nothing cached: asked once for this instance.
    e.ws().open_room("b");
    assert_eq!(e.seeds().await.len(), 1);
    e.ws().open_room("b");
    assert!(e.seeds().await.is_empty(), "once per instance");
    // Only what the pass sees changed.
    e.ws().open_room("c");
    e.ws().take_changes();
    assert!(e.seeds().await.is_empty());
    // A new instance asks again; rows for the old one seed nothing.
    e.ws().close_room("a");
    e.ws().open_room("a");
    let old = e.seeds().await;
    assert_eq!(old.len(), 1);
    e.ws().close_room("a");
    e.ws().open_room("a");
    for m in old {
        let _ = update(&mut e.app, m);
    }
    assert!(!seeded(&e, "a"), "an older instance's rows");
    let asked = e.seeds().await;
    assert_eq!(asked.len(), 1);
    for m in asked {
        let _ = update(&mut e.app, m);
    }
    assert!(seeded(&e, "a"));

    // Live and connected: nothing is asked; disconnected again: asked.
    load_initial(e.ws(), &["a", "b", "c"]);
    e.ws().apply_connection(ConnectionState::Connected);
    assert!(!e.s().workspace.from_cache());
    e.ws().take_changes();
    e.ws().close_room("b");
    e.ws().open_room("b");
    assert!(e.seeds().await.is_empty(), "connected");
    e.ws().apply_connection(ConnectionState::Disconnected);
    e.ws().close_room("b");
    e.ws().open_room("b");
    assert_eq!(e.seeds().await.len(), 1, "disconnected");
}

/// An open that arrives for another account, or after the account signed
/// out, is dropped: nothing of it is installed or shown.
#[tokio::test(flavor = "multi_thread")]
async fn an_open_for_another_account_or_after_sign_out_is_dropped() {
    let mut e = Env::new();
    let other = e.tmp.path().join("other");
    earlier_run(&other, "other", cached_rooms(&["z"]), Vec::new());
    let r = CacheHandle::open(other, "other".into(), None).await;
    let _ = e.opened("other", r.map_err(|x| x.to_string()));
    assert!(!e.s().cache.is_open());
    assert!(e.s().cache.is_opening(), "still waiting for its own");
    assert!(!e.s().workspace.from_cache());
    assert!(e.s().workspace.room("z").is_none());

    earlier_run(&e.dir, UID, cached_rooms(&["z"]), Vec::new());
    e.sm().credentials = None;
    let r = CacheHandle::open(e.dir.clone(), UID.into(), None).await;
    let _ = e.opened(UID, r.map_err(|x| x.to_string()));
    assert!(!e.s().cache.is_open());
    assert!(e.s().workspace.room("z").is_none());
    assert!(e.dir.exists(), "not purged: kept");
}

/// A cache that cannot be opened is not tried again in this run (its
/// outbox and scheduled messages are not kept on disk).
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_open_is_not_tried_again_in_this_run() {
    let mut e = Env::new();
    let _ = e.opened(UID, Err("boom".into()));
    assert!(!e.s().cache.is_opening() && !e.s().cache.is_open());
    assert!(!e.s().cache.persists(&e.app.offline));
    for _ in 0..2 {
        let _ = e.pass();
        assert!(!e.s().cache.is_opening(), "not opened again");
    }
    let _ = e.app.update(Message::Noop);
    assert!(!e.s().cache.is_opening(), "not opened again");
}

/// A cache purged (sign-out) while it was opening is deleted again when
/// the late open arrives (the open recreated it).
#[tokio::test(flavor = "multi_thread")]
async fn a_cache_purged_while_opening_is_deleted_when_the_open_arrives() {
    let mut e = Env::new();
    let sid = e.sid.clone();
    outputs(purge(&mut e.app, &sid)).await;
    assert!(!e.s().cache.is_opening());
    let r = CacheHandle::open(e.dir.clone(), UID.into(), None).await;
    assert!(e.dir.exists());
    outputs(e.opened(UID, r.map_err(|x| x.to_string()))).await;
    let dir = e.dir.clone();
    wait_until("the late open's directory is deleted", || !dir.exists()).await;
    assert!(!e.s().cache.is_open());
}

/// A policy close queues the thread and Later data (live) and drops the
/// handle; the next pass opens the cache again and takes the outbox back.
#[tokio::test(flavor = "multi_thread")]
async fn a_policy_close_writes_later_and_the_next_pass_opens_again() {
    let mut e = Env::new();
    e.open().await;
    let ws = e.ws();
    ws.set_later_tracking(true);
    load_initial(ws, &["a"]);
    let pending = ws.new_local_message("a", "offline text", None, false);
    let id = pending.id.clone();
    ws.add_pending(pending);
    e.pass_and_take();
    e.flush();
    assert!(e.s().cache.is_queued(&id));
    // Within a minute of the last write: not written by a pass.
    e.ws().set_message_starred(&msg("m1", "a", 1_000), true);
    e.pass_and_take();
    e.flush();
    assert!(e.stored().later.messages.is_empty());

    close(e.sm());
    assert!(!e.s().cache.is_open() && !e.s().cache.is_queued(&id));
    let db_dir = e.dir.clone();
    wait_until("the close's batch is written", || {
        CacheDb::open(&db_dir, UID)
            .and_then(|(db, _)| db.load_state())
            .is_ok_and(|s| s.later.messages.iter().any(|m| m.id == "m1"))
    })
    .await;

    let task = e.pass();
    assert!(e.s().cache.is_opening());
    for m in outputs(task).await {
        if let Message::Cache(m) = m {
            let _ = update(&mut e.app, m);
        }
    }
    assert!(e.s().cache.is_open());
    e.pass_and_take();
    e.flush();
    assert!(e.s().cache.is_queued(&id), "the outbox is back");
    assert_eq!(e.db().load_outbox().unwrap().len(), 1);
}

/// No open starts: the pass asks for nothing and the cache is not opening.
async fn no_open(e: &mut Env, what: &str) {
    let task = e.pass();
    assert!(!e.s().cache.is_opening(), "{what}");
    assert!(outputs(task).await.is_empty(), "{what}");
}

/// The one deletion `task` reports (`Msg::Deleted`), successful.
async fn deletion(task: Task<Message>) -> Message {
    let mut out = outputs(task).await;
    assert_eq!(out.len(), 1);
    let m = out.remove(0);
    assert!(matches!(m, Message::Cache(Msg::Deleted(_, Ok(())))));
    m
}

/// The one deletion `task` reports (`Msg::Deleted`) while the test holds the
/// directory's database open (an open in flight): Windows refuses to delete
/// a file another handle holds (a sharing violation or access denied, after
/// `destroy`'s retries), other systems delete it.
async fn deletion_while_open(task: Task<Message>) -> Message {
    let mut out = outputs(task).await;
    assert_eq!(out.len(), 1);
    let m = out.remove(0);
    match &m {
        Message::Cache(Msg::Deleted(_, Ok(()))) => {}
        Message::Cache(Msg::Deleted(_, Err(e)))
            if cfg!(windows) && (e.contains("(os error 32)") || e.contains("(os error 5)")) => {}
        Message::Cache(Msg::Deleted(_, r)) => panic!("the deletion: {r:?}"),
        _ => panic!("not a deletion"),
    }
    m
}

/// Signing out and in again as the same account while the first open is
/// in flight: no second open starts while the directory is busy; the
/// first open arrives late and is not installed (nothing of the cache is
/// applied, its outbox is not restored) but destroyed; once that deletion
/// reported, the app's pass opens the cache again and it is the one kept.
#[tokio::test(flavor = "multi_thread")]
async fn signing_in_again_during_an_open_keeps_the_installed_cache() {
    let mut e = Env::new();
    let sid = e.sid.clone();
    let (mut db, _) = CacheDb::open(&e.dir, UID).unwrap();
    db.write(Batch {
        full: Some(Box::new(cached_rooms(&["z"]))),
        outbox: Some(vec![OutboxEntry {
            message: msg("q1", "z", 5),
            queued: true,
            maybe_sent: false,
            error: None,
            send_at: None,
            scheduled: false,
            reactions: Vec::new(),
        }]),
        ..Default::default()
    })
    .unwrap();
    drop(db);
    // The first open has read the cache; signed out before it arrives and
    // signed in again at once.
    let first = CacheHandle::open(e.dir.clone(), UID.into(), None).await;
    let purged = purge(&mut e.app, &sid);
    no_open(&mut e, "busy: the purge's deletion runs").await;
    // `first` holds the database open (see `deletion_while_open`).
    let _ = e.app.update(deletion_while_open(purged).await);
    no_open(&mut e, "busy: the late open is awaited").await;

    let destroy = e.opened(UID, first.map_err(|x| x.to_string()));
    assert!(!e.s().cache.is_open() && !e.s().cache.is_opening());
    assert!(!e.s().workspace.from_cache());
    assert!(e.s().workspace.room("z").is_none());
    assert!(!e.s().cache.is_queued("q1"), "the outbox is not restored");
    assert_eq!(e.s().workspace.outbox_items().count(), 0);
    no_open(&mut e, "busy: the late open's deletion runs").await;
    let done = deletion(destroy).await;
    assert!(!e.dir.exists(), "the late open destroyed");
    // The app's pass after the report opens the cache.
    let _ = e.app.update(done);
    assert!(e.s().cache.is_opening());
    e.open().await;
    assert!(!e.s().workspace.from_cache() && !e.s().cache.is_queued("q1"));

    load_initial(e.ws(), &["a"]);
    e.pass_and_take();
    e.flush();
    assert!(
        e.dir.join("cache.sqlite").exists(),
        "the installed cache's file"
    );
    assert_eq!(e.stored_unread("a"), Some(0), "a write lands in it");
}

/// Deleting a signed-out account's cache does not delete the cache a new
/// sign-in opens in the same directory: no open starts while the deletion
/// runs; after it reported, the app's pass opens and the file stays.
#[tokio::test(flavor = "multi_thread")]
async fn a_purge_does_not_delete_the_cache_of_the_next_sign_in() {
    let mut e = Env::new();
    e.open().await;
    let sid = e.sid.clone();
    let purged = purge(&mut e.app, &sid);
    no_open(&mut e, "busy: the deletion runs").await;
    let done = deletion(purged).await;
    no_open(&mut e, "busy until it reported").await;
    let _ = e.app.update(done);
    assert!(e.s().cache.is_opening());
    e.open().await;
    load_initial(e.ws(), &["a"]);
    e.pass_and_take();
    e.flush();
    assert!(
        e.dir.join("cache.sqlite").exists(),
        "the new sign-in's cache file"
    );
    assert_eq!(e.stored_unread("a"), Some(0));
}

/// "Clear" deletes the directory of a signed-out account's cache itself and
/// keeps it busy until it finished: a sign-in meanwhile does not open it.
#[tokio::test(flavor = "multi_thread")]
async fn a_cleared_directory_is_not_opened_until_the_clear_finished() {
    let mut e = Env::new();
    e.open().await;
    let sid = e.sid.clone();
    let creds = e.sm().credentials.take();
    let purged = purge(&mut e.app, &sid);
    let _ = e.app.update(deletion(purged).await);
    assert!(!e.app.offline.purged.busy(&e.dir));
    let clear = clear_all(&mut e.app);
    e.sm().credentials = creds;
    no_open(&mut e, "busy: Clear deletes it").await;
    let cleared = outputs(clear).await;
    no_open(&mut e, "busy until `Msg::Cleared`").await;
    assert_eq!(cleared.len(), 1);
    for m in cleared {
        let _ = e.app.update(m);
    }
    assert!(e.s().cache.is_opening(), "the app's pass opens it");
}

/// A second "Clear" while one is in flight does nothing: it yields no
/// message and marks nothing, so the directory stays busy until the first
/// `Msg::Cleared` and is free after it.
#[tokio::test(flavor = "multi_thread")]
async fn a_second_clear_while_one_runs_does_nothing() {
    let mut e = Env::new();
    e.open().await;
    let sid = e.sid.clone();
    e.sm().credentials = None;
    let purged = purge(&mut e.app, &sid);
    let _ = e.app.update(deletion(purged).await);
    let first = clear_all(&mut e.app);
    let second = clear_all(&mut e.app);
    assert!(outputs(second).await.is_empty());
    assert_eq!(e.app.offline.clearing_dirs, [e.dir.clone()]);
    assert!(e.app.offline.purged.busy(&e.dir));
    let cleared = outputs(first).await;
    assert!(e.app.offline.purged.busy(&e.dir), "until `Msg::Cleared`");
    assert_eq!(cleared.len(), 1);
    for m in cleared {
        let _ = e.app.update(m);
    }
    assert!(!e.app.offline.purged.busy(&e.dir));
    assert!(!e.app.offline.clearing);
}

/// A server removed while its purged open is in flight: the late open
/// arrives for no server and is deleted again (one `Msg::Deleted`); after
/// both deletions reported the directory is free.
#[tokio::test(flavor = "multi_thread")]
async fn a_late_open_of_a_removed_server_is_deleted() {
    let mut e = Env::new();
    let sid = e.sid.clone();
    let late = CacheHandle::open(e.dir.clone(), UID.into(), None).await;
    let purged = purge(&mut e.app, &sid);
    e.app.servers.remove(&sid);
    // `late` holds the database open (see `deletion_while_open`).
    let first = deletion_while_open(purged).await;
    let task = update(
        &mut e.app,
        Msg::Opened(
            sid.clone(),
            UID.into(),
            Box::new(late.map_err(|x| x.to_string())),
        ),
    );
    let second = deletion(task).await;
    assert!(!e.dir.exists(), "the late open deleted");
    assert!(e.app.offline.purged.busy(&e.dir));
    for m in [first, second] {
        let Message::Cache(m) = m else { unreachable!() };
        let _ = update(&mut e.app, m);
    }
    assert!(!e.app.offline.purged.busy(&e.dir));
}
