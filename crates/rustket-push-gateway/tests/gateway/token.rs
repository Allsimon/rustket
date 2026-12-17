//! The access token (test 4).

use std::sync::Arc;
use std::time::Duration;

use rustket_push_gateway::Config;
use rustket_push_gateway::cache::Known;
use rustket_push_gateway::clock::ManualClock;
use rustket_push_gateway::oauth::{AccessTokens, Signer, TokenFailure};
use serde_json::json;
use tokio::time::Instant;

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

fn tokens_for(google: &Google) -> (AccessTokens, std::path::PathBuf) {
    tokens_bounded(google, Duration::from_secs(5))
}

fn tokens_bounded(google: &Google, bound: Duration) -> (AccessTokens, std::path::PathBuf) {
    let dir = temp_dir();
    let sa = dir.join("sa.json");
    std::fs::write(&sa, service_account_json(PROJECT)).expect("write sa");
    let g = google.fake.url();
    let text = format!(
        "listen = \"127.0.0.1:0\"\npath_secret = \"{SECRET}\"\n[fcm]\nservice_account = {}\ntoken_url = \"{g}/token\"\napi_base = \"{g}\"\n",
        json!(sa.to_str().expect("utf8"))
    );
    let mut config = Config::from_toml(&text).expect("config");
    let fcm = config.fcm.take().expect("fcm");
    let http = rustket_push_gateway::net::client(Duration::from_secs(3)).expect("client");
    let tokens = AccessTokens::new(
        Signer::new(&fcm.account),
        fcm.token_url.clone(),
        http,
        Arc::new(ManualClock::new(START)),
        bound,
    );
    (tokens, dir)
}

#[tokio::test]
async fn a_refresh_outlives_the_request_that_started_it() {
    for cancel in [false, true] {
        let google = Google::start().await;
        google.set_token_mode(TokenMode::Delay(Duration::from_millis(600), 3600));
        let (tokens, dir) = tokens_for(&google);
        if cancel {
            // the first caller is dropped (its connection went away)
            let first = tokio::time::timeout(
                Duration::from_millis(150),
                tokens.get(Instant::now() + WAIT, Duration::ZERO),
            )
            .await;
            assert!(first.is_err());
        } else {
            // the first caller reaches its deadline
            let first = tokens
                .get(Instant::now() + Duration::from_millis(150), Duration::ZERO)
                .await;
            assert_eq!(first.err(), Some(TokenFailure::Deadline));
        }
        let second = tokens
            .get(Instant::now() + WAIT, Duration::ZERO)
            .await
            .expect("the same refresh's token");
        assert_eq!(&*second, format!("{ACCESS_PREFIX}1"));
        assert_eq!(google.token_calls(), 1, "cancel {cancel}");
        std::fs::remove_dir_all(dir).ok();
    }
}

#[tokio::test]
async fn no_time_left_starts_no_refresh() {
    let google = Google::start().await;
    let (tokens, dir) = tokens_for(&google);
    let r = tokens
        .get(
            Instant::now() + Duration::from_millis(100),
            Duration::from_millis(500),
        )
        .await;
    assert_eq!(r.err(), Some(TokenFailure::Deadline));
    // a window in which no refresh may reach Google
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(google.token_calls(), 0);
    std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn a_clock_set_back_after_a_failure_does_not_extend_the_pause() {
    let (_up, google, gw) = setup().await;
    google.set_token_mode(TokenMode::Fail(500));
    gw.cache_set("back", Known::Ours);
    assert_eq!(gw.post("gcm", None, &req("back")).await.0, 503);
    google.set_token_mode(TokenMode::Ok { expires_in: 3600 });
    // the wall clock goes back an hour while five seconds pass
    gw.clock.set_wall(START - 3600);
    gw.clock.advance(5);
    assert_eq!(gw.post("gcm", None, &req("back")).await.0, 200);
    assert_eq!(google.token_calls(), 2);
    // and the token's lifetime does not follow the wall clock either
    gw.clock.set_wall(START + 100_000);
    assert_eq!(gw.post("gcm", None, &req("back")).await.0, 200);
    assert_eq!(google.token_calls(), 2);
}

#[tokio::test]
async fn a_short_lifetime_still_serves_several_requests() {
    let (_up, google, gw) = setup().await;
    google.set_token_mode(TokenMode::Ok { expires_in: 120 });
    gw.cache_set("short", Known::Ours);
    for _ in 0..5 {
        assert_eq!(gw.post("gcm", None, &req("short")).await.0, 200);
    }
    assert_eq!(google.token_calls(), 1);
    // used until half its lifetime is left
    gw.clock.advance(59);
    assert_eq!(gw.post("gcm", None, &req("short")).await.0, 200);
    assert_eq!(google.token_calls(), 1);
    gw.clock.advance(1);
    assert_eq!(gw.post("gcm", None, &req("short")).await.0, 200);
    assert_eq!(google.token_calls(), 2);
}

#[tokio::test]
async fn token_answers_that_cannot_be_read_are_failures() {
    let (_up, google, gw) = setup().await;
    gw.cache_set("unread", Known::Ours);
    let mut big = json!({"access_token": "ya29.big", "expires_in": 3600, "pad": ""}).to_string();
    big.insert_str(big.len() - 2, &"p".repeat(64 * 1024));
    for answer in [
        big.into_bytes(),
        br#"{"access_token":"ya29.nolife","token_type":"Bearer"}"#.to_vec(),
        br#"{"access_token":"ya29.strlife","expires_in":"3600"}"#.to_vec(),
        br#"{"access_token":"ya29.neg","expires_in":-1}"#.to_vec(),
    ] {
        google.set_token_mode(TokenMode::Raw(200, answer));
        assert_eq!(gw.post("gcm", None, &req("unread")).await.0, 503);
        gw.clock.advance(10);
    }
    assert_eq!(google.state.sends.lock().expect("lock").len(), 0);
}

#[tokio::test]
async fn a_refresh_ends_at_its_own_bound() {
    let google = Google::start().await;
    google.set_token_mode(TokenMode::Delay(Duration::from_secs(5), 3600));
    let (tokens, dir) = tokens_bounded(&google, Duration::from_millis(300));
    // the caller would wait 450 ms; the refresh gives up at 300 ms and says why
    let r = tokens
        .get(Instant::now() + Duration::from_millis(450), Duration::ZERO)
        .await;
    assert_eq!(r.err(), Some(TokenFailure::Timeout));
    std::fs::remove_dir_all(dir).ok();
}
