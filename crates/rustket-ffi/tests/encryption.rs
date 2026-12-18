//! The account's end-to-end encryption keys (`docs/mobile.md`, "End-to-end
//! encryption"): the manager's life with the session, the passphrase calls,
//! the secrets at sign-out, nothing secret in a snapshot, an error or a log.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use rustket_core::ServerId;
use rustket_core::e2e::{pending_passphrase_secret, private_key_secret};
use rustket_core::secrets::SERVICE;
use rustket_ffi::{
    Account, AccountPhase, AccountSnapshot, EncryptedMark, EncryptedReason, Encryption,
    EncryptionFailure, FfiError, HostDirs, MessageBody, MessageRow, Refusal, Rustket,
    SignedOutReason, TimelineSnapshot,
};
use serde_json::{Value, json};
use support::account::*;
use support::mock_rc::{Gate, MockRc, Reply, UID, fixture};
use support::rooms::{ENC, RoomsMock};
use support::{block_on_foreign, proxied};

/// Key generation and PBKDF2 run unoptimised in the test build.
const KEYS_WAIT: Duration = Duration::from_secs(120);

/// The interop vectors: a key pair, its backup and passphrase, a room key
/// wrapped for the public key.
fn interop() -> Value {
    serde_json::from_str(&fixture("e2e/webcrypto_interop.json")).unwrap()
}

fn field(name: &str) -> String {
    interop()[name].as_str().unwrap().to_owned()
}

/// The backup's passphrase.
fn passphrase() -> String {
    field("node_backup_password")
}

/// `e2e.fetchMyKeys` with the interop key pair (`keys`), or none.
fn my_keys(keys: bool) -> Reply {
    if keys {
        Reply::json(
            200,
            json!({
                "public_key": field("public_key"),
                "private_key": field("node_backup"),
                "success": true,
            }),
        )
    } else {
        Reply::json(200, json!({"success": true}))
    }
}

fn ok() -> Reply {
    Reply::json(200, json!({"success": true}))
}

/// The mock with the test rooms, E2E on and the key routes; `keys`: the
/// server holds the interop key pair.
fn mock(keys: bool) -> (MockRc, Arc<RoomsMock>) {
    let mock = MockRc::start();
    let rooms = RoomsMock::install(&mock);
    mock.set_setting("E2E_Enable", json!(true));
    mock.route("GET", "/api/v1/e2e.fetchMyKeys", my_keys(keys));
    mock.route("POST", "/api/v1/e2e.setUserPublicAndPrivateKeys", ok());
    mock.route("POST", "/api/v1/e2e.requestSubscriptionKeys", ok());
    (mock, rooms)
}

struct Signed {
    rk: Arc<Rustket>,
    account: Arc<Account>,
    rec: Arc<Recorder>,
    sid: String,
    dirs: HostDirs,
}

/// A signed-in account on `mock` with secrets in `store`.
fn signed_in(mock: &MockRc, name: &str, store: &Arc<HostStore>) -> Signed {
    signed_in_with(mock, name, store, |_| {})
}

/// [`signed_in`]; `before` runs once the server is added, before the login.
fn signed_in_with(
    mock: &MockRc,
    name: &str,
    store: &Arc<HostStore>,
    before: impl FnOnce(&str),
) -> Signed {
    let (rk, account, dirs) = account_with_store(mock, name, store);
    let sid = account.server_id();
    before(&sid);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    Signed {
        rk,
        account,
        rec,
        sid,
        dirs,
    }
}

fn entry(key: String) -> (String, String) {
    (SERVICE.to_owned(), key)
}

fn private_entry(sid: &str) -> (String, String) {
    entry(private_key_secret(&ServerId(sid.to_owned()), UID))
}

fn pending_entry(sid: &str) -> (String, String) {
    entry(pending_passphrase_secret(&ServerId(sid.to_owned()), UID))
}

/// The interop private key cached in `store` for `sid`'s user: the
/// manager loads it without a passphrase when it matches the server's.
fn cache_key(store: &HostStore, sid: &str) {
    store
        .map
        .lock()
        .unwrap()
        .insert(private_entry(sid), field("private_key").into_bytes());
}

fn stored(store: &HostStore, e: &(String, String)) -> Option<String> {
    store
        .entries()
        .get(e)
        .map(|v| String::from_utf8(v.clone()).unwrap())
}

fn wait_encryption(rec: &Recorder, what: &str, e: Encryption) -> AccountSnapshot {
    let deadline = std::time::Instant::now() + KEYS_WAIT;
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        let found = {
            let seen = rec.seen.lock().unwrap();
            seen.states.last().filter(|s| s.encryption == e).cloned()
        };
        if let Some(s) = found {
            return s;
        }
        assert!(!left.is_zero(), "timed out waiting for {what}");
        let seen = rec.seen.lock().unwrap();
        let _ = rec
            .changed
            .wait_timeout(seen, left.min(Duration::from_millis(200)))
            .unwrap();
    }
}

fn unlock(account: &Arc<Account>, p: &str) -> Result<(), FfiError> {
    let (a, p) = (account.clone(), p.to_owned());
    block_on_foreign(async move { a.encryption_unlock(p).await })
}

fn generated(account: &Arc<Account>) -> Result<String, FfiError> {
    let a = account.clone();
    block_on_foreign(async move { a.encryption_passphrase().await })
}

fn saved(account: &Arc<Account>) -> Result<(), FfiError> {
    let a = account.clone();
    block_on_foreign(async move { a.encryption_passphrase_saved().await })
}

fn pending(account: &Arc<Account>) -> Result<bool, FfiError> {
    let a = account.clone();
    block_on_foreign(async move { a.encryption_pending_passphrase().await })
}

fn logout(account: &Arc<Account>) -> Result<(), FfiError> {
    let a = account.clone();
    block_on_foreign(async move { a.logout(false).await })
}

fn e2e_requests(mock: &MockRc) -> Vec<String> {
    mock.requests()
        .into_iter()
        .filter(|r| r.path.starts_with("/api/v1/e2e."))
        .map(|r| r.path)
        .collect()
}

fn refused(r: Result<impl std::fmt::Debug, FfiError>) -> Refusal {
    match r {
        Err(FfiError::Refused { refusal }) => refusal,
        other => panic!("not a refusal: {other:?}"),
    }
}

/// A server without encryption (or that does not say): no `e2e.*`
/// request, the state `Off` (`Loading` while the settings are unknown,
/// `Off` once the server answered their fetch without them), and the calls
/// refuse. Seen red (the unknown case): without the fetch's answer counted
/// the state stays `Loading`.
#[test]
fn encryption_off_sends_nothing() {
    if proxied() {
        return;
    }
    for setting in [Some(false), None] {
        let mock = MockRc::start();
        RoomsMock::install(&mock);
        if let Some(on) = setting {
            mock.set_setting("E2E_Enable", json!(on));
        }
        let store = Arc::new(HostStore::default());
        let s = signed_in(&mock, "e2e-off", &store);
        let want = if setting.is_some() {
            Encryption::Off
        } else {
            Encryption::Loading
        };
        wait_encryption(&s.rec, "the state", want);
        assert!(!s.account.state().insecure, "a loopback server");
        assert_eq!(
            refused(unlock(&s.account, "x")),
            Refusal::EncryptionNotWaiting
        );
        assert_eq!(
            refused(generated(&s.account)),
            Refusal::EncryptionNotWaiting
        );
        assert_eq!(pending(&s.account), Ok(false));
        // A fixed wait only bounds the window in which nothing may be asked.
        std::thread::sleep(Duration::from_millis(300));
        assert!(e2e_requests(&mock).is_empty(), "{:?}", e2e_requests(&mock));
        if setting.is_none() {
            // The fetch of the settings (after its 5 s backoff) brings no
            // `E2E_Enable`: the server does not publish it.
            wait_encryption(&s.rec, "off after the fetch", Encryption::Off);
            assert!(!s.account.state().insecure);
            assert_eq!(
                refused(unlock(&s.account, "x")),
                Refusal::EncryptionNotWaiting
            );
            assert!(e2e_requests(&mock).is_empty(), "{:?}", e2e_requests(&mock));
        }
        drop(s);
    }
}

/// A wrong passphrase, then the right one: each answer comes after the
/// state that shows it; the key is cached in the store.
#[test]
fn wrong_then_right_passphrase() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(true);
    let store = Arc::new(HostStore::default());
    let s = signed_in(&mock, "e2e-unlock", &store);
    wait_encryption(
        &s.rec,
        "the passphrase prompt",
        Encryption::PassphraseNeeded { last_wrong: false },
    );
    assert_eq!(
        generated(&s.account).err(),
        Some(FfiError::Refused {
            refusal: Refusal::EncryptionNotWaiting
        })
    );
    assert_eq!(
        refused(unlock(&s.account, "not the passphrase")),
        Refusal::EncryptionPassphraseWrong
    );
    assert_eq!(
        s.account.state().encryption,
        Encryption::PassphraseNeeded { last_wrong: true }
    );
    assert_eq!(stored(&store, &private_entry(&s.sid)), None);
    assert_eq!(unlock(&s.account, &passphrase()), Ok(()));
    assert_eq!(s.account.state().encryption, Encryption::Ready);
    assert_eq!(
        stored(&store, &private_entry(&s.sid)).as_deref(),
        Some(field("private_key").as_str())
    );
    assert_eq!(
        refused(unlock(&s.account, &passphrase())),
        Refusal::EncryptionNotWaiting
    );
    assert_eq!(pending(&s.account), Ok(false));
    // No passphrase in memory and the entry cannot be read: it counts as
    // waiting (seen red with an unreadable entry answering `false`).
    store.fail_e2e_get.store(true, Ordering::SeqCst);
    assert_eq!(pending(&s.account), Ok(true));
    store.fail_e2e_get.store(false, Ordering::SeqCst);
    assert_eq!(pending(&s.account), Ok(false));
}

