//! The access token (test 4).

use std::time::Duration;

use rustket_push_gateway::cache::Known;
use serde_json::json;

use crate::support::*;

async fn setup() -> (Fake, Google, Gw) {
    let up = Fake::start(|_| Action::status(200)).await;
    let google = Google::start().await;
    let gw = start_gateway(Setup {
        upstream: up.url(),
        google: Some(google.fake.url()),
        ..Setup::default()
    })
    .await;
    (up, google, gw)
}

fn req(t: &str) -> Vec<u8> {
    body(t, json!({"title": "t"}))
}

#[tokio::test]
async fn fetched_once_for_many_concurrent_requests() {
    let (_up, google, gw) = setup().await;
    google.set_token_mode(TokenMode::Delay(Duration::from_millis(300), 3600));
    let gw = std::sync::Arc::new(gw);
    let mut tasks = Vec::new();
    for i in 0..30 {
        let t = format!("conc-{i}");
        gw.cache_set(&t, Known::Ours);
        let gw = gw.clone();
        tasks.push(tokio::spawn(async move {
            gw.post("gcm", None, &req(&t)).await.0
        }));
    }
    for t in tasks {
        assert_eq!(t.await.expect("task"), 200);
    }
    assert_eq!(google.token_calls(), 1);
    let sends = google.sends();
    assert_eq!(sends.len(), 30);
    assert!(
        sends
            .iter()
            .all(|(a, _)| a == &format!("Bearer {ACCESS_PREFIX}1"))
    );
}

#[tokio::test]
async fn refreshed_five_minutes_before_its_end() {
    let (_up, google, gw) = setup().await;
    gw.cache_set("ref", Known::Ours);
    assert_eq!(gw.post("gcm", None, &req("ref")).await.0, 200);
    assert_eq!(google.token_calls(), 1);
    gw.clock.advance(3600 - 300 - 1);
    assert_eq!(gw.post("gcm", None, &req("ref")).await.0, 200);
    assert_eq!(google.token_calls(), 1);
    gw.clock.advance(1);
    assert_eq!(gw.post("gcm", None, &req("ref")).await.0, 200);
    assert_eq!(google.token_calls(), 2);
    let (auth, _) = google.sends().pop().expect("sent");
    assert_eq!(auth, format!("Bearer {ACCESS_PREFIX}2"));
}

#[tokio::test]
async fn failed_refresh_answers_503_and_waits_out_the_pause() {
    let (up, google, gw) = setup().await;
    google.set_token_mode(TokenMode::Fail(500));
    gw.cache_set("fail", Known::Ours);
    assert_eq!(gw.post("gcm", None, &req("fail")).await.0, 503);
    assert_eq!(google.token_calls(), 1);
    // within the pause: no new attempt, 503 at once
    gw.clock.advance(4);
    assert_eq!(gw.post("gcm", None, &req("fail")).await.0, 503);
    assert_eq!(google.token_calls(), 1);
    google.set_token_mode(TokenMode::Ok { expires_in: 3600 });
    gw.clock.advance(1);
    assert_eq!(gw.post("gcm", None, &req("fail")).await.0, 200);
    assert_eq!(google.token_calls(), 2);
    assert_eq!(up.count(), 0);
    // an unknown token whose probe gets no access token is relayed, not cached
    google.set_token_mode(TokenMode::Fail(400));
    gw.clock.advance(4000);
    assert_eq!(gw.post("gcm", None, &req("fail-probe")).await.0, 200);
    assert_eq!(up.count(), 1);
    assert_eq!(gw.cache_get("fail-probe"), None);
}

#[tokio::test]
async fn http_401_from_send_drops_the_token() {
    let (_up, google, gw) = setup().await;
    gw.cache_set("drop", Known::Ours);
    google.set_send("drop", Fcm::Raw(401, b"{}".to_vec()));
    assert_eq!(gw.post("gcm", None, &req("drop")).await.0, 503);
    assert_eq!(google.token_calls(), 1);
    google.set_send("drop", Fcm::Ok);
    assert_eq!(gw.post("gcm", None, &req("drop")).await.0, 200);
    assert_eq!(google.token_calls(), 2);
    let (auth, _) = google.sends().pop().expect("sent");
    assert_eq!(auth, format!("Bearer {ACCESS_PREFIX}2"));
}

#[tokio::test]
async fn bad_access_tokens_are_refused() {
    // An access token that is too long or not header-safe counts as a failed refresh.
    for bad in [
        json!("x".repeat(8 * 1024 + 1)),
        json!("has space"),
        json!(""),
        json!(5),
    ] {
        let up = Fake::start(|_| Action::status(200)).await;
        let b = bad.clone();
        let google = Fake::start(move |r| {
            if r.path == "/token" {
                Action::json(200, json!({"access_token": b, "expires_in": 3600}))
            } else {
                Action::status(200)
            }
        })
        .await;
        let gw = start_gateway(Setup {
            upstream: up.url(),
            google: Some(google.url()),
            ..Setup::default()
        })
        .await;
        gw.cache_set("bad", Known::Ours);
        assert_eq!(gw.post("gcm", None, &req("bad")).await.0, 503);
        assert_eq!(google.count_path("messages:send"), 0);
    }
}

#[tokio::test]
async fn jwt_header_claims_and_signature() {
    let (_up, google, gw) = setup().await;
    gw.cache_set("jwt", Known::Ours);
    assert_eq!(gw.post("gcm", None, &req("jwt")).await.0, 200);
    let assertions = google.state.assertions.lock().expect("lock").clone();
    assert_eq!(assertions.len(), 1);
    let (header, claims) = assertions[0].clone().expect("signature verified");
    assert_eq!(
        header,
        json!({"alg": "RS256", "typ": "JWT", "kid": "test-key-id-1"})
    );
    assert_eq!(
        claims,
        json!({
            "iss": "gateway@test-project.iam.gserviceaccount.com",
            "scope": "https://www.googleapis.com/auth/firebase.messaging",
            "aud": format!("{}/token", google.fake.url()),
            "iat": START,
            "exp": START + 3600,
        })
    );
    assert_eq!(*google.state.forms_ok.lock().expect("lock"), vec![true]);
}
