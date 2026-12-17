//! What Firebase receives: the probe and the real send's `data` (test 3).

use serde_json::{Map, Value, json};

use crate::support::*;

async fn setup(content: Option<&'static str>) -> (Fake, Google, Gw) {
    let up = Fake::start(|_| Action::status(200)).await;
    let google = Google::start().await;
    let gw = start_gateway(Setup {
        upstream: up.url(),
        google: Some(google.fake.url()),
        content,
        ..Setup::default()
    })
    .await;
    (up, google, gw)
}

/// The `data` the table in the brief gives for a request's options; `ejson` parsed.
fn expected(options: &Map<String, Value>) -> Map<String, Value> {
    let mut d = Map::new();
    if let Some(p @ Value::Object(_)) = options.get("payload") {
        d.insert("ejson".into(), p.clone());
    }
    for (key, from) in [
        ("title", "title"),
        ("message", "text"),
        ("soundname", "sound"),
        ("userId", "userId"),
    ] {
        if let Some(Value::String(s)) = options.get(from) {
            d.insert(key.into(), json!(s));
        }
    }
    if let Some(g) = options.get("gcm") {
        for k in ["image", "style"] {
            if let Some(Value::String(s)) = g.get(k) {
                d.insert(k.into(), json!(s));
            }
        }
    }
    if let Some(n) = options.get("badge").and_then(|b| b.as_i64()) {
        d.insert("msgcnt".into(), json!(n.to_string()));
    }
    if let Some(n) = options.get("notId").and_then(|b| b.as_i64()) {
        d.insert("notId".into(), json!(n.to_string()));
    }
    d
}

/// The sent `data` with `ejson` parsed back.
fn sent_data(message: &Value) -> Map<String, Value> {
    let mut d = message["message"]["data"]
        .as_object()
        .expect("data")
        .clone();
    for v in d.values() {
        assert!(v.is_string(), "every data value is a string");
    }
    if let Some(Value::String(e)) = d.get("ejson").cloned() {
        d.insert(
            "ejson".into(),
            serde_json::from_str(&e).expect("ejson is JSON"),
        );
    }
    d
}

#[tokio::test]
async fn probe_carries_nothing_and_send_carries_the_table() {
    let (up, google, gw) = setup(None).await;
    for name in GCM_FIXTURES {
        let bytes = fixture(name);
        let req: Value = serde_json::from_slice(&bytes).expect("fixture json");
        let token = req["token"].as_str().expect("token").to_string();
        // each fixture once as an unknown token
        gw.gateway.cache().remove(&{
            use sha2::Digest;
            sha2::Sha256::digest(token.as_bytes()).into()
        });
        let before = google.probes().len();
        let (status, _) = gw.post("gcm", Some("Bearer "), &bytes).await;
        assert_eq!(status, 200, "{name}");
        let probe = google.probes()[before].clone();
        assert_eq!(
            probe,
            json!({"validate_only": true, "message": {"token": token, "data": {"probe": "1"}}}),
            "{name}"
        );
        let (auth, sent) = google.sends().pop().expect("sent");
        assert!(auth.starts_with(&format!("Bearer {ACCESS_PREFIX}")));
        assert_eq!(sent["message"]["token"], json!(token));
        assert_eq!(sent["message"]["android"], json!({"priority": "HIGH"}));
        assert!(sent["message"].get("notification").is_none(), "data only");
        assert_eq!(sent.get("validate_only"), None);
        let options = req["options"].as_object().expect("options");
        assert_eq!(sent_data(&sent), expected(options), "{name}");
    }
    assert_eq!(up.count(), 0);
}

#[tokio::test]
async fn dm_fixture_data_in_full() {
    let (_up, google, gw) = setup(None).await;
    gw.post("gcm", Some("Bearer "), &fixture("dm.gcm.json"))
        .await;
    let (_, sent) = google.sends().pop().expect("sent");
    let want = json!({
        "ejson": {"host": "http://localhost:3000/", "messageId": "TcsF38LQmn8XfxFb3",
            "notificationType": "message", "rid": "6b2384409b4ba379bc1b8ee1",
            "sender": {"_id": "Er3h8XYKahaopbSA7", "username": "alice", "name": "Alice"},
            "senderName": "alice", "type": "d", "name": null, "messageType": null, "tmid": null},
        "title": "alice",
        "message": "pushcap 4820a39b: a direct message from alice",
        "userId": "ZBxY7mDCGCPyHFwzp",
        "image": "http://localhost:3000/images/logo/android-chrome-192x192.png",
        "style": "inbox",
        "msgcnt": "1",
        "soundname": "default",
        "notId": "-1436853303"
    });
    assert_eq!(Value::Object(sent_data(&sent)), want);
}

fn short_ejson(host: &str, id: &str) -> Value {
    json!({"host": host, "messageId": id, "notificationType": "message-id-only"})
}

#[tokio::test]
async fn id_only_content_sends_the_short_form() {
    let (_up, google, gw) = setup(Some("id-only")).await;
    gw.post("gcm", Some("Bearer "), &fixture("thread.gcm.json"))
        .await;
    let (_, sent) = google.sends().pop().expect("sent");
    let want = json!({
        "ejson": short_ejson("http://localhost:3000/", "LBC63m6jYu3Lmev4t"),
        "userId": "ZBxY7mDCGCPyHFwzp",
        "image": "http://localhost:3000/images/logo/android-chrome-192x192.png",
        "style": "inbox",
        "msgcnt": "1",
        "soundname": "default",
        "notId": "-2076431714"
    });
    assert_eq!(Value::Object(sent_data(&sent)), want);
    // the test push: only its title
    gw.post("gcm", Some("Bearer "), &fixture("test-push.gcm.json"))
        .await;
    let (_, sent) = google.sends().pop().expect("sent");
    assert_eq!(
        Value::Object(sent_data(&sent)),
        json!({"title": "@pushcap-4820a39b"})
    );
}