/// A user without keys: one key upload, the generated passphrase shown
/// through its call, `saved` leads to `Ready` and no pending entry is left.
#[test]
fn a_fresh_user_saves_the_generated_passphrase() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(false);
    let store = Arc::new(HostStore::default());
    let s = signed_in(&mock, "e2e-fresh", &store);
    wait_encryption(&s.rec, "the new keys", Encryption::PassphraseToSave);
    let uploads = mock.requests_to("POST", "/api/v1/e2e.setUserPublicAndPrivateKeys");
    assert_eq!(uploads.len(), 1);
    assert!(
        uploads[0].json()["force"].is_null(),
        "{:?}",
        uploads[0].json()
    );
    let words = generated(&s.account).unwrap();
    assert!(words.split(' ').count() >= 5, "a generated passphrase");
    assert_eq!(
        stored(&store, &pending_entry(&s.sid)).as_deref(),
        Some(words.as_str())
    );
    assert!(stored(&store, &private_entry(&s.sid)).is_some());
    assert_eq!(pending(&s.account), Ok(true));
    assert_eq!(saved(&s.account), Ok(()));
    assert_eq!(s.account.state().encryption, Encryption::Ready);
    assert_eq!(stored(&store, &pending_entry(&s.sid)), None);
    assert_eq!(pending(&s.account), Ok(false));
    assert_eq!(
        refused(generated(&s.account)),
        Refusal::EncryptionNotWaiting
    );
    assert_eq!(refused(saved(&s.account)), Refusal::EncryptionNotWaiting);
    assert_eq!(
        mock.requests_to("POST", "/api/v1/e2e.setUserPublicAndPrivateKeys")
            .len(),
        1
    );
}

/// The caller of `encryption_unlock` leaves at once: the unlock goes on
/// and reaches `Ready`.
#[test]
fn a_cancelled_unlock_still_unlocks() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(true);
    let store = Arc::new(HostStore::default());
    let s = signed_in(&mock, "e2e-cancel", &store);
    wait_encryption(
        &s.rec,
        "the passphrase prompt",
        Encryption::PassphraseNeeded { last_wrong: false },
    );
    let a = s.account.clone();
    let p = passphrase();
    poll_once_and_drop(async move { a.encryption_unlock(p).await });
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    assert!(stored(&store, &private_entry(&s.sid)).is_some());
}

/// A room key request for a room whose key this device holds hands the key
/// to the members waiting for it.
#[test]
fn a_key_request_provides_the_room_key() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(true);
    let kid = field("room_kid");
    let mut sub = support::rooms::subscription(ENC);
    sub["E2EKey"] = json!(field("node_wrapped"));
    let mut room = support::rooms::rooms()
        .into_iter()
        .find(|r| r["_id"] == ENC)
        .unwrap();
    room["e2eKeyId"] = json!(kid);
    let subs: Vec<Value> = support::rooms::subscriptions_with(sub);
    let rooms: Vec<Value> = support::rooms::rooms()
        .into_iter()
        .map(|r| if r["_id"] == ENC { room.clone() } else { r })
        .collect();
    mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(200, json!({"update": subs, "remove": [], "success": true})),
    );
    mock.route(
        "GET",
        "/api/v1/rooms.get",
        Reply::json(200, json!({"update": rooms, "remove": [], "success": true})),
    );
    mock.route(
        "GET",
        "/api/v1/e2e.fetchUsersWaitingForGroupKey",
        Reply::json(
            200,
            json!({
                "usersWaitingForE2EKeys": {
                    ENC: [{"_id": "u-bob", "e2e": {"public_key": field("public_key")}}],
                },
                "success": true,
            }),
        ),
    );
    mock.route("POST", "/api/v1/e2e.provideUsersSuggestedGroupKeys", ok());
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-key-request", &store, |sid| {
        cache_key(&store, sid)
    });
    // The cached key matches the server's: no passphrase.
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    // The room's key is unwrapped in the handshake; the request is
    // answered only for a room whose key is loaded.
    let ask = || {
        mock.stream(
            "stream-notify-room",
            &format!("{ENC}/e2e.keyRequest"),
            json!([kid]),
        );
    };
    let deadline = std::time::Instant::now() + support::mock_rc::WAIT;
    loop {
        ask();
        if !mock
            .requests_to("POST", "/api/v1/e2e.provideUsersSuggestedGroupKeys")
            .is_empty()
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no key provided; {:?}",
            e2e_requests(&mock)
        );
        // The manager answers a room's requests at most once in 3 s.
        std::thread::sleep(Duration::from_millis(200));
    }
    let provided = mock.requests_to("POST", "/api/v1/e2e.provideUsersSuggestedGroupKeys");
    let body = provided[0].json();
    let keys = &body["usersSuggestedGroupKeys"][ENC];
    assert_eq!(keys[0]["_id"], "u-bob", "{body}");
    assert!(keys[0]["key"].as_str().unwrap().starts_with(&kid), "{body}");
    drop(s);
}

/// While suspended nothing of the manager runs: a start held at the
/// server and released after the suspension uploads nothing, and no `e2e.*`
/// request nor any method frame follows; the resume makes a new manager
/// that loads the cached key without a passphrase.
#[test]
fn suspension_stops_the_keys_and_resume_loads_them() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(false);
    let gate = Gate::new();
    mock.route("GET", "/api/v1/e2e.fetchMyKeys", my_keys(false).held(&gate));
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-suspend", &store, |sid| cache_key(&store, sid));
    mock.wait_request(|r| r.is("GET", "/api/v1/e2e.fetchMyKeys"));
    let rk = s.rk.clone();
    block_on_foreign(async move { rk.suspend().await }).unwrap();
    assert_eq!(s.account.state().encryption, Encryption::Loading);
    let (requests, frames) = (e2e_requests(&mock).len(), mock.ddp_frames().len());
    gate.open();
    // A fixed wait only bounds the window in which nothing may be sent
    // (the stopped manager would upload the cached key's backup).
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(
        e2e_requests(&mock).len(),
        requests,
        "{:?}",
        e2e_requests(&mock)
    );
    let methods: Vec<Value> = mock.ddp_frames()[frames..]
        .iter()
        .map(|(_, f)| f.clone())
        .filter(|f| f["msg"] == "method")
        .collect();
    assert!(methods.is_empty(), "{methods:?}");
    assert!(
        mock.requests_to("POST", "/api/v1/e2e.setUserPublicAndPrivateKeys")
            .is_empty()
    );
    assert_eq!(stored(&store, &pending_entry(&s.sid)), None);

    // Back: the server holds the key pair now; the cached key matches it.
    mock.route("GET", "/api/v1/e2e.fetchMyKeys", my_keys(true));
    s.rk.resume();
    wait_encryption(&s.rec, "the keys after the resume", Encryption::Ready);
    assert_eq!(
        mock.requests_to("GET", "/api/v1/e2e.fetchMyKeys").len(),
        2,
        "one fetch per manager"
    );
}

/// An explicit sign-out deletes the cached key and the generated
/// passphrase; the sign-out the server ended keeps the passphrase, the only
/// copy of it.
#[test]
fn sign_outs_delete_the_secrets_they_should() {
    if proxied() {
        return;
    }
    for explicit in [true, false] {
        let (mock, _rooms) = mock(false);
        let store = Arc::new(HostStore::default());
        let s = signed_in_with(&mock, "e2e-signout", &store, |sid| cache_key(&store, sid));
        wait_encryption(&s.rec, "the new backup", Encryption::PassphraseToSave);
        let words = stored(&store, &pending_entry(&s.sid)).unwrap();
        if explicit {
            assert_eq!(logout(&s.account), Ok(()));
            wait_until("both secrets deleted", || {
                stored(&store, &private_entry(&s.sid)).is_none()
                    && stored(&store, &pending_entry(&s.sid)).is_none()
            });
        } else {
            mock.accept_token(false);
            mock.kill();
            s.rec
                .wait_state("signed out", signed_out(SignedOutReason::SessionExpired));
            wait_until("the key deleted", || {
                stored(&store, &private_entry(&s.sid)).is_none()
                    && !store.entries().contains_key(&token_entry(&s.sid))
            });
            assert_eq!(
                stored(&store, &pending_entry(&s.sid)).as_deref(),
                Some(words.as_str())
            );
        }
        assert_eq!(s.account.state().encryption, Encryption::Off);
        drop(s);
    }
}

