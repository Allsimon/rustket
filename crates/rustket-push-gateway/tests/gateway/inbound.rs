//! Inbound routes and bounds (test 5).

use std::sync::Arc;
use std::time::Duration;

use rustket_push_gateway::Limits;
use rustket_push_gateway::limits::{MAX_BODY_BYTES, MAX_IN_WORK};
use serde_json::json;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;

use crate::support::*;

async fn setup(limits: Option<Limits>) -> (Fake, Google, Gw) {
    let up = Fake::start(|_| Action::status(200)).await;
    let google = Google::start().await;
    let gw = start_gateway(Setup {
        upstream: up.url(),
        google: Some(google.fake.url()),
        limits,
        ..Setup::default()
    })
    .await;
    (up, google, gw)
}

#[tokio::test]
async fn unknown_paths_are_404_and_send_nothing() {
    let (up, google, gw) = setup(None).await;
    let body = fixture("dm.gcm.json");
    let upper = SECRET.to_ascii_uppercase();
    let lower = SECRET.to_ascii_lowercase();
    let paths = vec![
        "/k/wrong-secret-0123456789abcdefghijklmn/push/gcm/send".to_string(),
        format!("/k/{upper}/push/gcm/send"),
        format!("/k/{lower}/push/gcm/send"),
        format!("/k/{SECRET}x/push/gcm/send"),
        format!("/k/{}/push/gcm/send", &SECRET[..SECRET.len() - 1]),
        format!("/k/{SECRET}/push/gcm/send/extra"),
        format!("/k/{SECRET}/push/gcm/send/"),
        format!("/k/{SECRET}/extra/push/gcm/send"),
        format!("/k/{SECRET}/push/fcm/send"),
        format!("/k/{SECRET}/push/gcm/send?x=1"),
        format!("/k/{SECRET}"),
        format!("/k/{SECRET}/"),
        format!("/{SECRET}/push/gcm/send"),
        "/push/gcm/send".to_string(),
        "/".to_string(),
        "/healthz/x".to_string(),
    ];
    for p in &paths {
        let (s, b) = post_raw(gw.addr, p, Some(b"Bearer "), &body).await;
        assert_eq!((s, b.len()), (404, 0), "{p}");
        let get = format!("GET {p} HTTP/1.1\r\nHost: x\r\n\r\n");
        assert_eq!(raw(gw.addr, get.as_bytes()).await.0, 404, "GET {p}");
    }
    assert_eq!(up.count() + google.fake.count(), 0);
}

#[tokio::test]
async fn methods_and_health() {
    let (up, _google, gw) = setup(None).await;
    let (s, b) = raw(gw.addr, b"GET /healthz HTTP/1.1\r\nHost: x\r\n\r\n").await;
    assert_eq!((s, b), (200, b"ok".to_vec()));
    assert_eq!(
        raw(
            gw.addr,
            b"POST /healthz HTTP/1.1\r\nContent-Length: 0\r\n\r\n"
        )
        .await
        .0,
        405
    );
    for m in ["GET", "PUT", "DELETE", "HEAD"] {
        let r = format!("{m} {} HTTP/1.1\r\nHost: x\r\n\r\n", push_path("gcm"));
        assert_eq!(raw(gw.addr, r.as_bytes()).await.0, 405, "{m}");
    }
    assert_eq!(up.count(), 0);
}

#[tokio::test]
async fn body_over_the_limit_is_413_without_reading_it() {
    let (up, _google, gw) = setup(None).await;
    let mut s = TcpStream::connect(gw.addr).await.expect("connect");
    let head = format!(
        "POST {} HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
        push_path("gcm"),
        MAX_BODY_BYTES + 1
    );
    s.write_all(head.as_bytes()).await.expect("head");
    s.write_all(&[b'{'; 1000]).await.expect("part");
    // The rest is never sent; the answer comes anyway.
    let (status, _) = read_answer(&mut s).await;
    assert_eq!(status, 413);
    // exactly the limit is read
    let mut big = br#"{"token":"t","options":{"x":""#.to_vec();
    let tail = br#""}}"#;
    big.resize(MAX_BODY_BYTES - tail.len(), b'a');
    big.extend_from_slice(tail);
    assert_eq!(gw.post("apn", None, &big).await.0, 200);
    assert_eq!(up.count(), 1);
}

