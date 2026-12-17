//! The offline cache of an account: the rooms saved by one run show at the
//! next start before the server answers, the first load replaces them, and
//! every sign-out and the removal of the server delete them. Runs over the
//! same directories and host store use two `Rustket` objects, the first
//! dropped before the second starts.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustket_core::ServerId;
use rustket_core::cache::{CacheDb, CachedState, FILE_NAME, server_dir};
use rustket_ffi::{
    Account, AccountPhase, AccountSnapshot, HostDirs, PresenceStatus, RoomListSnapshot, Rustket,
    SignedOutReason,
};
use serde_json::{Value, json};
use support::account::*;
use support::mock_rc::{Gate, MockRc, Reply, UID, WAIT, fixture};
use support::{block_on_foreign, proxied};

/// The room the second run's load no longer has.
const DROPPED: &str = "6aef4adcf7fd70825211750c";

/// The account's offline cache directory.
fn saved_dir(dirs: &HostDirs, sid: &str) -> PathBuf {
    server_dir(
        &Path::new(&dirs.data_dir).join("offline"),
        &ServerId(sid.to_owned()),
    )
}

/// Waits (at most [`WAIT`]) until the saved state of `sid` satisfies `cond`.
/// The database is opened anew for each look and closed at once, so that
/// nothing here holds the file across a facade call (Windows would refuse
/// its deletion).
fn wait_saved(dirs: &HostDirs, sid: &str, cond: impl Fn(&CachedState) -> bool) {
    wait_saved_db(dirs, sid, UID, |db| db.load_state().is_ok_and(|s| cond(&s)));
}

/// Waits (at most [`WAIT`]) until the saved data of `sid`, opened as user
/// `uid` (the cache of another user is emptied by the open: always the
/// signed-in user's), satisfies `cond`; opened anew for each look, as
/// [`wait_saved`].
fn wait_saved_db(dirs: &HostDirs, sid: &str, uid: &str, cond: impl Fn(&mut CacheDb) -> bool) {
    let dir = saved_dir(dirs, sid);
    let deadline = Instant::now() + WAIT;
    loop {
        if dir.join(FILE_NAME).exists()
            && let Ok((mut db, _)) = CacheDb::open(&dir, uid)
            && cond(&mut db)
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for saved data"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The saved state holds every subscription of the fixture.
fn rooms_saved(s: &CachedState) -> bool {
    s.me.is_some() && s.subscriptions.len() == 6
}

/// The rooms of a list.
fn rids(list: &RoomListSnapshot) -> Vec<String> {
    let mut rids: Vec<String> = list
        .sections
        .iter()
        .flat_map(|s| s.rooms.iter().map(|r| r.rid.clone()))
        .collect();
    rids.sort();
    rids
}

/// Signs in on new directories with secrets in `store`, waits until the
/// rooms are saved and drops the `Rustket`. Returns the directories, the
/// server id and the rooms the list showed.
fn first_run(mock: &MockRc, name: &str, store: &Arc<HostStore>) -> (HostDirs, String, Vec<String>) {
    let (rk, account, dirs) = account_with_store(mock, name, store);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let sid = account.server_id();
    wait_until("the stored token", || {
        store.entries().contains_key(&token_entry(&sid))
    });
    wait_saved(&dirs, &sid, rooms_saved);
    let shown = rids(&account.room_list());
    assert!(
        account.state().saved_data.is_none(),
        "live data shown as saved"
    );
    drop((rk, account));
    (dirs, sid, shown)
}

/// The second `Rustket` on `dirs`, with an observer on its only account.
fn second_run(
    dirs: &HostDirs,
    store: &Arc<HostStore>,
) -> (Arc<Rustket>, Arc<Account>, Arc<Recorder>) {
    let rk = start_with_store(dirs, store);
    let sid = rk.accounts()[0].server_id.clone();
    let account = rk.account(sid).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    (rk, account, rec)
}

fn showing_saved(s: &AccountSnapshot) -> bool {
    s.phase == AccountPhase::SignedIn && s.saved_data.is_some()
}

#[test]
fn saved_rooms_show_before_the_server_answers() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (dirs, _sid, shown) = first_run(&mock, "offline-show", &store);
    // The server is unreachable: nothing it sends can be what shows.
    mock.refuse(true);
    let (_rk, account, rec) = second_run(&dirs, &store);
    let state = rec.wait_state("saved data", showing_saved);
    let saved = state.saved_data.unwrap();
    assert!(saved.at_ms.is_some_and(|t| t > 0), "{saved:?}");
    let me = state.me.expect("the saved user");
    assert_eq!(me.user_id, UID);
    assert_eq!(me.status, PresenceStatus::Offline);
    let list = rec.wait_list("the saved rooms", |l| !l.sections.is_empty());
    assert!(!list.loaded);
    assert_eq!(rids(&list), shown);
    assert!(account.state().saved_data.is_some());
}

#[test]
fn the_first_load_replaces_saved_rooms() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (dirs, _sid, shown) = first_run(&mock, "offline-replace", &store);
    assert!(shown.iter().any(|r| r == DROPPED));
    // The second run's load waits for the test, and lacks one room.
    let gate = Gate::new();
    let mut subs: Value = serde_json::from_str(&fixture("subscriptions_get.json")).unwrap();
    subs["update"]
        .as_array_mut()
        .unwrap()
        .retain(|s| s["rid"] != DROPPED);
    mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(200, subs).held(&gate),
    );
    let (_rk, _account, rec) = second_run(&dirs, &store);
    rec.wait_state("saved data", showing_saved);
    let saved = rec.wait_list("the saved rooms", |l| !l.sections.is_empty());
    assert!(!saved.loaded);
    assert_eq!(rids(&saved), shown);

    mock.wait_request(|r| r.is("GET", "/api/v1/subscriptions.get"));
    gate.open();
    let loaded = rec.wait_list("the loaded rooms", |l| l.loaded);
    let expected: Vec<String> = shown.iter().filter(|r| *r != DROPPED).cloned().collect();
    assert_eq!(rids(&loaded), expected);
    rec.wait_state("the saved data replaced", |s| {
        s.phase == AccountPhase::SignedIn && s.saved_data.is_none() && s.me.is_some()
    });
    // No list between the saved one and the loaded one was empty.
    let seen = rec.seen.lock().unwrap();
    let first = seen.lists.iter().position(|l| !rids(l).is_empty()).unwrap();
    assert!(
        seen.lists[first..].iter().all(|l| !rids(l).is_empty()),
        "an empty list between the saved and the loaded rooms"
    );
    // Once loaded, the state no longer says saved.
    let last = seen.states.last().unwrap();
    assert!(last.saved_data.is_none(), "{last:?}");
}