/// A start that holds the key fetch while the account signs out, released
/// afterwards, leaves no key and no passphrase in the store.
#[test]
fn a_key_fetch_released_after_a_sign_out_stores_nothing() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(false);
    let gate = Gate::new();
    mock.route("GET", "/api/v1/e2e.fetchMyKeys", my_keys(false).held(&gate));
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-held", &store, |sid| cache_key(&store, sid));
    mock.wait_request(|r| r.is("GET", "/api/v1/e2e.fetchMyKeys"));
    assert_eq!(logout(&s.account), Ok(()));
    wait_until("the key deleted", || {
        stored(&store, &private_entry(&s.sid)).is_none()
    });
    gate.open();
    // A fixed wait only bounds the window in which nothing may be stored
    // (the start would write the key and a passphrase, then upload).
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(stored(&store, &private_entry(&s.sid)), None);
    assert_eq!(stored(&store, &pending_entry(&s.sid)), None);
    assert!(
        mock.requests_to("POST", "/api/v1/e2e.setUserPublicAndPrivateKeys")
            .is_empty()
    );
}

/// No passphrase (typed, wrong or generated) and no key material in any
/// snapshot's `Debug`, any error's text or the log.
#[test]
fn no_passphrase_or_key_in_snapshots_errors_or_logs() {
    if proxied() {
        return;
    }
    let logs = logs();
    let wrong = "wrong-passphrase-7731";
    let mut outputs = Vec::new();
    let mut secrets = vec![
        passphrase(),
        wrong.to_owned(),
        field("node_backup"),
        field("private_key"),
    ];
    // The private exponent alone, too.
    let jwk: Value = serde_json::from_str(&field("private_key")).unwrap();
    secrets.push(jwk["d"].as_str().unwrap().to_owned());
    {
        let (mock, _rooms) = mock(true);
        let store = Arc::new(HostStore::default());
        let s = signed_in(&mock, "e2e-secrets-unlock", &store);
        wait_encryption(
            &s.rec,
            "the passphrase prompt",
            Encryption::PassphraseNeeded { last_wrong: false },
        );
        let e = unlock(&s.account, wrong).unwrap_err();
        outputs.extend([format!("{e:?}"), e.to_string()]);
        assert_eq!(unlock(&s.account, &passphrase()), Ok(()));
        let e = unlock(&s.account, &passphrase()).unwrap_err();
        outputs.extend([format!("{e:?}"), e.to_string()]);
        let seen = s.rec.seen.lock().unwrap();
        outputs.extend(seen.states.iter().map(|x| format!("{x:?}")));
        outputs.extend(seen.notices.iter().map(|x| format!("{x:?}")));
    }
    {
        let (mock, _rooms) = mock(false);
        let store = Arc::new(HostStore::default());
        let s = signed_in(&mock, "e2e-secrets-fresh", &store);
        wait_encryption(&s.rec, "the new keys", Encryption::PassphraseToSave);
        let words = generated(&s.account).unwrap();
        let key = stored(&store, &private_entry(&s.sid)).unwrap();
        let jwk: Value = serde_json::from_str(&key).unwrap();
        secrets.extend([words, jwk["d"].as_str().unwrap().to_owned()]);
        assert_eq!(logout(&s.account), Ok(()));
        let e = generated(&s.account).unwrap_err();
        outputs.extend([format!("{e:?}"), e.to_string()]);
        let seen = s.rec.seen.lock().unwrap();
        outputs.extend(seen.states.iter().map(|x| format!("{x:?}")));
        outputs.extend(seen.notices.iter().map(|x| format!("{x:?}")));
    }
    let logged = logs.flushed_since_start();
    assert!(
        logged
            .iter()
            .any(|l| l.contains("end-to-end encryption started")),
        "the manager's start was not logged"
    );
    outputs.extend(logged);
    for out in &outputs {
        for secret in &secrets {
            assert!(!out.contains(secret.as_str()), "a secret in {out}");
        }
    }
}

fn retry(account: &Arc<Account>) -> Result<(), FfiError> {
    let a = account.clone();
    block_on_foreign(async move { a.encryption_retry().await })
}

fn failed(s: &AccountSnapshot) -> Option<(EncryptionFailure, bool)> {
    match s.encryption {
        Encryption::Failed { failure, retrying } => Some((failure, retrying)),
        _ => None,
    }
}

/// A server error is retried by itself (`retrying`); a store that cannot
/// be read is not. `encryption_retry` answers once its attempt ended, with
/// the state it reached published.
#[test]
fn failures_and_retry() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(false);
    mock.route(
        "GET",
        "/api/v1/e2e.fetchMyKeys",
        Reply::json(500, json!({"success": false, "error": "broken"})),
    );
    let store = Arc::new(HostStore::default());
    let s = signed_in(&mock, "e2e-retry", &store);
    let st = s.rec.wait_state("a failure", |x| failed(x).is_some());
    assert_eq!(failed(&st), Some((EncryptionFailure::Server, true)));
    assert_eq!(
        refused(unlock(&s.account, "x")),
        Refusal::EncryptionNotWaiting
    );

    // The store cannot be read: no automatic retry.
    store.unavailable.store(true, Ordering::SeqCst);
    mock.route("GET", "/api/v1/e2e.fetchMyKeys", my_keys(false));
    assert_eq!(retry(&s.account), Ok(()));
    assert_eq!(
        failed(&s.account.state()),
        Some((EncryptionFailure::Storage, false))
    );
    assert!(
        mock.requests_to("POST", "/api/v1/e2e.setUserPublicAndPrivateKeys")
            .is_empty()
    );

    store.unavailable.store(false, Ordering::SeqCst);
    assert_eq!(retry(&s.account), Ok(()));
    assert_eq!(s.account.state().encryption, Encryption::PassphraseToSave);
    assert_eq!(refused(retry(&s.account)), Refusal::EncryptionNotWaiting);
}

/// While the account waits for the device's secure storage, whether a
/// passphrase waits cannot be read: it counts as waiting. Signed out by
/// hand, nothing is kept: `false`.
#[test]
fn pending_passphrase_while_the_store_is_locked() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(false);
    let store = Arc::new(HostStore::default());
    let dirs = {
        let s = signed_in(&mock, "e2e-pending-locked", &store);
        wait_encryption(&s.rec, "the new keys", Encryption::PassphraseToSave);
        let sid = s.sid.clone();
        wait_until("the stored token", || {
            store.entries().contains_key(&token_entry(&sid))
        });
        let dirs = s.dirs.clone();
        drop(s);
        dirs
    };
    store.unavailable.store(true, Ordering::SeqCst);
    let rk = start_with_store(&dirs, &store);
    let sid = rk.accounts()[0].server_id.clone();
    let account = rk.account(sid).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    rec.wait_state("waiting", |x| x.phase == AccountPhase::WaitingForSecrets);
    assert_eq!(account.state().encryption, Encryption::Off);
    assert_eq!(pending(&account), Ok(true));
    store.unavailable.store(false, Ordering::SeqCst);
    // Readable again (the account still waits until it looks again): the
    // stored passphrase is found.
    let r = rk.clone();
    block_on_foreign(async move { r.secrets_status().await }).unwrap();
    assert_eq!(pending(&account), Ok(true));
    wait_encryption(&rec, "the keys again", Encryption::PassphraseToSave);
    assert_eq!(logout(&account), Ok(()));
    assert_eq!(pending(&account), Ok(false));
}

// Reading: encrypted messages decrypted on this device (`docs/mobile.md`,
// "Reading encrypted rooms").

/// The interop room key (`room_kid`), which `node_wrapped` wraps for the
/// interop public key.
fn room_key() -> rocketchat::e2e::RoomKey {
    rocketchat::e2e::RoomKey::from_jwk_str(field("room_kid"), &field("room_key")).unwrap()
}

/// The envelope of `text` under `key`.
fn envelope(key: &rocketchat::e2e::RoomKey, text: &str) -> Value {
    key.encrypt_json(&json!({ "msg": text })).unwrap().to_json()
}

/// Bob's encrypted message `id` of `ENC` with `text` under the room key.
fn encrypted(id: &str, ts: i64, text: &str) -> Value {
    encrypted_with(&room_key(), id, ts, text)
}

fn encrypted_with(key: &rocketchat::e2e::RoomKey, id: &str, ts: i64, text: &str) -> Value {
    let mut m = support::rooms::message(ENC, id, ts, (support::rooms::BOB, "bob"), "");
    m["t"] = json!("e2e");
    m["e2e"] = json!("pending");
    m["content"] = envelope(key, text);
    m
}

/// `ENC` keyed: the room names the interop key's id, the subscription holds
/// the key wrapped for the interop public key when `wrapped`; `room_extra`
/// merged into the room (its `lastMessage`).
fn keyed(mock: &MockRc, wrapped: bool, room_extra: Value) {
    let mut sub = support::rooms::subscription(ENC);
    if wrapped {
        sub["E2EKey"] = json!(field("node_wrapped"));
    }
    let subs = support::rooms::subscriptions_with(sub);
    let rooms: Vec<Value> = support::rooms::rooms()
        .into_iter()
        .map(|mut r| {
            if r["_id"] == ENC {
                r["e2eKeyId"] = json!(field("room_kid"));
                for (k, v) in room_extra.as_object().unwrap() {
                    r[k] = v.clone();
                }
            }
            r
        })
        .collect();
    mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(200, json!({"update": subs, "remove": [], "success": true})),
    );
    mock.route(
        "GET",
        "/api/v1/rooms.get",
        Reply::json(200, json!({"update": rooms, "remove": [], "success": true})),
    );
}