#[tokio::test]
async fn size_rule_through_the_gateway() {
    let (_up, google, gw) = setup(None).await;
    let payload = json!({"host": "h/", "messageId": "m"});
    let ejson_len = 5 + payload.to_string().len();
    // exactly 3072 bytes: full form
    let text = "a".repeat(3072 - ejson_len - "message".len());
    let t = "size-at";
    gw.post(
        "gcm",
        None,
        &body(t, json!({"payload": payload, "text": text})),
    )
    .await;
    let (_, sent) = google.sends().pop().expect("sent");
    assert_eq!(sent_data(&sent).get("message"), Some(&json!(text)));
    // one over: short form
    let text = format!("{text}a");
    gw.post(
        "gcm",
        None,
        &body("size-over", json!({"payload": payload, "text": text})),
    )
    .await;
    let (_, sent) = google.sends().pop().expect("sent");
    assert_eq!(
        Value::Object(sent_data(&sent)),
        json!({"ejson": short_ejson("h/", "m")})
    );
    // a 60 KiB text (the body limit is 64 KiB)
    let text = "x".repeat(60 * 1024);
    let (s, _) = gw
        .post(
            "gcm",
            None,
            &body(
                "size-60k",
                json!({"payload": payload, "text": text, "title": "T", "badge": 4}),
            ),
        )
        .await;
    assert_eq!(s, 200);
    let (_, sent) = google.sends().pop().expect("sent");
    assert_eq!(
        Value::Object(sent_data(&sent)),
        json!({"ejson": short_ejson("h/", "m"), "msgcnt": "4"})
    );
    // a payload that alone is too large
    let big = json!({"host": "h/", "messageId": "m", "rid": "r".repeat(4000)});
    let (s, _) = gw
        .post(
            "gcm",
            None,
            &body("size-payload", json!({"payload": big, "title": "T"})),
        )
        .await;
    assert_eq!(s, 200);
    let (_, sent) = google.sends().pop().expect("sent");
    assert_eq!(
        Value::Object(sent_data(&sent)),
        json!({"ejson": short_ejson("h/", "m")})
    );
    // a test push whose title is long: cut to 256 bytes
    let title = "é".repeat(2000);
    gw.post("gcm", None, &body("size-title", json!({"title": title})))
        .await;
    let (_, sent) = google.sends().pop().expect("sent");
    assert_eq!(
        Value::Object(sent_data(&sent)),
        json!({"title": "é".repeat(128)})
    );
}

#[tokio::test]
async fn wrong_types_are_skipped_not_refused() {
    let (_up, google, gw) = setup(None).await;
    let options = json!({
        "title": 1, "text": null, "payload": [1], "badge": "2", "sound": {"x": 1},
        "notId": true, "gcm": {"image": 5, "style": ["inbox"]}
    });
    let (s, _) = gw.post("gcm", None, &body("types", options)).await;
    assert_eq!(s, 200);
    let (_, sent) = google.sends().pop().expect("sent");
    assert_eq!(Value::Object(sent_data(&sent)), json!({}));
}

/// The reviewer's case: Rocket.Chat cut a text after 236 characters, in the middle of
/// an emoji's surrogate pair.
fn lone_body(token: &str) -> Vec<u8> {
    format!(
        r##"{{"token":"{token}","options":{{"title":"#r\ud83d...","text":"{}\ud83d...","payload":{{"host":"h/","messageId":"m","sender":{{"name":"\udc00x"}}}},"badge":1}}}}"##,
        "x".repeat(236)
    )
    .into_bytes()
}

#[tokio::test]
async fn lone_surrogates_reach_firebase_as_replacement_characters() {
    let (up, google, gw) = setup(None).await;
    let (s, _) = gw.post("gcm", None, &lone_body("lone-ours")).await;
    assert_eq!(s, 200);
    let (_, sent) = google.sends().pop().expect("sent");
    let data = sent_data(&sent);
    assert_eq!(data.get("title"), Some(&json!("#r\u{fffd}...")));
    assert_eq!(
        data.get("message"),
        Some(&json!(format!("{}\u{fffd}...", "x".repeat(236))))
    );
    assert_eq!(data["ejson"]["sender"]["name"], "\u{fffd}x");
    assert_eq!(up.count(), 0);
    // a token cached ours is sent the same way
    gw.cache_set("lone-cached", rustket_push_gateway::cache::Known::Ours);
    assert_eq!(gw.post("gcm", None, &lone_body("lone-cached")).await.0, 200);
    assert_eq!(google.sends_for("lone-cached"), 1);
}

#[tokio::test]
async fn lone_surrogates_are_relayed_as_received() {
    let (up, google, gw) = setup(None).await;
    // probed not ours, then relayed
    google.set_probe("lone-foreign", Fcm::Code(403, "SENDER_ID_MISMATCH"));
    let b = lone_body("lone-foreign");
    assert_eq!(gw.post("gcm", Some("Bearer "), &b).await.0, 200);
    // cached not ours
    assert_eq!(gw.post("gcm", Some("Bearer "), &b).await.0, 200);
    let apn = lone_body("lone-apn");
    assert_eq!(gw.post("apn", Some("Bearer "), &apn).await.0, 200);
    let recs = up.records();
    assert_eq!(recs.len(), 3);
    assert_eq!(recs[0].body, b);
    assert_eq!(recs[1].body, b);
    assert_eq!(recs[2].body, apn);
    assert_eq!(google.sends().len(), 0);
}