#[test]
fn logout_deletes_the_saved_data_before_it_returns() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, dirs) = account_on(&mock, "offline-logout");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let sid = account.server_id();
    wait_saved(&dirs, &sid, rooms_saved);
    let a = account.clone();
    assert_eq!(
        block_on_foreign(async move { a.logout(false).await }),
        Ok(())
    );
    // The reply waited for the deletion.
    assert!(!saved_dir(&dirs, &sid).exists());
    let state = account.state();
    assert!(state.saved_data.is_none(), "{state:?}");
}

#[test]
fn removing_a_server_deletes_its_saved_data() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (rk, account, dirs) = account_on(&mock, "offline-remove");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let sid = account.server_id();
    wait_saved(&dirs, &sid, rooms_saved);
    let (r, id) = (rk.clone(), sid.clone());
    assert_eq!(
        block_on_foreign(async move { r.remove_server(id).await }),
        Ok(())
    );
    assert!(!saved_dir(&dirs, &sid).exists());
}

#[test]
fn a_rejected_token_deletes_the_saved_data() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (dirs, sid, _shown) = first_run(&mock, "offline-rejected", &store);
    mock.accept_token(false);
    let (_rk, _account, rec) = second_run(&dirs, &store);
    rec.wait_state("signed out", signed_out(SignedOutReason::Rejected));
    let dir = saved_dir(&dirs, &sid);
    wait_until("the saved data deleted", || !dir.exists());
    // An open in flight at the sign-out does not bring it back.
    std::thread::sleep(Duration::from_millis(500));
    assert!(!dir.exists(), "the saved data came back");
    let state = rec.wait_state("signed out", signed_out(SignedOutReason::Rejected));
    assert!(state.saved_data.is_none());
}