/// `ENC`'s history in the store: `messages` with their `ts`.
fn history(rooms: &RoomsMock, messages: Vec<Value>) {
    let h = messages
        .into_iter()
        .map(|m| {
            let ts = rocketchat::RcDate::parse_iso(m["ts"].as_str().unwrap())
                .unwrap()
                .timestamp_millis();
            (ts, m)
        })
        .collect();
    rooms.history.lock().unwrap().insert(ENC.to_owned(), h);
}

fn enc_row<'a>(t: &'a TimelineSnapshot, id: &str) -> Option<&'a MessageRow> {
    support::rooms::row(t, id)
}

/// Row `id` shows `text` as a decrypted message.
fn shows_decrypted(t: &TimelineSnapshot, id: &str, text: &str) -> bool {
    enc_row(t, id).is_some_and(|r| {
        r.encrypted == Some(EncryptedMark::Decrypted)
            && matches!(r.body, MessageBody::Rich { .. })
            && format!("{:?}", r.body).contains(text)
    })
}

fn encrypted_reason(t: &TimelineSnapshot, id: &str) -> Option<EncryptedReason> {
    match enc_row(t, id)?.body {
        MessageBody::Encrypted { reason } => Some(reason),
        _ => None,
    }
}

/// The texts of `t` (a snapshot's `Debug` shows only their lengths).
fn texts(t: &rustket_ffi::LocalizedText) -> String {
    let mut out = t.key.clone();
    for a in &t.args {
        match &a.value {
            rustket_ffi::TextValue::Text { value } => out.push_str(value),
            rustket_ffi::TextValue::Localized { value } => out.push_str(&texts(value)),
            rustket_ffi::TextValue::Count { .. } => {}
        }
        out.push(' ');
    }
    out
}

/// The preview of `rid` in `list` as text (its key and texts).
fn room_preview(list: &rustket_ffi::RoomListSnapshot, rid: &str) -> Option<String> {
    list.sections
        .iter()
        .flat_map(|s| &s.rooms)
        .find(|r| r.rid == rid)
        .map(|r| r.preview.as_ref().map_or(String::new(), |p| texts(&p.text)))
}

/// Every preview text of every list in `lists`.
fn all_previews(lists: &[rustket_ffi::RoomListSnapshot]) -> String {
    lists
        .iter()
        .flat_map(|l| &l.sections)
        .flat_map(|s| &s.rooms)
        .filter_map(|r| r.preview.as_ref())
        .map(|p| texts(&p.text))
        .collect()
}

/// Every row preview text of every thread list in `lists`.
fn all_thread_previews(lists: &[rustket_ffi::ThreadListSnapshot]) -> String {
    lists
        .iter()
        .flat_map(|l| &l.rows)
        .map(|r| texts(&r.preview.text))
        .collect()
}

/// Locked before the passphrase: the rows say so, the header shows the
/// prompt and the composer why it cannot send. A wrong passphrase changes
/// nothing; the right one turns the rows and the room list's preview into
/// text marked decrypted (the call answered after the state that shows the
/// keys). The plaintext never reaches the log. Seen red: with the batch's
/// decryption step removed the rows stay `Locked` (the wait times out).
#[test]
fn encrypted_rows_turn_into_text_after_the_passphrase() {
    use rustket_ffi::{
        EncryptedBody, EncryptionBlock, RoomEncryption, RoomKeyState, SendAvailability,
    };
    use support::rooms::{RoomRec, T0, open};

    if proxied() {
        return;
    }
    let logs = logs();
    let (mock, rooms) = mock(true);
    let last = encrypted("e-2", T0 + 2_000, "the second secret");
    keyed(&mock, true, json!({ "lastMessage": last.clone() }));
    history(
        &rooms,
        vec![encrypted("e-1", T0 + 1_000, "the first secret"), last],
    );
    let store = Arc::new(HostStore::default());
    let s = signed_in(&mock, "e2e-read-unlock", &store);
    wait_encryption(
        &s.rec,
        "the passphrase prompt",
        Encryption::PassphraseNeeded { last_wrong: false },
    );
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    let locked = obs.wait_timeline("locked rows", |t| {
        encrypted_reason(t, "e-1") == Some(EncryptedReason::Locked)
            && encrypted_reason(t, "e-2") == Some(EncryptedReason::Locked)
    });
    assert_eq!(
        locked.header.encryption,
        RoomEncryption {
            encrypted: true,
            key: RoomKeyState::Locked,
            body: Some(EncryptedBody::EnterPassphrase),
        }
    );
    assert_eq!(
        locked.header.send,
        SendAvailability::EncryptionRequired {
            block: EncryptionBlock::Locked
        }
    );
    assert!(enc_row(&locked, "e-1").unwrap().encrypted.is_none());
    let list = s.account.room_list();
    assert!(
        !room_preview(&list, ENC).unwrap().contains("secret"),
        "{list:?}"
    );

    assert_eq!(
        refused(unlock(&s.account, "not the passphrase")),
        Refusal::EncryptionPassphraseWrong
    );
    let t = room.snapshot();
    assert_eq!(encrypted_reason(&t, "e-1"), Some(EncryptedReason::Locked));

    assert_eq!(unlock(&s.account, &passphrase()), Ok(()));
    assert_eq!(s.account.state().encryption, Encryption::Ready);
    let open_rows = obs.wait_timeline("decrypted rows", |t| {
        shows_decrypted(t, "e-1", "the first secret")
            && shows_decrypted(t, "e-2", "the second secret")
    });
    assert_eq!(
        open_rows.header.encryption,
        RoomEncryption {
            encrypted: true,
            key: RoomKeyState::Ready,
            body: None,
        }
    );
    assert_eq!(
        open_rows.header.send,
        SendAvailability::EncryptionRequired {
            block: EncryptionBlock::NotBuilt
        }
    );
    s.rec.wait_list("the decrypted preview", |l| {
        room_preview(l, ENC).is_some_and(|p| p.contains("the second secret"))
    });

    // The log, flushed up to a marker line.
    tracing::info!("encryption-read-marker");
    let deadline = std::time::Instant::now() + support::mock_rc::WAIT;
    let logged = loop {
        let lines = logs.flushed_since_start();
        if lines.iter().any(|l| l.contains("encryption-read-marker")) {
            break lines;
        }
        assert!(std::time::Instant::now() < deadline, "the marker line");
        std::thread::sleep(Duration::from_millis(10));
    };
    // The two texts, not the bare word: on Windows the keyring's own debug line of a store
    // write says "set secret for entry".
    for l in &logged {
        assert!(
            !l.contains("first secret") && !l.contains("second secret"),
            "plaintext in the log: {l}"
        );
    }
    room.detach();
}

/// A room whose key arrives after the rows: `Waiting` (the account holds
/// its keys), then text once the subscription brings the key. Seen red:
/// with the room's key event not queueing the room again the rows stay
/// `Waiting`.
#[test]
fn a_room_key_arriving_later_turns_waiting_rows_into_text() {
    use rustket_ffi::RoomKeyState;
    use support::rooms::{RoomRec, T0, open};

    if proxied() {
        return;
    }
    let (mock, rooms) = mock(true);
    keyed(&mock, false, json!({}));
    history(&rooms, vec![encrypted("w-1", T0 + 1_000, "late secret")]);
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-read-late", &store, |sid| cache_key(&store, sid));
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    let waiting = obs.wait_timeline("a waiting row", |t| {
        encrypted_reason(t, "w-1") == Some(EncryptedReason::Waiting)
    });
    assert_ne!(waiting.header.encryption.key, RoomKeyState::Ready);

    let mut sub = support::rooms::sub_event(ENC);
    sub["E2EKey"] = json!(field("node_wrapped"));
    mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", sub]),
    );
    let t = obs.wait_timeline("the row decrypted", |t| {
        shows_decrypted(t, "w-1", "late secret")
    });
    assert_eq!(t.header.encryption.key, RoomKeyState::Ready);
    room.detach();
}

