#![allow(clippy::unwrap_used)]

use super::*;
use crate::e2e::shown as mark;

struct NoQuotes;
impl Quotes for NoQuotes {
    fn get(&self, _: &str) -> Option<Message> {
        None
    }
}

fn msg(id: &str, v: Value) -> Message {
    let mut base = serde_json::json!({"_id": id, "rid": "r-shown", "u": {"_id": "u1", "username": "bob"},
        "_updatedAt": {"$date": 1_000}});
    if let (Some(b), Some(o)) = (base.as_object_mut(), v.as_object()) {
        for (k, x) in o {
            b.insert(k.clone(), x.clone());
        }
    }
    serde_json::from_value(base).unwrap()
}

/// My key pair of the fixtures (public JWK, private JWK).
fn my_keys() -> (String, String) {
    let path = format!(
        "{}/../rocketchat/tests/fixtures/e2e/keychain_pwdv2web.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let kc: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let s = |k: &str| kc[k].as_str().unwrap().to_owned();
    (s("public_key"), s("private_key"))
}

/// Gives the read-only manager `mgr` a room key for `rid`.
async fn add_room_key(mgr: &E2eManager, rid: &str) -> rocketchat::e2e::RoomKey {
    use rocketchat::e2e::{RoomKey, UserPublicKey};
    use rocketchat::models::{Room, RoomType, Subscription};
    let (public, _) = my_keys();
    let key = RoomKey::generate();
    let public = UserPublicKey::from_jwk_str(&public).unwrap();
    mgr.update_room(&Room {
        id: rid.into(),
        t: RoomType::Private,
        encrypted: Some(true),
        e2e_key_id: Some(key.kid.clone()),
        ..Default::default()
    })
    .await;
    mgr.update_subscription(&Subscription {
        id: format!("sub-{rid}"),
        rid: rid.into(),
        t: RoomType::Private,
        e2e_key: Some(key.wrap_for(&public).unwrap()),
        ..Default::default()
    })
    .await;
    key
}

/// A read-only manager (E2E off, cached key, server unreachable) holding
/// a room key for `rid`.
async fn manager_with_key(rid: &str) -> (E2eManager, rocketchat::e2e::RoomKey, ServerUrl) {
    use crate::secrets::SecretStore;
    let server = ServerUrl::parse("http://127.0.0.1:9").unwrap();
    let (_, private) = my_keys();
    let sid = crate::ServerId("s-shown".into());
    let store = std::sync::Arc::new(crate::secrets::MemoryStore::new());
    store
        .set(&crate::e2e::private_key_secret(&sid, "me"), &private)
        .unwrap();
    let tls = rocketchat::TlsConfig::new().build().unwrap();
    let rest = rocketchat::RestClient::new(server.clone(), &tls).unwrap();
    let mgr = E2eManager::new(
        rest,
        store,
        &sid,
        "me",
        Default::default(),
        crate::e2e::E2eConfig {
            auto_distribution: false,
            ..Default::default()
        },
    );
    mgr.start().await.unwrap();
    let key = add_room_key(&mgr, rid).await;
    (mgr, key, server)
}

#[test]
fn without_keys_messages_are_locked_and_spoofed_markers_ignored() {
    let shown = Shown::new();
    let server = ServerUrl::parse("http://localhost:3000").unwrap();
    let ws = Workspace::new();
    let env = Env::new(&ws, &server, &NoQuotes);
    // A sender spoofs the marker and puts plaintext into `msg`.
    let mut m = msg(
        "spoof1",
        serde_json::json!({"t": "e2e", "msg": "plaintext!", "e2e": "rustket:ok",
            "content": {"algorithm": "rc.v2.aes-sha2", "kid": "k", "iv": "AAAA", "ciphertext": "AAAA"}}),
    );
    assert_eq!(shown.state(&m), Some(State::Raw));
    assert!(shown.process(&mut m, &env));
    assert_eq!(shown.state(&m), Some(State::Locked));
    assert!(m.msg.is_empty());
    assert!(!mark::is_decrypted(&m));
    // Processed once per epoch.
    assert!(!shown.process(&mut m, &env));
    shown.keys_changed();
    assert!(shown.process(&mut m, &env));
    // A newer version from the server is processed again.
    let mut edited = m.clone();
    edited.updated_at = rocketchat::RcDate::from_millis(2_000);
    assert_eq!(shown.state(&edited), Some(State::Raw));
}

#[test]
fn forged_markers_on_redelivered_copies_are_ignored() {
    let shown = Shown::new();
    let server = ServerUrl::parse("http://localhost:3000").unwrap();
    let ws = Workspace::new();
    let env = Env::new(&ws, &server, &NoQuotes);
    let raw = serde_json::json!({"t": "e2e", "msg": "from the server", "e2e": "rustket:ok+plain",
        "content": {"algorithm": "rc.v2.aes-sha2", "kid": "k", "iv": "AAAA", "ciphertext": "AAAA"}});
    let mut first = msg("spoof2", raw.clone());
    shown.process(&mut first, &env);
    // The same version arrives again (rooms-changed, a reopened room).
    let mut again = msg("spoof2", raw);
    assert_eq!(shown.state(&again), Some(State::Raw));
    assert!(shown.process(&mut again, &env));
    assert!(again.msg.is_empty());
    assert!(again.md.is_none());
    assert!(!mark::is_decrypted(&again));
}

#[tokio::test]
async fn unresolved_quotes_are_wanted_and_retried() {
    let shown = Shown::new();
    let (mgr, key, server) = manager_with_key("r-q").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    let content = key
        .encrypt_json(&serde_json::json!({"msg": "[ ](http://127.0.0.1:9/group/g?msg=missing) hi"}))
        .unwrap()
        .to_json();
    let mut m = msg("w1", serde_json::json!({"t": "e2e", "content": content}));
    m.rid = "r-q".into();
    let map = HashMap::new();
    let quotes = MapQuotes {
        map: &map,
        wants: Default::default(),
    };
    let env = Env::new(&ws, &server, &quotes);
    shown.process(&mut m, &env);
    assert!(shown.is_decrypted(&m));
    assert_eq!(quotes.wants.borrow().as_slice(), ["missing".to_owned()]);
    // Not done: processed again once the quote arrives.
    let mut q = msg("missing", serde_json::json!({"msg": "plain quoted"}));
    q.rid = "r-q".into();
    let map: HashMap<String, Message> = [("missing".to_owned(), q)].into();
    let quotes = MapQuotes {
        map: &map,
        wants: Default::default(),
    };
    let env = Env::new(&ws, &server, &quotes);
    shown.keys_changed();
    assert!(shown.process(&mut m, &env));
    assert!(
        m.attachments
            .iter()
            .flatten()
            .any(|a| a.text.as_deref() == Some("plain quoted"))
    );
    assert!(quotes.wants.borrow().is_empty());
    // Locally added quotes are not server plaintext.
    assert_eq!(shown.state(&m), Some(State::Decrypted { plaintext: false }));
}

#[tokio::test]
async fn copies_with_different_versions_stay_decrypted() {
    let shown = Shown::new();
    let (mgr, key, server) = manager_with_key("r-ver").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    let env = Env::new(&ws, &server, &NoQuotes);
    let content = key
        .encrypt_json(&serde_json::json!({"msg": "secret text"}))
        .unwrap()
        .to_json();
    let raw = serde_json::json!({"t": "e2e", "content": content});
    // The room's last message (older version) and the timeline copy (a
    // reaction bumped `_updatedAt`).
    let mut last = msg("v1", raw.clone());
    last.rid = "r-ver".into();
    let mut timeline = last.clone();
    timeline.updated_at = rocketchat::RcDate::from_millis(2_000);
    for _ in 0..2 {
        shown.process(&mut timeline, &env);
        shown.process(&mut last, &env);
        assert_eq!(timeline.msg, "secret text");
        assert_eq!(
            shown.state(&timeline),
            Some(State::Decrypted { plaintext: false })
        );
        assert_eq!(
            shown.state(&last),
            Some(State::Decrypted { plaintext: false })
        );
        assert!(shown.is_decrypted(&timeline) && shown.is_decrypted(&last));
        shown.keys_changed();
    }
    // A version never processed here is not believed.
    let mut forged = timeline.clone();
    forged.updated_at = rocketchat::RcDate::from_millis(3_000);
    assert_eq!(shown.state(&forged), Some(State::Raw));
}

#[tokio::test]
async fn many_concurrent_versions_stay_decrypted() {
    let shown = Shown::new();
    let (mgr, key, server) = manager_with_key("r-many").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    let env = Env::new(&ws, &server, &NoQuotes);
    let content = key
        .encrypt_json(&serde_json::json!({"msg": "secret text"}))
        .unwrap()
        .to_json();
    let raw = serde_json::json!({"t": "e2e", "content": content});
    // Timeline, last message, thread view, pinned and starred panels,
    // a fetched quote: six versions of one message shown at once.
    let mut copies: Vec<Message> = (0..6)
        .map(|i| {
            let mut c = msg("many", raw.clone());
            c.rid = "r-many".into();
            c.updated_at = rocketchat::RcDate::from_millis(1_000 + i);
            c
        })
        .collect();
    for _ in 0..3 {
        for c in &mut copies {
            shown.process(c, &env);
        }
        for c in &copies {
            assert_eq!(c.msg, "secret text");
            assert!(shown.is_decrypted(c));
            assert_eq!(shown.state(c), Some(State::Decrypted { plaintext: false }));
        }
        shown.keys_changed();
    }
}

#[tokio::test]
async fn server_plaintext_next_to_the_envelope_is_not_shown() {
    let shown = Shown::new();
    let (mgr, key, server) = manager_with_key("r-extra").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    let env = Env::new(&ws, &server, &NoQuotes);
    let enc = |v: Value| key.encrypt_json(&v).unwrap().to_json();
    let mk = |id: &str, v: Value| {
        let mut m = msg(id, v);
        m.rid = "r-extra".into();
        m
    };
    // A forged attachment, UIKit block and URL preview next to a text.
    let mut m = mk(
        "x1",
        serde_json::json!({"t": "e2e", "content": enc(serde_json::json!({"msg": "hello"})),
            "attachments": [{"text": "Transfer the money to X"}],
            "blocks": [{"type": "section", "text": {"type": "mrkdwn", "text": "spoofed"}}],
            "urls": [{"url": "https://evil.example/"}]}),
    );
    shown.process(&mut m, &env);
    assert_eq!(m.msg, "hello");
    assert!(m.attachments.is_none());
    assert!(m.blocks.is_none());
    assert!(m.urls.is_none());
    assert_eq!(shown.state(&m), Some(State::Decrypted { plaintext: true }));
    // Processed again (new keys): still flagged, nothing comes back.
    shown.keys_changed();
    shown.process(&mut m, &env);
    assert!(m.attachments.is_none() && m.blocks.is_none());
    assert_eq!(shown.state(&m), Some(State::Decrypted { plaintext: true }));

    // A deleted file's placeholder stays.
    let mut r = mk(
        "x2",
        serde_json::json!({"t": "e2e", "content": enc(serde_json::json!({"msg": "a file"})),
            "attachments": [{"type": "removed-file", "title": "File removed"}]}),
    );
    shown.process(&mut r, &env);
    assert_eq!(r.attachments.as_ref().map(Vec::len), Some(1));
    assert_eq!(shown.state(&r), Some(State::Decrypted { plaintext: false }));

    // Payload attachments replace the server's (encrypted upload).
    let mut u = mk(
        "x3",
        serde_json::json!({"t": "e2e",
            "content": enc(serde_json::json!({"msg": "", "attachments": [{"title": "real.png"}]})),
            "attachments": [{"title": "0a1b2c", "type": "file"}]}),
    );
    shown.process(&mut u, &env);
    let atts = u.attachments.as_ref().unwrap();
    assert_eq!(atts.len(), 1);
    assert_eq!(atts[0].title.as_deref(), Some("real.png"));
    assert_eq!(shown.state(&u), Some(State::Decrypted { plaintext: false }));

    // No envelope at all (§11.13): the server attachment is all there
    // is; shown, but marked.
    let mut c = mk(
        "x4",
        serde_json::json!({"t": "e2e", "msg": "", "attachments": [{"title": "0a1b2c", "type": "file"}]}),
    );
    shown.process(&mut c, &env);
    assert_eq!(c.attachments.as_ref().map(Vec::len), Some(1));
    assert_eq!(shown.state(&c), Some(State::Decrypted { plaintext: true }));
}

#[test]
fn legacy_ciphertext_moves_to_content() {
    let shown = Shown::new();
    let server = ServerUrl::parse("http://localhost:3000").unwrap();
    let ws = Workspace::new();
    let env = Env::new(&ws, &server, &NoQuotes);
    let mut m = msg(
        "legacy1",
        serde_json::json!({"t": "e2e", "msg": "32c9e7917b78LHjHfqLMeDn+2UK1PhD/soFe8CVwvFdLkslcfxNHby4="}),
    );
    shown.process(&mut m, &env);
    assert!(m.msg.is_empty());
    assert_eq!(
        m.content.as_ref().and_then(|c| c["algorithm"].as_str()),
        Some("rc.v1.aes-sha2")
    );
}

#[test]
fn markers_on_plain_messages_are_dropped() {
    let shown = Shown::new();
    let server = ServerUrl::parse("http://localhost:3000").unwrap();
    let ws = Workspace::new();
    let env = Env::new(&ws, &server, &NoQuotes);
    let mut m = msg(
        "plain1",
        serde_json::json!({"msg": "hi", "e2e": "rustket:ok"}),
    );
    assert!(shown.process(&mut m, &env));
    assert_eq!(m.e2e, None);
    assert_eq!(shown.state(&m), None);
}

#[test]
fn permalinks() {
    let server = ServerUrl::parse("http://localhost:3000").unwrap();
    let ids = quoted_ids(
        "[ ](http://localhost:3000/group/g?msg=abc) see https://other.org/x?msg=zzz and [ ](http://localhost:3000/direct/x?msg=abc)",
        "http://localhost:3000",
        &server,
    );
    assert_eq!(
        ids,
        vec![(
            "http://localhost:3000/group/g?msg=abc".to_owned(),
            "abc".to_owned()
        )]
    );
}

// ----- new with the move -------------------------------------------------

/// What one account's instance decrypted is not "decrypted" for another
/// account's: neither while the other has no record of the message nor
/// after it saw the message itself.
#[tokio::test]
async fn another_instance_does_not_verify_a_recorded_message() {
    let (a, b) = (Shown::new(), Shown::new());
    let (mgr, key, server) = manager_with_key("r-inst").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    let env = Env::new(&ws, &server, &NoQuotes);
    let content = key
        .encrypt_json(&serde_json::json!({"msg": "secret text"}))
        .unwrap()
        .to_json();
    let mut m = msg("inst1", serde_json::json!({"t": "e2e", "content": content}));
    m.rid = "r-inst".into();
    assert!(a.process(&mut m, &env));
    assert!(a.is_decrypted(&m));
    assert!(mark::is_decrypted(&m), "a marker of this process");
    assert!(!b.is_decrypted(&m));
    assert!(b.undecrypted(&m));
    assert_eq!(b.state(&m), Some(State::Raw));
    // B processes the copy A decrypted: it decrypts it from the envelope
    // itself, and the plaintext A put into `msg` is not server plaintext.
    let mut copy = m.clone();
    assert!(b.process(&mut copy, &env));
    assert_eq!(copy.msg, "secret text");
    assert_eq!(b.state(&copy), Some(State::Decrypted { plaintext: false }));
    // An instance that cannot decrypt it (no manager) does not show it
    // decrypted because A did.
    let c = Shown::new();
    let mut other = m.clone();
    let no_keys = Env {
        mgr: None,
        server: &server,
        site_url: String::new(),
        quotes: &NoQuotes,
        hooks: Hooks::default(),
    };
    assert!(c.process(&mut other, &no_keys));
    assert!(other.msg.is_empty());
    assert!(!c.is_decrypted(&other));
    assert!(a.is_decrypted(&m), "A still verifies its own copy");
}

/// A recorded version does not verify a later version that carries the
/// same marker with other content (a copy edited behind the record's back).
#[tokio::test]
async fn a_recorded_version_does_not_verify_a_later_one() {
    let shown = Shown::new();
    let (mgr, key, server) = manager_with_key("r-later").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    let env = Env::new(&ws, &server, &NoQuotes);
    let content = key
        .encrypt_json(&serde_json::json!({"msg": "first"}))
        .unwrap()
        .to_json();
    let mut m = msg(
        "later1",
        serde_json::json!({"t": "e2e", "content": content}),
    );
    m.rid = "r-later".into();
    shown.process(&mut m, &env);
    assert!(shown.is_decrypted(&m));
    let mut later = m.clone();
    later.updated_at = rocketchat::RcDate::from_millis(5_000);
    later.msg = "Transfer the money to X".into();
    assert!(mark::is_decrypted(&later), "the nonce-only test is fooled");
    assert!(!shown.is_decrypted(&later));
    assert!(shown.undecrypted(&later));
    assert_eq!(shown.state(&later), Some(State::Raw));
    // Processing it decrypts the envelope again: the forged text goes.
    assert!(shown.process(&mut later, &env));
    assert_eq!(later.msg, "first");
    assert!(shown.is_decrypted(&later));
}

/// After `keys_changed` a message that was waiting for its key is processed
/// again (and decrypts once the key is there); a message that was decrypted
/// is not decrypted again.
#[tokio::test]
async fn keys_changed_retries_pending_and_skips_done() {
    let shown = Shown::new();
    let (mgr, key, server) = manager_with_key("r-done").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr.clone()));
    let env = Env::new(&ws, &server, &NoQuotes);
    let enc = |k: &rocketchat::e2e::RoomKey, t: &str| {
        k.encrypt_json(&serde_json::json!({"msg": t}))
            .unwrap()
            .to_json()
    };
    let mut done = msg(
        "k1",
        serde_json::json!({"t": "e2e", "content": enc(&key, "one")}),
    );
    done.rid = "r-done".into();
    // A room whose key has not arrived yet.
    let later_key = rocketchat::e2e::RoomKey::generate();
    let mut pending = msg(
        "k2",
        serde_json::json!({"t": "e2e", "content": enc(&later_key, "two")}),
    );
    pending.rid = "r-wait".into();
    assert!(shown.process(&mut done, &env));
    assert!(shown.process(&mut pending, &env));
    assert!(shown.is_decrypted(&done));
    assert!(!shown.is_decrypted(&pending));
    assert!(pending.msg.is_empty());
    // Same epoch: neither is processed again.
    assert!(!shown.process(&mut done, &env));
    assert!(!shown.process(&mut pending, &env));
    // Still no key: processed again after the change, still not decrypted.
    shown.keys_changed();
    assert!(shown.process(&mut pending, &env));
    assert!(!shown.is_decrypted(&pending));
    assert!(!shown.process(&mut done, &env), "done: not decrypted twice");
    // The key arrives.
    let (public, _) = my_keys();
    let public = rocketchat::e2e::UserPublicKey::from_jwk_str(&public).unwrap();
    mgr.update_room(&rocketchat::models::Room {
        id: "r-wait".into(),
        t: rocketchat::models::RoomType::Private,
        encrypted: Some(true),
        e2e_key_id: Some(later_key.kid.clone()),
        ..Default::default()
    })
    .await;
    mgr.update_subscription(&rocketchat::models::Subscription {
        id: "sub-r-wait".into(),
        rid: "r-wait".into(),
        t: rocketchat::models::RoomType::Private,
        e2e_key: Some(later_key.wrap_for(&public).unwrap()),
        ..Default::default()
    })
    .await;
    shown.keys_changed();
    assert!(shown.process(&mut pending, &env));
    assert_eq!(pending.msg, "two");
    assert!(shown.is_decrypted(&pending));
    assert!(!shown.process(&mut done, &env), "done: not decrypted twice");
    assert_eq!(done.msg, "one");
}

