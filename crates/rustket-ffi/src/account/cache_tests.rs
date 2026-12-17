#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use rocketchat::Credentials;
use rustket_core::cache::account::Pass;
use rustket_core::cache::{Batch, CacheDb, CachedState};

use super::*;
use crate::AppShared;
use crate::account::actor::tests::{app, bare_actor, done_within, next_done};

const WAIT: Duration = Duration::from_secs(10);
/// A window in which nothing must be posted.
const QUIET: Duration = Duration::from_millis(300);

/// An actor of server `name` (not running) with user `u1` signed in.
fn signed_in(app: &Arc<AppShared>, name: &str) -> Actor {
    let (mut actor, _cmd) = bare_actor(app, ServerId(name.to_owned()), "http://127.0.0.1:1");
    actor.credentials = Some(Credentials::new("u1", "token-1"));
    actor
}

/// Writes saved data of `u1` (its own user) into `dir`.
fn save(dir: &Path) {
    let me: rocketchat::models::User =
        serde_json::from_value(serde_json::json!({"_id": "u1", "username": "ann"})).unwrap();
    let (mut db, _) = CacheDb::open(dir, "u1").unwrap();
    db.write(Batch {
        full: Some(Box::new(CachedState {
            me: Some(me),
            ..Default::default()
        })),
        ..Default::default()
    })
    .unwrap();
}

/// The next cache result `actor` gets (at most [`WAIT`]).
fn next_cache(actor: &mut Actor) -> CacheDone {
    match next_done(actor) {
        Done::Cache(d) => d,
        _ => panic!("another result was posted"),
    }
}

fn wait_free(offline: &OfflineShared, dir: &Path) {
    runtime::runtime()
        .unwrap()
        .block_on(async { tokio::time::timeout(WAIT, offline.wait_free(dir)).await })
        .expect("the directory stays busy");
}

#[test]
fn a_busy_directory_defers_the_open() {
    let (_rk, app, _listener) = app();
    let mut actor = signed_in(&app, "busy");
    let dir = app.offline.dir(&actor.sid);
    app.offline.lock().deleting(dir.clone());

    pass(&mut actor);
    assert!(
        !actor.cache.cache.is_opening(),
        "an open of a busy directory"
    );
    assert!(actor.cache.waiting);
    // One waiter only, and nothing posted while the directory is busy.
    pass(&mut actor);
    assert!(done_within(&mut actor, QUIET).is_none());

    app.offline.deleted(&dir);
    let free = next_cache(&mut actor);
    assert!(matches!(free, CacheDone::Free));
    done(&mut actor, free);
    assert!(!actor.cache.waiting);
    pass(&mut actor);
    assert!(actor.cache.cache.is_opening());
    let opened = next_cache(&mut actor);
    assert!(matches!(opened, CacheDone::Opened { .. }));
    done(&mut actor, opened);
    assert!(actor.cache.cache.is_open());
}

/// Asks `actor`'s open (without a task), purges its state while that open
/// is in flight, and once the purge's own deletion removed the directory
/// runs the open here on saved data of `u1`. Returns the open's result.
fn purged_open(
    app: &Arc<AppShared>,
    actor: &mut Actor,
) -> (String, PathBuf, Result<Opened, String>) {
    let dir = app.offline.dir(&actor.sid);
    save(&dir);
    let req = {
        let purged = app.offline.lock();
        match actor
            .cache
            .cache
            .pass(&app.offline.base, &actor.sid, Some("u1"), None, &purged)
        {
            Pass::Open(req) => req,
            _ => panic!("no open asked"),
        }
    };
    assert_eq!(purge(actor), dir);
    let deadline = Instant::now() + WAIT;
    while dir.exists() {
        assert!(Instant::now() < deadline, "the purge deleted nothing");
        std::thread::sleep(Duration::from_millis(5));
    }
    // The open recreates it, with saved data.
    save(&dir);
    let result = runtime::runtime()
        .unwrap()
        .block_on(CacheHandle::open(req.dir.clone(), req.user.clone(), None))
        .map_err(|e| e.to_string());
    assert!(result.is_ok());
    (req.user, req.dir, result)
}