/// Messages outside the room's timeline are decrypted before their rows:
/// a thread list's parent, the thread's replies, the pinned and starred
/// pages, and a quote of a message found nowhere (fetched once). Seen red:
/// with the list page not processed the pinned hit has no text; with the
/// quote fetch removed the quote keeps no text.
#[test]
fn thread_lists_pages_and_quotes_decrypt() {
    use rustket_ffi::{MessageListKind, ThreadFilter};
    use support::details::{DetailsRoutes, message_list, page};
    use support::rooms::{ListRec, RoomRec, T0, ThreadRoutes, open, open_thread, thread_list};

    if proxied() {
        return;
    }
    let (mock, rooms) = mock(true);
    keyed(&mock, true, json!({}));
    let threads = ThreadRoutes::install(&mock, &rooms);
    let details = DetailsRoutes::install(&mock);
    let mut parent = encrypted("p-1", T0 + 1_000, "parent secret");
    parent["tcount"] = json!(1);
    parent["tlm"] = json!(support::rooms::iso(T0 + 2_000));
    parent["replies"] = json!([UID]);
    let mut reply = encrypted("p-2", T0 + 2_000, "reply secret");
    reply["tmid"] = json!("p-1");
    let quoting = encrypted(
        "q-1",
        T0 + 3_000,
        &format!("[ ]({}/group/enc?msg=hidden-1) about that", mock.url()),
    );
    history(&rooms, vec![parent, reply, quoting]);
    // The quoted message is in no page of the room.
    rooms.history.lock().unwrap().insert(
        "r-elsewhere".to_owned(),
        vec![(T0, encrypted("hidden-1", T0, "hidden secret"))],
    );
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-read-lists", &store, |sid| {
        cache_key(&store, sid)
    });
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    obs.wait_timeline("the quote decrypted", |t| {
        shows_decrypted(t, "q-1", "about that")
            && enc_row(t, "q-1")
                .is_some_and(|r| format!("{:?}", r.attachments).contains("hidden secret"))
    });
    assert_eq!(
        mock.requests_to("GET", "/api/v1/chat.getMessage")
            .iter()
            .filter(|r| r.query_param("msgId").as_deref() == Some("hidden-1"))
            .count(),
        1
    );
    drop(threads);

    let lobs = ListRec::new();
    let list = thread_list(&room, ThreadFilter::All, "", &lobs).unwrap();
    lobs.wait_list("the parent decrypted", |l| {
        l.rows
            .iter()
            .any(|r| r.id == "p-1" && texts(&r.preview.text).contains("parent secret"))
    });
    drop(list);

    let tobs = RoomRec::new();
    let thread = open_thread(&s.account, ENC, "p-1", &tobs).unwrap();
    tobs.wait_timeline("the reply decrypted", |t| {
        shows_decrypted(t, "p-2", "reply secret")
    });
    thread.detach();

    let mut pinned = encrypted("pin-1", T0 + 4_000, "pinned secret");
    pinned["pinned"] = json!(true);
    details.pinned.push(page("messages", vec![pinned.clone()]));
    let hits = message_list(&room, MessageListKind::Pinned, 0)
        .unwrap()
        .hits;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].text, "pinned secret");
    details.starred.push(page("messages", vec![pinned]));
    let hits = message_list(&room, MessageListKind::Starred, 0)
        .unwrap()
        .hits;
    assert_eq!(hits[0].text, "pinned secret");
    room.detach();
}

/// A decrypted text is bounded as a plain one (cut, flagged); an envelope
/// the gate refused is `TooLarge`, never text. Seen red: with `reason`
/// not consulting the gate's flag the second row says `Unsupported`.
#[test]
fn oversized_encrypted_messages_are_bounded() {
    use support::rooms::{RoomRec, T0, open};

    if proxied() {
        return;
    }
    let (mock, rooms) = mock(true);
    keyed(&mock, true, json!({}));
    let long = "y".repeat(400_000);
    let mut huge =
        support::rooms::message(ENC, "big-2", T0 + 2_000, (support::rooms::BOB, "bob"), "");
    huge["t"] = json!("e2e");
    huge["content"] = json!({
        "algorithm": "rc.v2.aes-sha2", "kid": field("room_kid"), "iv": "aXY=",
        "ciphertext": "x".repeat((1 << 20) + 8192),
    });
    history(&rooms, vec![encrypted("big-1", T0 + 1_000, &long), huge]);
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-read-big", &store, |sid| cache_key(&store, sid));
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    let t = obs.wait_timeline("the long row decrypted", |t| {
        enc_row(t, "big-1").is_some_and(|r| r.encrypted == Some(EncryptedMark::Decrypted))
    });
    match &enc_row(&t, "big-1").unwrap().body {
        MessageBody::Rich { text_cut, .. } => assert!(*text_cut),
        other => panic!("not text: {:?}", std::mem::discriminant(other)),
    }
    assert!(format!("{:?}", enc_row(&t, "big-1").unwrap().body).len() < long.len());
    assert_eq!(
        encrypted_reason(&t, "big-2"),
        Some(EncryptedReason::TooLarge)
    );
    room.detach();
}

/// Every file of the account's offline cache directory, read whole.
fn saved_bytes(dirs: &HostDirs, sid: &str) -> Vec<u8> {
    let dir = rustket_core::cache::server_dir(
        &std::path::Path::new(&dirs.data_dir).join("offline"),
        &ServerId(sid.to_owned()),
    );
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if let Ok(b) = std::fs::read(e.path()) {
            out.extend(b);
        }
    }
    out
}

fn contains(hay: &[u8], needle: &str) -> bool {
    hay.windows(needle.len()).any(|w| w == needle.as_bytes())
}

/// A saved room opens with its rows `Locked` (no keys before the server
/// answers) and they turn into text once the keys load; the saved file
/// holds the envelope, never the plaintext. Seen red: with the decryption
/// step removed the rows stay `Locked`.
#[test]
fn a_saved_room_shows_locked_rows_until_the_keys_load() {
    use support::rooms::{RoomRec, T0, open};

    if proxied() {
        return;
    }
    let (mock, rooms) = mock(true);
    keyed(&mock, true, json!({}));
    history(&rooms, vec![encrypted("s-1", T0 + 1_000, "saved secret")]);
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-read-saved", &store, |sid| {
        cache_key(&store, sid)
    });
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    obs.wait_timeline("decrypted", |t| shows_decrypted(t, "s-1", "saved secret"));
    let (dirs, sid) = (s.dirs.clone(), s.sid.clone());
    wait_until("the row saved", || {
        contains(&saved_bytes(&dirs, &sid), "s-1")
    });
    drop((room, obs, s));
    let bytes = saved_bytes(&dirs, &sid);
    assert!(contains(&bytes, "s-1"));
    assert!(
        !contains(&bytes, "saved secret"),
        "plaintext in the saved data"
    );

    mock.refuse(true);
    let rk = start_with_store(&dirs, &store);
    let account = rk.account(sid.clone()).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    rec.wait_state("saved data", |x| {
        x.phase == AccountPhase::SignedIn && x.saved_data.is_some()
    });
    let obs = RoomRec::new();
    let room = open(&account, ENC, &obs).unwrap();
    let saved = obs.wait_timeline("the saved row", |t| {
        t.saved_rows && enc_row(t, "s-1").is_some()
    });
    assert_eq!(
        encrypted_reason(&saved, "s-1"),
        Some(EncryptedReason::Locked)
    );
    mock.refuse(false);
    account.reconnect();
    obs.wait_timeline("decrypted again", |t| {
        shows_decrypted(t, "s-1", "saved secret")
    });
    room.detach();
    drop(rk);
}

/// Marker fields a server message carries (any member can send them) are
/// never the decrypted mark: not in the timeline, a thread, the room list,
/// a list page or a quote. Seen red at the list page, with the page not
/// processed and `encryption::readable` trusting a marker by its suffix;
/// elsewhere the account's pass marks every server copy again before its
/// row, and no facade change alone made those parts red.
#[test]
fn server_markers_never_show_as_decrypted() {
    use rustket_ffi::{MessageListKind, ThreadFilter};
    use support::details::{DetailsRoutes, message_list, page};
    use support::rooms::{ListRec, RoomRec, T0, ThreadRoutes, open, open_thread, thread_list};

    if proxied() {
        return;
    }
    const FORGED: &str = "FORGED-TEXT";
    let stranger = rocketchat::e2e::RoomKey::generate().with_kid(field("room_kid"));
    let markers = [
        "rustket:ok".to_owned(),
        "rustket:ok+plain".to_owned(),
        "rustket:0123456789abcdef:ok".to_owned(),
        "rustket:0123456789abcdef.1:ok".to_owned(),
    ];
    let forge = |id: &str, ts: i64, marker: &str, stub: bool| {
        let mut m = encrypted_with(&stranger, id, ts, "x");
        m["e2e"] = json!(marker);
        m["msg"] = json!(format!("{FORGED} {id}"));
        if stub {
            m.as_object_mut().unwrap().remove("content");
        }
        m
    };
    let (mock, rooms) = mock(true);
    let mut last = forge("f-last", T0 + 9_000, &markers[0], false);
    last["tmid"] = Value::Null;
    keyed(&mock, true, json!({ "lastMessage": last.clone() }));
    let threads = ThreadRoutes::install(&mock, &rooms);
    let details = DetailsRoutes::install(&mock);
    let mut msgs: Vec<Value> = Vec::new();
    for (i, marker) in markers.iter().enumerate() {
        msgs.push(forge(
            &format!("f-{i}"),
            T0 + 1_000 + i as i64,
            marker,
            false,
        ));
        msgs.push(forge(
            &format!("f-stub-{i}"),
            T0 + 2_000 + i as i64,
            marker,
            true,
        ));
    }
    let mut parent = forge("f-parent", T0 + 3_000, &markers[0], false);
    parent["tcount"] = json!(1);
    parent["tlm"] = json!(support::rooms::iso(T0 + 3_500));
    let mut reply = forge("f-reply", T0 + 3_500, &markers[1], false);
    reply["tmid"] = json!("f-parent");
    msgs.extend([
        parent,
        reply,
        encrypted(
            "f-quoting",
            T0 + 4_000,
            &format!("[ ]({}/group/enc?msg=f-hidden) real", mock.url()),
        ),
        last,
    ]);
    history(&rooms, msgs);
    rooms.history.lock().unwrap().insert(
        "r-elsewhere".to_owned(),
        vec![(T0, forge("f-hidden", T0, &markers[0], false))],
    );
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-read-forged", &store, |sid| {
        cache_key(&store, sid)
    });
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    // The real message beside them decrypts, and its quote is asked for.
    obs.wait_timeline("the real message", |t| {
        shows_decrypted(t, "f-quoting", "real")
    });
    mock.wait_request(|r| {
        r.is("GET", "/api/v1/chat.getMessage")
            && r.query_param("msgId").as_deref() == Some("f-hidden")
    });
    // A fixed wait only bounds the window in which the fetched quote is
    // processed and published: no snapshot may show the forged text.
    std::thread::sleep(Duration::from_millis(500));
    let t = room.snapshot();
    for r in &t.rows {
        if r.id.starts_with("f-") && r.id != "f-quoting" {
            assert!(
                matches!(r.body, MessageBody::Encrypted { .. }),
                "{} shown as text",
                r.id
            );
            assert_eq!(r.encrypted, None, "{}", r.id);
        }
    }
    let seen = format!("{:?}", obs.seen.lock().unwrap().timelines);
    assert!(!seen.contains(FORGED), "forged text in the timeline");
    s.rec
        .wait_list("the list", |l| room_preview(l, ENC).is_some());
    let seen = all_previews(&s.rec.seen.lock().unwrap().lists);
    assert!(seen.contains("preview.encrypted"), "{seen}");
    assert!(!seen.contains(FORGED), "forged text in the room list");

    let lobs = ListRec::new();
    let tl = thread_list(&room, ThreadFilter::All, "", &lobs).unwrap();
    lobs.wait_list("the parent listed", |l| {
        l.rows.iter().any(|r| r.id == "f-parent")
    });
    let seen = all_thread_previews(&lobs.seen.lock().unwrap().lists);
    assert!(seen.contains("preview.encrypted"), "{seen}");
    assert!(!seen.contains(FORGED), "forged text in the thread list");
    drop(tl);
    let tobs = RoomRec::new();
    let thread = open_thread(&s.account, ENC, "f-parent", &tobs).unwrap();
    tobs.wait_timeline("the reply", |t| enc_row(t, "f-reply").is_some());
    let seen = format!("{:?}", tobs.seen.lock().unwrap().timelines);
    assert!(!seen.contains(FORGED), "forged text in the thread");
    thread.detach();
    drop(threads);

    details.pinned.push(page(
        "messages",
        vec![forge("f-pin", T0 + 5_000, &markers[0], false)],
    ));
    let p = message_list(&room, MessageListKind::Pinned, 0).unwrap();
    assert_eq!(p.hits.len(), 1);
    assert!(p.hits[0].text.is_empty(), "{:?}", p.hits[0].text);
    assert!(!format!("{p:?}").contains(FORGED));
    room.detach();
}