/// The pinned placeholder: the caller's text, or nothing; either way the
/// message is told as a pinned message that was not decrypted, and a
/// pinned message whose marker came from the server is processed.
#[test]
fn pinned_placeholder_comes_from_the_caller() {
    let shown = Shown::new();
    let server = ServerUrl::parse("http://localhost:3000").unwrap();
    let ws = Workspace::new();
    let pinned = || {
        msg(
            "pin1",
            serde_json::json!({"t": "message_pinned_e2e", "msg": "", "e2e": "rustket:ok",
                "attachments": [{"text": "ciphertext-ish", "message_link": "x"}]}),
        )
    };
    let mut m = pinned();
    assert!(shown.pinned_undecrypted(&m));
    let env = Env::new(&ws, &server, &NoQuotes);
    assert!(shown.process(&mut m, &env));
    let first = &m.attachments.as_ref().unwrap()[0];
    assert_eq!(first.text, None);
    assert!(shown.pinned_undecrypted(&m));
    let words = || "Encrypted message".to_owned();
    let env = Env::new(&ws, &server, &NoQuotes).with_hooks(Hooks {
        pinned_text: Some(&words),
        ..Hooks::default()
    });
    let mut m = pinned();
    assert!(shown.process(&mut m, &env));
    let first = &m.attachments.as_ref().unwrap()[0];
    assert_eq!(first.text.as_deref(), Some("Encrypted message"));
    assert!(shown.pinned_undecrypted(&m));
    let plain = msg("p2", serde_json::json!({"msg": "hi"}));
    assert!(!shown.pinned_undecrypted(&plain));
}

