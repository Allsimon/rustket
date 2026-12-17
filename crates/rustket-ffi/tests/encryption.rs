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
    Account, AccountPhase, AccountSnapshot, Encryption, EncryptionFailure, FfiError, HostDirs,
    Refusal, Rustket, SignedOutReason,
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
/// request, the state `Off` (`Loading` while the settings are unknown),
/// and the calls refuse.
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
/// passphrase waits cannot be read: it counts as waiting. Signed out, the
/// call refuses.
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
    assert_eq!(pending(&account), Err(FfiError::NotSignedIn));
}