/// The `Shown` tag of instances made before now (`stored_by` writes
/// `rustket:<nonce>.<tag>:<kind>`): read from a probe's marker.
fn probe_tag() -> (String, u64) {
    use rustket_core::e2e::shown::Shown;
    let ws = rustket_core::Workspace::new();
    let server = rocketchat::ServerUrl::parse("https://probe.example.com").unwrap();
    let mut m: rocketchat::models::Message = serde_json::from_value(json!({
        "_id": "probe", "rid": "r", "t": "e2e", "msg": "",
        "content": envelope(&room_key(), "probe"),
    }))
    .unwrap();
    Shown::new().process_list(
        &ws,
        &server,
        std::slice::from_mut(&mut m),
        Default::default(),
    );
    let marker = m.e2e.expect("a marker");
    let rest = marker.strip_prefix("rustket:").unwrap();
    let (nonce_tag, _) = rest.split_once(':').unwrap();
    let (nonce, tag) = nonce_tag.split_once('.').unwrap();
    (nonce.to_owned(), tag.parse().unwrap())
}

/// Two accounts in one process: a copy that carries the decrypted marker of
/// another account's instance is not decrypted for this one. Seen red with
/// one `Shown` shared by every account of the process (B's copy of A's
/// message is then shown with B's server text).
#[test]
fn two_accounts_never_verify_each_others_messages() {
    use support::rooms::{RoomRec, T0, open};

    if proxied() {
        return;
    }
    // Account A decrypts its room.
    let (mock_a, rooms_a) = mock(true);
    keyed(&mock_a, true, json!({}));
    let a_message = encrypted("x-1", T0 + 1_000, "secret of a");
    history(&rooms_a, vec![a_message.clone()]);
    let store_a = Arc::new(HostStore::default());
    let a = signed_in_with(&mock_a, "e2e-read-two-a", &store_a, |sid| {
        cache_key(&store_a, sid)
    });
    let (nonce, upto) = probe_tag();
    wait_encryption(&a.rec, "a's keys", Encryption::Ready);
    let obs_a = RoomRec::new();
    let room_a = open(&a.account, ENC, &obs_a).unwrap();
    obs_a.wait_timeline("a's row", |t| shows_decrypted(t, "x-1", "secret of a"));

    // Account B's server sends the same version of the same message with
    // the decrypted marker of every instance made before B's (A's among
    // them): in its timeline (distinct ids) and in pinned pages (copies of
    // A's message itself, newest instance first, a page per 25).
    let (mock_b, rooms_b) = mock(true);
    keyed(&mock_b, true, json!({}));
    let details_b = support::details::DetailsRoutes::install(&mock_b);
    let forged = |id: &str, tag: u64| {
        let mut m = a_message.clone();
        m["_id"] = json!(id);
        m["e2e"] = json!(format!("rustket:{nonce}.{tag}:ok"));
        m["msg"] = json!("FORGED-COPY");
        m
    };
    let tags: Vec<u64> = (1..upto).rev().collect();
    history(
        &rooms_b,
        tags.iter().map(|t| forged(&format!("x-{t}"), *t)).collect(),
    );
    let store_b = Arc::new(HostStore::default());
    let b = signed_in(&mock_b, "e2e-read-two-b", &store_b);
    wait_encryption(
        &b.rec,
        "b's prompt",
        Encryption::PassphraseNeeded { last_wrong: false },
    );
    let obs_b = RoomRec::new();
    let room_b = open(&b.account, ENC, &obs_b).unwrap();
    let t = obs_b.wait_timeline("b's rows", |t| enc_row(t, "x-1").is_some());
    for r in &t.rows {
        assert!(matches!(r.body, MessageBody::Encrypted { .. }), "{}", r.id);
        assert_eq!(r.encrypted, None);
    }
    assert!(!format!("{t:?}").contains("FORGED-COPY"));
    for chunk in tags.chunks(25) {
        let page_items = chunk.iter().map(|t| forged("x-1", *t)).collect();
        details_b
            .pinned
            .push(support::details::page("messages", page_items));
        let p = support::details::message_list(&room_b, rustket_ffi::MessageListKind::Pinned, 0)
            .unwrap();
        for h in &p.hits {
            assert!(h.text.is_empty(), "a copy shown decrypted for b");
        }
    }
    // A still shows its own.
    assert!(shows_decrypted(&room_a.snapshot(), "x-1", "secret of a"));
    room_a.detach();
    room_b.detach();
}

// The fix round: what a sign-out keeps, the calls against the snapshot,
// the quote fetches' work and limits.

/// The users whose passphrase the config file of `sid` keeps (the config
/// is saved on a thread of its own: wait for it).
fn kept(dirs: &HostDirs, sid: &str) -> Vec<String> {
    rustket_core::AppConfig::load(std::path::Path::new(&dirs.config_dir))
        .unwrap()
        .server(&ServerId(sid.to_owned()))
        .map(|e| e.e2e_kept_passphrases.clone())
        .unwrap_or_default()
}

/// The store's entries of server `sid`.
fn entries_of(store: &HostStore, sid: &str) -> Vec<String> {
    store
        .entries()
        .into_keys()
        .map(|(_, k)| k)
        .filter(|k| k.contains(sid))
        .collect()
}

fn remove_server(rk: &Arc<Rustket>, sid: &str) {
    let (rk, sid) = (rk.clone(), sid.to_owned());
    block_on_foreign(async move { rk.remove_server(sid).await }).unwrap();
}

/// `fetchMyKeys` answers the key pair the account uploaded.
fn serve_uploaded_keys(mock: &MockRc) {
    let up = mock.requests_to("POST", "/api/v1/e2e.setUserPublicAndPrivateKeys")[0].json();
    mock.route(
        "GET",
        "/api/v1/e2e.fetchMyKeys",
        Reply::json(
            200,
            json!({
                "public_key": up["public_key"],
                "private_key": up["private_key"],
                "success": true,
            }),
        ),
    );
}

/// The server ends the session (the token is refused from now on).
fn server_ends(mock: &MockRc, rec: &Recorder) {
    let states = rec.seen.lock().unwrap().states.len();
    mock.accept_token(false);
    mock.kill();
    rec.wait("signed out", |s| {
        s.states[states..]
            .iter()
            .find(|x| signed_out(SignedOutReason::SessionExpired)(x))
            .cloned()
    });
}