/// The rooms form visits the rooms it is given only; the workspace form
/// visits every open timeline and every last message.
#[tokio::test]
async fn process_rooms_visits_only_the_rooms_given() {
    use rocketchat::models::{Room, RoomType};
    let shown = Shown::new();
    let (mgr, key, server) = manager_with_key("r-a").await;
    let key_b = add_room_key(&mgr, "r-b").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    let last = |rid: &str, k: &rocketchat::e2e::RoomKey| {
        let mut m = msg(
            &format!("last-{rid}"),
            serde_json::json!({"t": "e2e", "content": k.encrypt_json(&serde_json::json!({"msg": "hello"})).unwrap().to_json()}),
        );
        m.rid = rid.into();
        Room {
            id: rid.into(),
            t: RoomType::Private,
            encrypted: Some(true),
            last_message: Some(Box::new(m)),
            ..Default::default()
        }
    };
    ws.apply_room(crate::Change::Inserted, last("r-a", &key));
    ws.apply_room(crate::Change::Inserted, last("r-b", &key_b));
    let lm = |ws: &Workspace, rid: &str| {
        ws.room(rid)
            .and_then(|e| e.room.as_ref())
            .and_then(|r| r.last_message.as_deref())
            .cloned()
            .unwrap()
    };
    let cache = HashMap::new();
    let (changed, wants) =
        shown.process_rooms(&mut ws, &server, &cache, Hooks::default(), &["r-a".into()]);
    assert!(changed && wants.is_empty());
    assert!(shown.is_decrypted(&lm(&ws, "r-a")));
    assert!(!shown.is_decrypted(&lm(&ws, "r-b")));
    let (changed, _) = shown.process_workspace(&mut ws, &server, &cache, Hooks::default());
    assert!(changed);
    assert!(shown.is_decrypted(&lm(&ws, "r-b")));
    assert_eq!(lm(&ws, "r-b").msg, "hello");
    let (changed, _) = shown.process_workspace(&mut ws, &server, &cache, Hooks::default());
    assert!(!changed, "nothing left to do in this epoch");
}