#[tokio::test]
async fn slow_body_times_out() {
    let limits = Limits {
        body_read_timeout: Duration::from_millis(300),
        ..Limits::default()
    };
    let (up, _google, gw) = setup(Some(limits)).await;
    let mut s = TcpStream::connect(gw.addr).await.expect("connect");
    let head = format!(
        "POST {} HTTP/1.1\r\nContent-Length: 100\r\n\r\n{{\"tok",
        push_path("gcm")
    );
    s.write_all(head.as_bytes()).await.expect("head");
    let (status, _) = read_answer(&mut s).await;
    assert_eq!(status, 408);
    assert_eq!(up.count(), 0);
}

#[tokio::test]
async fn slow_head_is_closed() {
    let limits = Limits {
        head_read_timeout: Duration::from_millis(300),
        ..Limits::default()
    };
    let (_up, _google, gw) = setup(Some(limits)).await;
    let mut s = TcpStream::connect(gw.addr).await.expect("connect");
    s.write_all(b"POST /k/").await.expect("part");
    let (status, _) = read_answer(&mut s).await;
    assert_eq!(status, 0, "closed without an answer");
}

#[tokio::test]
async fn head_bounds_and_framing() {
    let (up, _google, gw) = setup(None).await;
    let mut big = format!("POST {} HTTP/1.1\r\nX: ", push_path("gcm")).into_bytes();
    big.extend(std::iter::repeat_n(b'a', 20_000));
    big.extend_from_slice(b"\r\n\r\n");
    assert_eq!(raw(gw.addr, &big).await.0, 431);
    let chunked = format!(
        "POST {} HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{{}}\r\n0\r\n\r\n",
        push_path("gcm")
    );
    assert_eq!(raw(gw.addr, chunked.as_bytes()).await.0, 411);
    let no_length = format!("POST {} HTTP/1.1\r\n\r\n", push_path("gcm"));
    assert_eq!(raw(gw.addr, no_length.as_bytes()).await.0, 411);
    assert_eq!(raw(gw.addr, b"NOT HTTP AT ALL\r\n\r\n").await.0, 400);
    assert_eq!(up.count(), 0);
}

#[tokio::test]
async fn bad_bodies_are_422() {
    let (up, google, gw) = setup(None).await;
    let bodies: Vec<Vec<u8>> = vec![
        b"not json".to_vec(),
        b"".to_vec(),
        br#"{"options":{}}"#.to_vec(),
        br#"{"token":"","options":{}}"#.to_vec(),
        body(&"t".repeat(5000), json!({})),
        br#"{"token":"t","options":"x"}"#.to_vec(),
        br#"{"token":"t","options":null}"#.to_vec(),
        br#"{"token":"t"}"#.to_vec(),
        br#"["t"]"#.to_vec(),
    ];
    for b in &bodies {
        for service in ["gcm", "apn"] {
            assert_eq!(
                gw.post(service, None, b).await.0,
                422,
                "{}",
                String::from_utf8_lossy(b)
            );
        }
    }
    assert_eq!(up.count() + google.fake.count(), 0);
    // unknown fields anywhere are fine
    let b = br#"{"token":"t","options":{"new":1},"extra":[1]}"#;
    assert_eq!(gw.post("apn", None, b).await.0, 200);
}

#[tokio::test]
async fn foreign_workspace_is_401() {
    let up = Fake::start(|_| Action::status(200)).await;
    let google = Google::start().await;
    let gw = start_gateway(Setup {
        upstream: up.url(),
        google: Some(google.fake.url()),
        workspaces: Some(vec!["670e0291-7a41-4da6-89cd-fd31cc837a12".into()]),
        ..Setup::default()
    })
    .await;
    assert_eq!(
        gw.post("gcm", Some("Bearer "), &fixture("dm.gcm.json"))
            .await
            .0,
        200
    );
    assert_eq!(
        gw.post("apn", Some("Bearer "), &fixture("dm.apn.json"))
            .await
            .0,
        200
    );
    let calls = up.count() + google.fake.count();
    for opts in [
        json!({"uniqueId": "other"}),
        json!({}),
        json!({"uniqueId": 5}),
    ] {
        for service in ["gcm", "apn"] {
            let (s, b) = gw
                .post(service, Some("Bearer "), &body("w-t", opts.clone()))
                .await;
            assert_eq!((s, b.len()), (401, 0));
        }
    }
    assert_eq!(up.count() + google.fake.count(), calls);
}