/// A sign-out the server ended keeps the generated passphrase (the person
/// may still save it) and remembers whose it is: signed out, the pending
/// call sees it (also when it cannot be read); the same user's next sign-in
/// unlocks the backup with it and takes it off the list; a second such
/// sign-out lists it once; the removal of the server deletes it with
/// everything else. Seen red: without the list the removal left the
/// passphrase in the store and the call answered `NotSignedIn`.
#[test]
fn a_kept_passphrase_is_seen_and_goes_with_the_server() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(false);
    let store = Arc::new(HostStore::default());
    let s = signed_in(&mock, "e2e-kept", &store);
    wait_encryption(&s.rec, "the new keys", Encryption::PassphraseToSave);
    let words = generated(&s.account).unwrap();
    serve_uploaded_keys(&mock);

    server_ends(&mock, &s.rec);
    wait_until("the key deleted", || {
        stored(&store, &private_entry(&s.sid)).is_none()
    });
    assert_eq!(
        stored(&store, &pending_entry(&s.sid)).as_deref(),
        Some(words.as_str())
    );
    wait_until("the user listed", || kept(&s.dirs, &s.sid) == [UID]);
    assert_eq!(pending(&s.account), Ok(true));
    store.fail_e2e_get.store(true, Ordering::SeqCst);
    assert_eq!(
        pending(&s.account),
        Ok(true),
        "unreadable counts as waiting"
    );
    store.fail_e2e_get.store(false, Ordering::SeqCst);

    // The same user again: the kept passphrase opens the backup.
    mock.accept_token(true);
    sign_in(&s.account, &s.rec);
    wait_encryption(&s.rec, "the kept passphrase", Encryption::PassphraseToSave);
    assert_eq!(generated(&s.account).unwrap(), words);
    wait_until("the list emptied", || kept(&s.dirs, &s.sid).is_empty());
    assert_eq!(
        mock.requests_to("POST", "/api/v1/e2e.setUserPublicAndPrivateKeys")
            .len(),
        1,
        "no second key pair"
    );

    server_ends(&mock, &s.rec);
    wait_until("the key deleted again", || {
        stored(&store, &private_entry(&s.sid)).is_none()
    });
    // Listed once (twice never equals this).
    wait_until("the user listed once", || kept(&s.dirs, &s.sid) == [UID]);

    remove_server(&s.rk, &s.sid);
    wait_until("nothing of the server in the store", || {
        entries_of(&store, &s.sid).is_empty()
    });
}

/// A sign-in as another user over a saved account: the old user's token
/// and private key are deleted, its passphrase waiting to be saved is kept
/// and listed (deleted with the server). Seen red: the old private key
/// stayed in the store. The pending call answers for what a removal would
/// delete: the saved user's passphrase while signed out without a token,
/// the kept one while the new user (with nothing pending) is signed in
/// (both answered `false` before it covered the removal's set).
#[test]
fn a_sign_in_as_another_user_drops_the_old_key() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(false);
    let store = Arc::new(HostStore::default());
    let (dirs, sid, words) = {
        let s = signed_in(&mock, "e2e-other-user", &store);
        wait_encryption(&s.rec, "the new keys", Encryption::PassphraseToSave);
        let words = generated(&s.account).unwrap();
        let sid = s.sid.clone();
        wait_until("the stored token", || {
            store.entries().contains_key(&token_entry(&sid))
        });
        (s.dirs.clone(), sid, words)
    };
    // The saved user's token is gone: the account starts signed out with
    // that user still saved; another user signs in.
    store.map.lock().unwrap().remove(&token_entry(&sid));
    mock.set_user("u-other");
    let rk = start_with_store(&dirs, &store);
    let account = rk.account(sid.clone()).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    rec.wait_state("signed out", |x| {
        matches!(x.phase, AccountPhase::SignedOut { .. })
    });
    assert_eq!(pending(&account), Ok(true), "the saved user's passphrase");
    let a = account.clone();
    block_on_foreign(async move { a.reload_login_options().await }).unwrap();
    sign_in(&account, &rec);
    wait_until("the old key deleted", || {
        stored(&store, &private_entry(&sid)).is_none()
    });
    assert_eq!(
        stored(&store, &pending_entry(&sid)).as_deref(),
        Some(words.as_str())
    );
    wait_until("the old user listed", || kept(&dirs, &sid) == [UID]);
    // The new user's own passphrase saved: only the kept one waits.
    wait_encryption(&rec, "the new user's keys", Encryption::PassphraseToSave);
    assert_eq!(saved(&account), Ok(()));
    wait_encryption(&rec, "saved", Encryption::Ready);
    assert_eq!(pending(&account), Ok(true), "the kept passphrase");

    remove_server(&rk, &sid);
    wait_until("nothing of the server in the store", || {
        entries_of(&store, &sid).is_empty()
    });
}

/// With `E2E_Enable` off and the keys held the account is `ReadOnly`, and
/// the calls agree with it: no unlock, no passphrase shown or confirmed
/// (the desktop's banner says "disabled", not "save"). On again, the
/// passphrase waits to be saved as before. Seen red: the passphrase call
/// answered while the snapshot said `ReadOnly`.
#[test]
fn settings_off_with_keys_held_is_read_only() {
    if proxied() {
        return;
    }
    let setting = |mock: &MockRc, on: bool| {
        mock.stream(
            "stream-notify-all",
            "public-settings-changed",
            json!(["updated", {"_id": "E2E_Enable", "value": on}]),
        );
    };
    {
        let (mock, _rooms) = mock(true);
        mock.set_setting("E2E_Enable", json!(false));
        let store = Arc::new(HostStore::default());
        let s = signed_in_with(&mock, "e2e-read-only", &store, |sid| cache_key(&store, sid));
        wait_encryption(&s.rec, "read-only keys", Encryption::ReadOnly);
        assert_eq!(
            refused(unlock(&s.account, &passphrase())),
            Refusal::EncryptionNotWaiting
        );
        assert_eq!(
            refused(generated(&s.account)),
            Refusal::EncryptionNotWaiting
        );
        assert!(!s.account.state().insecure);
    }
    let (mock, _rooms) = mock(false);
    let store = Arc::new(HostStore::default());
    let s = signed_in(&mock, "e2e-read-only-save", &store);
    wait_encryption(&s.rec, "the new keys", Encryption::PassphraseToSave);
    setting(&mock, false);
    wait_encryption(&s.rec, "read-only", Encryption::ReadOnly);
    assert_eq!(
        refused(generated(&s.account)),
        Refusal::EncryptionNotWaiting
    );
    assert_eq!(refused(saved(&s.account)), Refusal::EncryptionNotWaiting);
    assert_eq!(pending(&s.account), Ok(true));
    setting(&mock, true);
    // The setting back on may also start the keys again (a short
    // `Loading`): wait for the call, not only for the first such state.
    wait_encryption(&s.rec, "to save again", Encryption::PassphraseToSave);
    wait_until("the passphrase offered again", || {
        generated(&s.account).is_ok()
    });
}

/// `[ ](…?msg=id)` links to `ids`.
fn quoting(mock: &MockRc, ids: &[String]) -> String {
    ids.iter()
        .map(|id| format!("[ ]({}/group/enc?msg={id})", mock.url()))
        .collect::<Vec<_>>()
        .join(" ")
        + " about these"
}

/// `chat.getMessage`: ids starting with `k-` are plain messages of another
/// room, the rest unknown (400, as Rocket.Chat answers).
fn quote_route(mock: &MockRc) {
    use support::rooms::{BOB, T0};
    mock.route_fn("GET", "/api/v1/chat.getMessage", |r| {
        let id = r.query_param("msgId").unwrap_or_default();
        if id.starts_with("k-") {
            let m = support::rooms::message("r-elsewhere", &id, T0, (BOB, "bob"), "quoted text");
            Reply::json(200, json!({"message": m, "success": true}))
        } else {
            Reply::json(400, json!({"success": false}))
        }
    });
}

/// Rooms visited by the decrypting passes of `ENC`, whose `n` rows each
/// quote five ids of `prefix`, from the pass that decrypted the rows until
/// the quotes are settled; each id asked once.
fn visits_for_quotes(n: usize, prefix: &str) -> u64 {
    use support::rooms::{RoomRec, T0, open};

    let (mock, rooms) = mock(true);
    keyed(&mock, true, json!({}));
    quote_route(&mock);
    let rows: Vec<Value> = (0..n)
        .map(|i| {
            let ids: Vec<String> = (0..5).map(|j| format!("{prefix}-{i}-{j}")).collect();
            encrypted(
                &format!("row-{i}"),
                T0 + 1_000 + i as i64,
                &quoting(&mock, &ids),
            )
        })
        .collect();
    history(&rooms, rows);
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(
        &mock,
        &format!("e2e-quote-work-{prefix}-{n}"),
        &store,
        |sid| cache_key(&store, sid),
    );
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    obs.wait_timeline("the rows decrypted", |t| {
        (0..n).all(|i| shows_decrypted(t, &format!("row-{i}"), "about these"))
    });
    // From the pass that decrypted the rows (and named the quotes) on.
    let before = s.account.encrypted_room_visits_for_tests();
    let asked = || mock.requests_to("GET", "/api/v1/chat.getMessage");
    wait_until("every quote asked", || asked().len() >= 5 * n);
    if prefix.starts_with('k') {
        obs.wait_timeline("the quotes shown", |t| {
            (0..n)
                .all(|i| enc_row(t, &format!("row-{i}")).is_some_and(|r| r.attachments.len() == 5))
        });
    } else {
        // A fixed wait only bounds the window in which the failed answers
        // must cause no pass.
        std::thread::sleep(Duration::from_millis(500));
    }
    let mut ids: Vec<String> = asked()
        .iter()
        .filter_map(|r| r.query_param("msgId"))
        .collect();
    assert_eq!(ids.len(), 5 * n, "an id asked twice");
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 5 * n, "an id asked twice");
    let visits = s.account.encrypted_room_visits_for_tests() - before;
    room.detach();
    visits
}