#[test]
fn a_change_after_the_first_write_is_saved() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, dirs) = account_on(&mock, "offline-change");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let sid = account.server_id();
    wait_saved(&dirs, &sid, rooms_saved);
    let subs: Value = serde_json::from_str(&fixture("subscriptions_get.json")).unwrap();
    let mut sub = subs["update"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["rid"] == "GENERAL")
        .unwrap()
        .clone();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis();
    sub["fname"] = json!("renamed while live");
    sub["_updatedAt"] = json!({ "$date": now });
    mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", sub]),
    );
    wait_saved(&dirs, &sid, |s| {
        s.subscriptions
            .iter()
            .any(|x| x.fname.as_deref() == Some("renamed while live"))
    });
}

/// The user another sign-in on the same server brings.
const OTHER_UID: &str = "u-other-user";

#[test]
fn another_user_never_sees_the_last_users_saved_data() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (dirs, sid, _shown) = first_run(&mock, "offline-other", &store);
    let dir = saved_dir(&dirs, &sid);
    // A copy an earlier open moved aside holds the last user's data too.
    let aside = dir.join(format!("{FILE_NAME}.broken"));
    std::fs::write(&aside, b"the last user's rooms").unwrap();
    // Its token is gone: the next start shows the login and keeps the data.
    store.map.lock().unwrap().remove(&token_entry(&sid));
    let (_rk, account, rec) = second_run(&dirs, &store);
    rec.wait_state("the login", |s| {
        s.phase == AccountPhase::SignedOut { reason: None }
    });
    assert!(dir.join(FILE_NAME).exists() && aside.exists());

    mock.set_user(OTHER_UID);
    let a = account.clone();
    block_on_foreign(async move { a.reload_login_options().await }).unwrap();
    sign_in(&account, &rec);
    assert_eq!(account.state().me.unwrap().user_id, OTHER_UID);
    wait_until("the last user's saved data deleted", || !aside.exists());
    wait_saved_db(&dirs, &sid, OTHER_UID, |db| {
        db.load_state().is_ok_and(|s| {
            s.me.as_ref().is_some_and(|m| m.id == OTHER_UID) && s.subscriptions.len() == 6
        })
    });
    let seen = rec.seen.lock().unwrap();
    let shown = seen.states.iter().find(|s| s.saved_data.is_some());
    assert!(
        shown.is_none(),
        "saved data shown to another user: {shown:?}"
    );
}

#[test]
fn saved_messages_never_reach_the_log() {
    use support::rooms::{
        MAIN, RoomRec, RoomsMock, T0, first_page, live_message, open, push_message, subscriptions,
    };

    if proxied() {
        return;
    }
    const NAME: &str = "saved-room-name-3f9a";
    const BODY: &str = "saved-body-c41e";
    let logs = logs();
    let mock = MockRc::start();
    let _rooms = RoomsMock::install(&mock);
    let subs: Vec<Value> = subscriptions()
        .into_iter()
        .map(|mut s| {
            if s["rid"] == MAIN {
                s["fname"] = json!(NAME);
                s["name"] = json!(NAME);
            }
            s
        })
        .collect();
    let subs = json!({"update": subs, "remove": [], "success": true});
    mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(200, subs.clone()),
    );
    let store = Arc::new(HostStore::default());
    let (rk, account, dirs) = account_with_store(&mock, "offline-logs", &store);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let sid = account.server_id();
    let obs = RoomRec::new();
    let room = open(&account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    push_message(&mock, live_message(MAIN, "m-saved", T0 + 500_000, BODY));
    obs.wait_timeline("the live message", |t| {
        t.rows.iter().any(|r| r.id == "m-saved")
    });
    let key = rustket_core::cache::TimelineKey::room(MAIN);
    wait_saved_db(&dirs, &sid, UID, |db| {
        db.load_timeline(&key)
            .ok()
            .flatten()
            .is_some_and(|t| t.messages.iter().any(|m| m.id == "m-saved"))
    });
    drop((room, obs, rk, account));

    // The next start shows the saved data, then loads; then a sign-out.
    let gate = Gate::new();
    mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(200, subs).held(&gate),
    );
    let (_rk, account, rec) = second_run(&dirs, &store);
    rec.wait_state("saved data", showing_saved);
    gate.open();
    rec.wait_list("the loaded rooms", |l| l.loaded);
    let a = account.clone();
    assert_eq!(
        block_on_foreign(async move { a.logout(false).await }),
        Ok(())
    );
    let outputs = logs.flushed_since_start();
    assert!(!outputs.is_empty());
    for out in &outputs {
        for secret in [NAME, BODY, support::mock_rc::TOKEN] {
            assert!(!out.contains(secret), "{secret} in {out}");
        }
    }
}