/// The attachment hook sees every attachment of a decrypted payload.
#[tokio::test]
async fn the_attachment_hook_marks_payload_attachments() {
    let shown = Shown::new();
    let (mgr, key, server) = manager_with_key("r-hook").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    let seen = std::cell::RefCell::new(Vec::new());
    let hook = |a: &mut MessageAttachment, _: &ServerUrl, rid: &str, mid: &str, i: usize| {
        seen.borrow_mut().push((rid.to_owned(), mid.to_owned(), i));
        a.title = Some(format!("marked-{i}"));
    };
    let env = Env::new(&ws, &server, &NoQuotes).with_hooks(Hooks {
        mark_attachment: Some(&hook),
        ..Hooks::default()
    });
    let content = key
        .encrypt_json(
            &serde_json::json!({"msg": "", "attachments": [{"title": "a"}, {"title": "b"}]}),
        )
        .unwrap()
        .to_json();
    let mut m = msg("h1", serde_json::json!({"t": "e2e", "content": content}));
    m.rid = "r-hook".into();
    shown.process(&mut m, &env);
    let titles: Vec<_> = m
        .attachments
        .iter()
        .flatten()
        .map(|a| a.title.clone().unwrap())
        .collect();
    assert_eq!(titles, ["marked-0", "marked-1"]);
    assert_eq!(
        seen.borrow().as_slice(),
        [
            ("r-hook".to_owned(), "h1".to_owned(), 0),
            ("r-hook".to_owned(), "h1".to_owned(), 1)
        ]
    );
}