/// A room whose `n` rows each quote five messages the server does not
/// have (or does) costs a number of passes that does not grow with `n`:
/// failed fetches cause none, fetched ones one more once all have arrived.
/// A pass decrypts at most each message of a room it visits once, so the
/// decryptions grow linearly in `n` (counted: the rooms the passes visit,
/// `encrypted_room_visits_for_tests`). Seen red: with every answer making
/// the room wait again, the visits grew with `n` (one per round of six).
#[test]
fn quotes_cost_passes_that_do_not_grow_with_the_room() {
    if proxied() {
        return;
    }
    for prefix in ["u", "k"] {
        let small = visits_for_quotes(4, prefix);
        let large = visits_for_quotes(24, prefix);
        // Fetched quotes: one revisit; any other batch that changes the
        // room (its read state, split differently on a loaded machine)
        // adds one, whatever `n`. One revisit per answer gave 15 and 24.
        assert!(
            small <= 8 && large <= 8,
            "{prefix}: {small} visits for 4 rows, {large} for 24"
        );
    }
}

/// The quote fetches' limits: at most six at once, an id longer than an
/// address may carry never asked, a failed one not again within the
/// minute. Seen red with each limit removed (twelve at once, the long id
/// asked, the failed one asked again).
#[test]
fn quote_fetches_keep_their_limits() {
    use support::rooms::{BOB, RoomRec, T0, open};

    if proxied() {
        return;
    }
    let (mock, rooms) = mock(true);
    keyed(&mock, true, json!({}));
    let gate = Gate::new();
    mock.route(
        "GET",
        "/api/v1/chat.getMessage",
        Reply::json(400, json!({"success": false})).held(&gate),
    );
    let ids: Vec<String> = (0..10).map(|i| format!("l-{i}")).collect();
    let long = "x".repeat(256);
    history(
        &rooms,
        vec![
            encrypted("q-a", T0 + 1_000, &quoting(&mock, &ids[..5])),
            encrypted("q-b", T0 + 2_000, &quoting(&mock, &ids[5..])),
            encrypted(
                "q-c",
                T0 + 3_000,
                &quoting(&mock, std::slice::from_ref(&long)),
            ),
        ],
    );
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-quote-limits", &store, |sid| {
        cache_key(&store, sid)
    });
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    let asked = |id: &str| {
        mock.requests_to("GET", "/api/v1/chat.getMessage")
            .iter()
            .filter(|r| r.query_param("msgId").as_deref() == Some(id))
            .count()
    };
    let all = || mock.requests_to("GET", "/api/v1/chat.getMessage").len();
    wait_until("six fetches", || all() >= 6);
    // A fixed wait only bounds the window in which no seventh may start.
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(all(), 6);
    gate.open();
    wait_until("every quote asked", || all() >= 10);
    assert_eq!(asked(&long), 0);

    // A new message quotes a failed id and a new one: only the new one is
    // asked.
    let mut later = encrypted(
        "q-d",
        T0 + 4_000,
        &quoting(&mock, &["l-0".to_owned(), "l-new".to_owned()]),
    );
    later["u"] = json!({"_id": BOB, "username": "bob", "name": "bob"});
    mock.stream("stream-room-messages", "__my_messages__", json!([later]));
    obs.wait_timeline("the new row", |t| shows_decrypted(t, "q-d", "about these"));
    wait_until("the new id asked", || asked("l-new") == 1);
    // A fixed wait only bounds the window in which the failed id must not
    // be asked again.
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(asked("l-0"), 1);
    assert_eq!(all(), 11);
    room.detach();
}

/// A thread list whose parent waits for the room's key shows it as
/// encrypted, then as text once the key arrives (the list reads its
/// undecrypted parents again). Seen red with the lists never read again.
#[test]
fn a_thread_list_reads_its_parent_again_when_the_key_arrives() {
    use rustket_ffi::ThreadFilter;
    use support::rooms::{ListRec, RoomRec, T0, ThreadRoutes, open, thread_list};

    if proxied() {
        return;
    }
    let (mock, rooms) = mock(true);
    keyed(&mock, false, json!({}));
    let threads = ThreadRoutes::install(&mock, &rooms);
    let mut parent = encrypted("tp-1", T0 + 1_000, "listed secret");
    parent["tcount"] = json!(1);
    parent["tlm"] = json!(support::rooms::iso(T0 + 2_000));
    let mut reply = encrypted("tp-2", T0 + 2_000, "reply");
    reply["tmid"] = json!("tp-1");
    history(&rooms, vec![parent, reply]);
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-list-reread", &store, |sid| {
        cache_key(&store, sid)
    });
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    obs.wait_timeline("waiting rows", |t| {
        encrypted_reason(t, "tp-1") == Some(EncryptedReason::Waiting)
    });
    let lobs = ListRec::new();
    let list = thread_list(&room, ThreadFilter::All, "", &lobs).unwrap();
    lobs.wait_list("the parent listed", |l| {
        l.rows
            .iter()
            .any(|r| r.id == "tp-1" && texts(&r.preview.text).contains("preview.encrypted"))
    });
    let mut sub = support::rooms::sub_event(ENC);
    sub["E2EKey"] = json!(field("node_wrapped"));
    mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", sub]),
    );
    lobs.wait_list("the parent decrypted", |l| {
        l.rows
            .iter()
            .any(|r| r.id == "tp-1" && texts(&r.preview.text).contains("listed secret"))
    });
    drop((list, threads));
    room.detach();
}

/// An encrypted file of a decrypted message is shown without an address
/// (files are not decrypted here yet). Seen red with the passes' hook off:
/// the row showed a file with the server's address.
#[test]
fn encrypted_files_of_decrypted_messages_have_no_address() {
    use rustket_ffi::AttachmentContent;
    use support::rooms::{RoomRec, T0, open};

    if proxied() {
        return;
    }
    let (mock, rooms) = mock(true);
    keyed(&mock, true, json!({}));
    let payload = json!({
        "msg": "see the file",
        "attachments": [{
            "type": "file",
            "title": "secret.pdf",
            "title_link": "/file-upload/f-1/secret.pdf",
            "title_link_download": true,
            "encryption": {"key": {"k": "x", "kty": "oct"}, "iv": "aXY="},
        }, {
            "title": "secret.png",
            "title_link": "/file-upload/f-2/secret.png",
            "image_url": "/file-upload/f-2/secret.png",
            "image_type": "image/png",
            "encryption": {"key": {"k": "x", "kty": "oct"}, "iv": "aXY="},
        }],
    });
    let mut m = encrypted("file-1", T0 + 1_000, "");
    m["content"] = room_key().encrypt_json(&payload).unwrap().to_json();
    history(&rooms, vec![m]);
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-read-files", &store, |sid| {
        cache_key(&store, sid)
    });
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    let t = obs.wait_timeline("decrypted", |t| {
        shows_decrypted(t, "file-1", "see the file")
    });
    let row = enc_row(&t, "file-1").unwrap();
    for a in &row.attachments {
        assert!(
            !matches!(
                a.content,
                AttachmentContent::Image { .. } | AttachmentContent::File { .. }
            ),
            "a file with an address"
        );
        assert!(!format!("{a:?}").contains("file-upload"));
    }
    room.detach();
}

/// The queue of quotes waiting for a fetch holds at most 512 ids: with six
/// fetches held and 550 unknown ids named, 518 are asked in all; the rest
/// are dropped (failed fetches bring no new pass). Seen red with the cap
/// removed (all 550 asked).
#[test]
fn the_quote_queue_is_bounded() {
    use support::rooms::{BOB, RoomRec, T0, open};

    if proxied() {
        return;
    }
    let (mock, rooms) = mock(true);
    keyed(&mock, true, json!({}));
    let gate = Gate::new();
    mock.route(
        "GET",
        "/api/v1/chat.getMessage",
        Reply::json(400, json!({"success": false})).held(&gate),
    );
    let ids = |i: usize| -> Vec<String> { (0..5).map(|j| format!("cap-{i}-{j}")).collect() };
    history(
        &rooms,
        (0..50)
            .map(|i| {
                encrypted(
                    &format!("c-{i}"),
                    T0 + 1_000 + i as i64,
                    &quoting(&mock, &ids(i)),
                )
            })
            .collect(),
    );
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-quote-queue", &store, |sid| {
        cache_key(&store, sid)
    });
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    obs.wait_timeline("the page decrypted", |t| {
        (0..50).all(|i| shows_decrypted(t, &format!("c-{i}"), "about these"))
    });
    for i in 50..110 {
        let mut m = encrypted(
            &format!("c-{i}"),
            T0 + 1_000 + i as i64,
            &quoting(&mock, &ids(i)),
        );
        m["u"] = json!({"_id": BOB, "username": "bob", "name": "bob"});
        mock.stream("stream-room-messages", "__my_messages__", json!([m]));
    }
    obs.wait_timeline("every row decrypted", |t| {
        (50..110).all(|i| shows_decrypted(t, &format!("c-{i}"), "about these"))
    });
    let all = || mock.requests_to("GET", "/api/v1/chat.getMessage").len();
    wait_until("six fetches", || all() >= 6);
    assert_eq!(all(), 6);
    gate.open();
    wait_until("the queue drained", || all() >= 518);
    // A fixed wait only bounds the window in which no dropped id may be
    // asked.
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(all(), 518);
    room.detach();
}