#[tokio::test]
async fn the_257th_request_is_503_at_once() {
    let (open, gate) = tokio::sync::watch::channel(false);
    let up = Fake::start(move |_| Action::Hang(gate.clone())).await;
    let gw = Arc::new(
        start_gateway(Setup {
            upstream: up.url(),
            ..Setup::default()
        })
        .await,
    );
    let body = Arc::new(fixture("dm.apn.json"));
    let mut tasks = Vec::new();
    for _ in 0..MAX_IN_WORK {
        let (gw, body) = (gw.clone(), body.clone());
        tasks.push(tokio::spawn(
            async move { gw.post("apn", None, &body).await.0 },
        ));
    }
    up.wait_count(MAX_IN_WORK).await;
    // the 257th: 503 without its body being read
    let mut s = TcpStream::connect(gw.addr).await.expect("connect");
    let head = format!(
        "POST {} HTTP/1.1\r\nContent-Length: 1000\r\n\r\n",
        push_path("apn")
    );
    s.write_all(head.as_bytes()).await.expect("head");
    let (status, _) = read_answer(&mut s).await;
    assert_eq!(status, 503);
    // health is not counted
    assert_eq!(raw(gw.addr, b"GET /healthz HTTP/1.1\r\n\r\n").await.0, 200);
    open.send(true).expect("open");
    for t in tasks {
        assert_eq!(t.await.expect("task"), 200);
    }
    assert_eq!(up.count(), MAX_IN_WORK);
    // and the slots are free again
    assert_eq!(gw.post("apn", None, &body).await.0, 200);
}

#[tokio::test]
async fn whole_handling_is_bounded() {
    let (_open, gate) = tokio::sync::watch::channel(false);
    let up = Fake::start(move |_| Action::Hang(gate.clone())).await;
    let limits = Limits {
        handling_timeout: Duration::from_millis(300),
        ..Limits::default()
    };
    let gw = start_gateway(Setup {
        upstream: up.url(),
        limits: Some(limits),
        ..Setup::default()
    })
    .await;
    assert_eq!(gw.post("gcm", None, &fixture("dm.gcm.json")).await.0, 503);
}

#[tokio::test]
async fn expect_continue_is_answered() {
    let (up, _google, gw) = setup(None).await;
    let b = fixture("dm.apn.json");
    let mut s = TcpStream::connect(gw.addr).await.expect("connect");
    let head = format!(
        "POST {} HTTP/1.1\r\nExpect: 100-continue\r\nContent-Length: {}\r\n\r\n",
        push_path("apn"),
        b.len()
    );
    s.write_all(head.as_bytes()).await.expect("head");
    let mut first = [0u8; 25];
    tokio::io::AsyncReadExt::read_exact(&mut s, &mut first)
        .await
        .expect("100");
    assert_eq!(&first, b"HTTP/1.1 100 Continue\r\n\r\n");
    s.write_all(&b).await.expect("body");
    assert_eq!(read_answer(&mut s).await.0, 200);
    assert_eq!(up.records()[0].body, b);
}

#[tokio::test]
async fn stop_lets_requests_in_flight_end() {
    let (open, gate) = tokio::sync::watch::channel(false);
    let up = Fake::start(move |_| Action::Hang(gate.clone())).await;
    let gw = start_gateway(Setup {
        upstream: up.url(),
        ..Setup::default()
    })
    .await;
    let addr = gw.addr;
    let b = fixture("dm.apn.json");
    let pending = tokio::spawn(async move { post_raw(addr, &push_path("apn"), None, &b).await.0 });
    up.wait_count(1).await;
    let stopping = tokio::spawn(gw.stop());
    // no new connections once stopping: wait until connecting fails
    let deadline = tokio::time::Instant::now() + WAIT;
    while TcpStream::connect(addr).await.is_ok() {
        assert!(tokio::time::Instant::now() < deadline, "still accepting");
        tokio::task::yield_now().await;
    }
    open.send(true).expect("open");
    assert_eq!(pending.await.expect("task"), 200);
    tokio::time::timeout(WAIT, stopping)
        .await
        .expect("stopped")
        .expect("task");
}