#[test]
fn a_late_open_after_a_sign_out_is_destroyed() {
    let (_rk, app, _listener) = app();
    let mut actor = signed_in(&app, "late");
    let (user, dir, result) = purged_open(&app, &mut actor);
    pass(&mut actor);
    assert!(!actor.cache.cache.is_opening());
    assert!(actor.cache.waiting, "no wait for the purged directory");
    // The directory waits for the late open.
    assert!(done_within(&mut actor, QUIET).is_none());

    let late = CacheDone::Opened {
        user,
        dir: dir.clone(),
        result: Box::new(result),
    };
    done(&mut actor, late);
    assert!(!actor.ws.from_cache(), "a purged open was shown");
    assert!(!actor.cache.cache.is_open());
    assert!(saved_data(&actor).is_none());

    let free = next_cache(&mut actor);
    assert!(matches!(free, CacheDone::Free));
    assert!(!dir.exists(), "the late open's directory was not deleted");
    done(&mut actor, free);
    // The next sign-in opens a fresh cache.
    pass(&mut actor);
    let fresh = next_cache(&mut actor);
    done(&mut actor, fresh);
    assert!(actor.cache.cache.is_open());
    assert!(!actor.ws.from_cache());
}

#[test]
fn an_open_that_outlives_its_actor_is_handled() {
    let (_rk, app, _listener) = app();
    let mut actor = signed_in(&app, "outlived");
    let (user, dir, result) = purged_open(&app, &mut actor);
    // Queued when the actor ends: its drain hands it over.
    assert!(
        actor
            .done_tx
            .send(Done::Cache(CacheDone::Opened {
                user,
                dir: dir.clone(),
                result: Box::new(result),
            }))
            .is_ok()
    );
    drop(actor);
    wait_free(&app.offline, &dir);
    assert!(!dir.exists());
}

#[test]
fn an_open_whose_actor_and_drain_are_gone_is_handled_by_its_task() {
    let (_rk, app, _listener) = app();
    let mut actor = signed_in(&app, "orphan");
    let (user, dir, result) = purged_open(&app, &mut actor);
    let (tx, sid) = (actor.done_tx.clone(), actor.sid.clone());
    drop(actor);
    post_opened(&tx, &app.offline, &sid, user, dir.clone(), result);
    wait_free(&app.offline, &dir);
    assert!(!dir.exists());
}

#[test]
fn a_failed_open_leaves_no_cache_for_the_run() {
    let (_rk, app, _listener) = app();
    // The base is a file: no directory can be made under it.
    std::fs::create_dir_all(app.offline.base.parent().unwrap()).unwrap();
    std::fs::write(&app.offline.base, b"not a directory").unwrap();
    let mut actor = signed_in(&app, "failed");

    pass(&mut actor);
    let failed = next_cache(&mut actor);
    assert!(matches!(&failed, CacheDone::Opened { result, .. } if result.is_err()));
    done(&mut actor, failed);
    assert!(actor.cache.cache.open_failed());
    // Not tried again in this run.
    pass(&mut actor);
    assert!(!actor.cache.cache.is_opening());
    assert!(done_within(&mut actor, QUIET).is_none());
    assert!(saved_data(&actor).is_none());
}

// --- the hold after a failed write ---------------------------------------

const S: Duration = Duration::from_secs(1);

#[test]
fn hold_starts_at_ten_seconds() {
    let t0 = Instant::now();
    let mut h = WriteHold::default();
    assert!(h.may_write(t0));
    h.failed(t0);
    assert!(!h.may_write(t0));
    assert!(!h.may_write(t0 + 10 * S - Duration::from_millis(1)));
    assert!(h.may_write(t0 + 10 * S));
}

#[test]
fn hold_doubles_while_writes_keep_failing_up_to_five_minutes() {
    let mut now = Instant::now();
    let mut h = WriteHold::default();
    let mut steps = Vec::new();
    for _ in 0..8 {
        h.failed(now);
        let until = h.until.unwrap();
        steps.push((until - now).as_secs());
        // The write after the hold fails at once.
        now = until;
        assert!(h.may_write(now));
        h.ok(now);
    }
    assert_eq!(steps, [10, 20, 40, 80, 160, 300, 300, 300]);
}

#[test]
fn hold_is_forgotten_a_full_step_after_it_ended() {
    let t0 = Instant::now();
    let mut h = WriteHold::default();
    h.failed(t0);
    h.failed(t0 + 10 * S);
    // The step is 20 s, the hold ends at 30 s: kept until 50 s.
    h.ok(t0 + 49 * S);
    assert_eq!(h.step, Some(20 * S));
    h.ok(t0 + 50 * S);
    assert_eq!(h.step, None);
    assert!(h.may_write(t0 + 50 * S));
    h.failed(t0 + 60 * S);
    assert_eq!(h.until, Some(t0 + 70 * S), "not started again at 10 s");
}

