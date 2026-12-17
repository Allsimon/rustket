//! Relay-only mode and upstream failures (tests 1 and 6).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustket_push_gateway::Limits;

use crate::support::*;

const ALLOWED_UPSTREAM_HEADERS: [&str; 5] = [
    "host",
    "content-type",
    "content-length",
    "authorization",
    "accept",
];

#[tokio::test]
async fn fixtures_are_relayed_byte_for_byte() {
    let up = Fake::start(|_| Action::status(200)).await;
    let gw = start_gateway(Setup {
        upstream: up.url(),
        ..Setup::default()
    })
    .await;
    let mut n = 0;
    for (service, names) in [("gcm", &GCM_FIXTURES[..]), ("apn", &APN_FIXTURES[..])] {
        for name in names {
            let body = fixture(name);
            for auth in [Some("Bearer "), Some("Bearer abc.def"), None] {
                let (status, _) = gw.post(service, auth, &body).await;
                assert_eq!(status, 200, "{name}");
                n += 1;
                let rec = up.records().pop().expect("recorded");
                assert_eq!(rec.method, "POST");
                assert_eq!(rec.path, format!("/push/{service}/send"));
                assert_eq!(rec.body, body, "{name}: exact bytes");
                assert_eq!(rec.header("content-type"), Some(&b"application/json"[..]));
                assert_eq!(
                    rec.header("authorization"),
                    auth.map(str::as_bytes),
                    "{name}"
                );
                for (h, v) in &rec.headers {
                    assert!(
                        ALLOWED_UPSTREAM_HEADERS.contains(&h.as_str()),
                        "forwarded {h}"
                    );
                    assert!(!String::from_utf8_lossy(v).contains("marker"), "{h}");
                }
                assert_eq!(rec.header("accept"), Some(&b"*/*"[..]));
            }
        }
    }
    assert_eq!(up.count(), n);
}

#[tokio::test]
async fn upstream_answers_come_back() {
    let wanted: Arc<Mutex<(u16, Vec<u8>)>> = Arc::new(Mutex::new((200, vec![])));
    let w = wanted.clone();
    let up = Fake::start(move |_| {
        let (s, b) = w.lock().expect("lock").clone();
        Action::Reply {
            status: s,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: b,
        }
    })
    .await;
    let gw = start_gateway(Setup {
        upstream: up.url(),
        ..Setup::default()
    })
    .await;
    let body = fixture("dm.gcm.json");
    for status in [200, 406, 422, 401, 500] {
        let text = format!("{{\"error\":\"status {status}\"}}").into_bytes();
        *wanted.lock().expect("lock") = (status, text.clone());
        let (got, got_body) = gw.post("gcm", Some("Bearer "), &body).await;
        assert_eq!((got, got_body), (status, text));
    }
    // a body over 4 KiB is cut to 4 KiB
    let big: Vec<u8> = (0..10_000u32).map(|i| b'a' + (i % 26) as u8).collect();
    *wanted.lock().expect("lock") = (500, big.clone());
    let (got, got_body) = gw
        .post("apn", Some("Bearer "), &fixture("dm.apn.json"))
        .await;
    assert_eq!(got, 500);
    assert_eq!(got_body, big[..4096].to_vec());
    // a huge body: still cut, and the gateway does not wait for all of it
    *wanted.lock().expect("lock") = (200, vec![b'z'; 8 * 1024 * 1024]);
    let (got, got_body) = gw.post("gcm", None, &body).await;
    assert_eq!(got, 200);
    assert_eq!(got_body.len(), 4096);
}

#[tokio::test]
async fn upstream_unreachable_is_502() {
    let gw = start_gateway(Setup {
        upstream: format!("http://{}", closed_addr().await),
        ..Setup::default()
    })
    .await;
    let (s, b) = gw
        .post("gcm", Some("Bearer "), &fixture("dm.gcm.json"))
        .await;
    assert_eq!((s, b.len()), (502, 0));
}

#[tokio::test]
async fn upstream_closing_or_not_http_is_502() {
    for action in [0, 1] {
        let up = Fake::start(move |_| {
            if action == 0 {
                Action::Close
            } else {
                Action::Garbage
            }
        })
        .await;
        let gw = start_gateway(Setup {
            upstream: up.url(),
            ..Setup::default()
        })
        .await;
        let (s, _) = gw
            .post("apn", Some("Bearer "), &fixture("dm.apn.json"))
            .await;
        assert_eq!(s, 502);
    }
}

#[tokio::test]
async fn upstream_hanging_past_the_timeout_is_502() {
    let (_open, gate) = tokio::sync::watch::channel(false);
    let up = Fake::start(move |_| Action::Hang(gate.clone())).await;
    let limits = Limits {
        upstream_timeout: Duration::from_millis(300),
        ..Limits::default()
    };
    let gw = start_gateway(Setup {
        upstream: up.url(),
        limits: Some(limits),
        ..Setup::default()
    })
    .await;
    let started = std::time::Instant::now();
    let (s, _) = gw
        .post("gcm", Some("Bearer "), &fixture("dm.gcm.json"))
        .await;
    assert_eq!(s, 502);
    assert!(started.elapsed() < WAIT);
}

#[tokio::test]
async fn redirect_is_not_followed() {
    let up = Fake::start(|r| {
        if r.path.starts_with("/push/") {
            Action::Reply {
                status: 302,
                headers: vec![("Location".into(), "/elsewhere".into())],
                body: b"moved".to_vec(),
            }
        } else {
            Action::status(200)
        }
    })
    .await;
    let gw = start_gateway(Setup {
        upstream: up.url(),
        ..Setup::default()
    })
    .await;
    let (s, b) = gw
        .post("gcm", Some("Bearer "), &fixture("dm.gcm.json"))
        .await;
    assert_eq!((s, b), (302, b"moved".to_vec()));
    assert_eq!(up.count(), 1);
}