#[test]
fn a_failed_write_holds_the_writes_of_the_passes_after_it() {
    let t0 = Instant::now();
    let mut h = WriteHold::default();
    assert!(h.after_pass(false, t0));
    assert!(!h.after_pass(true, t0), "written right after a failure");
    assert!(!h.after_pass(false, t0 + 9 * S));
    assert!(h.after_pass(false, t0 + 10 * S));
    // That write failed too: 20 s.
    assert!(!h.after_pass(true, t0 + 11 * S));
    assert!(!h.after_pass(false, t0 + 30 * S));
    assert!(h.after_pass(false, t0 + 31 * S));
    // It did not: forgotten 20 s after the hold ended.
    assert!(h.after_pass(false, t0 + 51 * S));
    assert!(!h.after_pass(true, t0 + 52 * S));
    assert!(
        h.after_pass(false, t0 + 62 * S),
        "the step was not forgotten"
    );
}

/// An account whose actor stopped (it never purged): removing its server
/// deletes its saved data all the same.
#[test]
fn removing_a_stopped_account_deletes_its_saved_data() {
    use rustket_core::config::ServerEntry;
    use rustket_core::login::LoginMeta;

    use crate::account::actor::Cmd;
    use crate::account::restore::StartMode;

    let (rk, app, listener) = app();
    let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let sid = app
        .config
        .edit(|c| c.add_server(ServerEntry::new(url, "Chat")))
        .unwrap();
    let mode = StartMode::SignedOut {
        meta: LoginMeta::default(),
        version: None,
    };
    let account = app.spawn_account(sid.clone(), mode).unwrap();
    account.send(Cmd::Panic).unwrap();
    let deadline = Instant::now() + WAIT;
    while !account.shared.is_stopped() {
        assert!(Instant::now() < deadline, "the account did not stop");
        std::thread::sleep(Duration::from_millis(5));
    }
    let dir = app.offline.dir(&sid);
    save(&dir);
    let removed = runtime::runtime()
        .unwrap()
        .block_on(rk.remove_server(sid.as_str().to_owned()));
    assert_eq!(removed, Ok(()));
    assert!(
        !dir.exists(),
        "the saved data of a stopped account was kept"
    );
}

// --- what the snapshot says, the wake-up, the start ------------------------

#[test]
fn saved_data_only_while_from_cache() {
    use rocketchat::models::User;
    use rustket_core::sync::InitialData;

    let (_rk, app, _listener) = app();
    let mut actor = signed_in(&app, "shown");
    save(&app.offline.dir(&actor.sid));
    assert!(saved_data(&actor).is_none(), "nothing opened yet");
    pass(&mut actor);
    let opened = next_cache(&mut actor);
    done(&mut actor, opened);
    assert!(actor.ws.from_cache());
    let saved = saved_data(&actor).expect("the saved data is shown");
    assert!(saved.at_ms.is_some_and(|t| t > 0), "{saved:?}");
    // The first load replaces it; the cache stays open.
    actor.ws.apply_initial(InitialData {
        me: User {
            id: "u1".into(),
            ..Default::default()
        },
        ..Default::default()
    });
    assert!(actor.cache.cache.is_open());
    assert!(saved_data(&actor).is_none(), "live data said to be saved");

    // A sign-out while the saved data is shown.
    let mut actor = signed_in(&app, "shown-out");
    save(&app.offline.dir(&actor.sid));
    pass(&mut actor);
    let opened = next_cache(&mut actor);
    done(&mut actor, opened);
    assert!(saved_data(&actor).is_some());
    {
        // It fetches the login options in a task.
        let _rt = runtime::runtime().unwrap().enter();
        crate::account::signout::logged_out(&mut actor, "rejected");
    }
    assert!(saved_data(&actor).is_none(), "saved data after a sign-out");
}

#[test]
fn wait_free_misses_no_wakeup() {
    let (_rk, app, _listener) = app();
    let offline = app.offline.clone();
    let dir = offline.base.join("wake");
    let rt = runtime::runtime().unwrap();
    // A waiter of a busy directory waits until its deletion reports.
    offline.lock().deleting(dir.clone());
    let (o, d) = (offline.clone(), dir.clone());
    let waiter = rt.spawn(async move { o.wait_free(&d).await });
    std::thread::sleep(QUIET);
    assert!(!waiter.is_finished(), "a busy directory read as free");
    offline.deleted(&dir);
    rt.block_on(async { tokio::time::timeout(WAIT, waiter).await })
        .expect("the waiter missed the deletion")
        .unwrap();
    // Deletions reported while waiters start: none is missed.
    for _ in 0..300 {
        offline.lock().deleting(dir.clone());
        let waiters: Vec<_> = (0..4)
            .map(|_| {
                let (o, d) = (offline.clone(), dir.clone());
                rt.spawn(async move { o.wait_free(&d).await })
            })
            .collect();
        let (o, d) = (offline.clone(), dir.clone());
        let reporter = std::thread::spawn(move || o.deleted(&d));
        rt.block_on(async {
            for w in waiters {
                tokio::time::timeout(WAIT, w)
                    .await
                    .expect("a waiter missed the deletion")
                    .unwrap();
            }
        });
        reporter.join().unwrap();
    }
}

/// Configures a server (no saved user unless `user`) and returns its id.
fn configure(app: &Arc<AppShared>, user: Option<&str>) -> ServerId {
    use rustket_core::config::ServerEntry;

    let mut entry = ServerEntry::new("http://127.0.0.1:1".to_owned(), "Chat");
    entry.user_id = user.map(str::to_owned);
    app.config.edit(|c| c.add_server(entry)).unwrap()
}

/// A directory with one file in it.
fn filled(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("cache.sqlite"), b"saved").unwrap();
}

#[test]
fn the_sweep_deletes_only_unconfigured_directories() {
    let (_rk, app, _listener) = app();
    let sid = configure(&app, None);
    let kept = app.offline.dir(&sid);
    let gone = app.offline.base.join("removed-server");
    let busy = app.offline.base.join("being-deleted");
    for dir in [&kept, &gone, &busy] {
        filled(dir);
    }
    // A file beside them is no server's directory: left alone.
    std::fs::write(app.offline.base.join("note"), b"x").unwrap();
    app.offline.lock().deleting(busy.clone());

    let task = sweep(&app).unwrap();
    runtime::runtime()
        .unwrap()
        .block_on(async { tokio::time::timeout(WAIT, task).await })
        .expect("the sweep did not end")
        .unwrap();
    assert!(
        kept.exists(),
        "a configured server's saved data was deleted"
    );
    assert!(!gone.exists(), "a removed server's saved data was kept");
    assert!(busy.exists(), "a directory busy with a deletion was swept");
    assert!(app.offline.base.join("note").exists());
    let purged = app.offline.lock();
    assert!(!purged.busy(&gone), "the sweep's deletion was not reported");
    assert!(purged.busy(&busy), "another deletion's report was taken");
}

#[test]
fn an_account_without_a_saved_user_deletes_its_leftovers() {
    use crate::account::restore::StartMode;

    let (_rk, app, _listener) = app();
    let sid = configure(&app, None);
    let dir = app.offline.dir(&sid);
    save(&dir);
    let _account = app.spawn_account(sid, StartMode::Restore).unwrap();
    let deadline = Instant::now() + WAIT;
    while dir.exists() || app.offline.lock().busy(&dir) {
        assert!(Instant::now() < deadline, "the leftovers were kept");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A saved user whose token cannot be read (missing, or the store not
/// usable yet) is not signed in: the saved data stays (the same user's
/// sign-in shows it).
#[test]
fn a_saved_user_without_a_token_keeps_the_saved_data() {
    use crate::account::restore::StartMode;
    use crate::dto::account::AccountPhase;

    let (_rk, app, _listener) = app();
    let sid = configure(&app, Some("u1"));
    let dir = app.offline.dir(&sid);
    save(&dir);
    let account = app.spawn_account(sid, StartMode::Restore).unwrap();
    let deadline = Instant::now() + WAIT;
    while account.state().phase == AccountPhase::Restoring {
        assert!(Instant::now() < deadline, "the token read did not end");
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(QUIET);
    assert!(
        dir.join("cache.sqlite").exists(),
        "the saved data was deleted"
    );
    assert!(!app.offline.lock().busy(&dir));
}

/// `logout` answers only once its account's directory is free: another
/// deletion of it still running holds the answer back.
#[test]
fn logout_answers_only_after_the_saved_data_is_deleted() {
    use crate::account::signout::{self, SignOutCmd};

    let (_rk, app, _listener) = app();
    let mut actor = signed_in(&app, "logout-wait");
    let dir = app.offline.dir(&actor.sid);
    app.offline.lock().deleting(dir.clone());
    let (reply, mut answer) = tokio::sync::oneshot::channel();
    {
        let _rt = runtime::runtime().unwrap().enter();
        let _ = signout::handle(
            &mut actor,
            SignOutCmd::Logout {
                everywhere: false,
                reply,
            },
        );
    }
    let rt = runtime::runtime().unwrap();
    assert!(
        rt.block_on(async { tokio::time::timeout(QUIET, &mut answer).await })
            .is_err(),
        "answered while a deletion of the saved data runs"
    );
    app.offline.deleted(&dir);
    let answer = rt
        .block_on(async { tokio::time::timeout(WAIT, answer).await })
        .expect("no answer once the saved data was deleted")
        .unwrap();
    assert_eq!(answer, Ok(()));
}
