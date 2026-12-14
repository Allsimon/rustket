//! Answers read whole (commit 9a): a `method.call` body past 8 MiB is
//! parsed on a blocking thread and one of at most 8 MiB in place, a record
//! read through a root slot (`/me`, an admin's room, a call's info) is
//! streamed past 8 MiB and parsed in place below, and a login answer never
//! puts its token into an error or a log line. Its own test binary: it
//! reads the process-wide count of blocking parses and captures every log
//! line, so its tests run one at a time.

#![allow(clippy::unwrap_used)]

mod common;

use std::fmt::Write as _;
use std::sync::{Mutex, Once};

use common::bodies::{call_info, with_pad};
use common::{Chunks, chunk, serve_stream};
use rocketchat::models::User;
use rocketchat::models::VideoConference;
use rocketchat::models::admin::AdminRoom;
use rocketchat::rest::streamed_parses;
use rocketchat::{Credentials, RestClient, ServerUrl, TlsConfig};
use serde_json::{Value, json};

/// One test at a time.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Bytes a `method.call` body may have and still be parsed in place.
const IN_PLACE: usize = 8 << 20;

async fn serving(body: String) -> RestClient {
    let (port, _) =
        serve_stream(move |_| ("200 OK".into(), Vec::new(), chunk(body.clone()) as Chunks)).await;
    let tls = TlsConfig::new().build().unwrap();
    let url = ServerUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap();
    let c = RestClient::new(url, &tls).unwrap();
    c.set_credentials(Some(Credentials::new("UID123", "SECRET-AUTH-TOKEN")));
    c
}

/// A `method.call` answer of exactly `len` bytes whose `result` is a string.
fn method_body(len: usize) -> (String, String) {
    let make = |n: usize| {
        let result = "x".repeat(n);
        let frame = json!({"msg": "result", "id": "1", "result": result}).to_string();
        (
            json!({"message": frame, "success": true}).to_string(),
            result,
        )
    };
    let short = make(0).0.len();
    let (body, result) = make(len - short);
    assert_eq!(body.len(), len);
    (body, result)
}

/// A `method.call` body past 8 MiB is parsed on a blocking thread, which
/// ends with the call; its result is the frame's.
#[tokio::test]
async fn a_method_body_past_8_mib_parses_on_a_blocking_thread() {
    let _one = SERIAL.lock().await;
    let (body, result) = method_body(IN_PLACE + 1);
    let c = serving(body).await;
    let before = streamed_parses();
    let got = c.method_call_raw("m", json!([]), false).await.unwrap();
    assert_eq!(got, Value::String(result));
    assert_eq!(streamed_parses(), (before.0 + 1, before.1));
    let (body, result) = method_body(9 << 20);
    let got = serving(body)
        .await
        .method_call_raw("m", json!([]), true)
        .await
        .unwrap();
    assert_eq!(got, Value::String(result));
    assert_eq!(streamed_parses(), (before.0 + 2, before.1));
}

/// A `method.call` body of exactly 8 MiB is parsed in place.
#[tokio::test]
async fn a_method_body_of_8_mib_stays_in_place() {
    let _one = SERIAL.lock().await;
    let (body, result) = method_body(IN_PLACE);
    let c = serving(body).await;
    let before = streamed_parses();
    let got = c.method_call_raw("m", json!([]), false).await.unwrap();
    assert_eq!(got, Value::String(result));
    assert_eq!(streamed_parses(), before);
}

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(path).unwrap()
}

/// A client signed in as `uid` of a server that answers every request
/// with `body`.
async fn serving_as(body: String, uid: &str) -> RestClient {
    let c = serving(body).await;
    c.set_credentials(Some(Credentials::new(uid, "SECRET-AUTH-TOKEN")));
    c
}

/// `/me` reads the whole body as one element: the fixtures give the user
/// the whole-body parse gave, and a body past 8 MiB is streamed and gives
/// the same user.
#[tokio::test]
async fn me_reads_through_a_root_slot() {
    let _one = SERIAL.lock().await;
    for name in ["me.json", "me_status_expiry.json"] {
        let body = fixture(name);
        let old: User = serde_json::from_str(&body).unwrap();
        assert_eq!(
            serving(body.clone()).await.me().await.unwrap(),
            old,
            "{name}"
        );
        let big = with_pad(&body, 9 << 20);
        let c = serving(big.clone()).await;
        let (started, _) = streamed_parses();
        let new = c.me().await.unwrap();
        assert!(streamed_parses().0 > started, "{name}");
        assert_eq!(new, serde_json::from_str::<User>(&big).unwrap(), "{name}");
        assert_eq!(new, old, "{name}");
    }
}

/// `rooms.adminRooms.getRoom` and `video-conference.info` read the whole
/// body as one element: as the whole-body parse, in place and streamed.
#[tokio::test]
async fn admin_room_and_videoconf_info_read_through_root_slots() {
    let _one = SERIAL.lock().await;
    let body = fixture("admin/rooms_admin_get_room.json");
    let old: AdminRoom = serde_json::from_str(&body).unwrap();
    let got = serving(body.clone()).await.admin_room("GENERAL").await;
    assert_eq!(got.unwrap(), old);
    let call = call_info(3, true);
    let old_call: VideoConference = serde_json::from_str(&call).unwrap();
    let got = serving_as(call, "me").await.videoconf_info("c1").await;
    assert_eq!(got.unwrap(), old_call);
    for pad in [0, 9 << 20] {
        let room = with_pad(&body, pad);
        let call = with_pad(&call_info(3, true), pad);
        let c = serving(room).await;
        let (started, _) = streamed_parses();
        assert_eq!(c.admin_room("GENERAL").await.unwrap(), old, "{pad}");
        let streamed = streamed_parses().0 > started;
        assert_eq!(streamed, pad > 0, "{pad}");
        let c = serving_as(call, "me").await;
        let (started, _) = streamed_parses();
        assert_eq!(c.videoconf_info("c1").await.unwrap(), old_call, "{pad}");
        let streamed = streamed_parses().0 > started;
        assert_eq!(streamed, pad > 0, "{pad}");
    }
}

/// Every log line of the process, from the first call on.
static LINES: Mutex<String> = Mutex::new(String::new());

struct Capture;
struct Fields<'a>(&'a mut String);

impl tracing::field::Visit for Fields<'_> {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        let _ = write!(self.0, "{}={value:?} ", field.name());
    }
}

impl tracing::Subscriber for Capture {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let mut line = format!(
            "{} {} ",
            event.metadata().level(),
            event.metadata().target()
        );
        event.record(&mut Fields(&mut line));
        line.push('\n');
        LINES.lock().unwrap().push_str(&line);
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

fn capture() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| tracing::subscriber::set_global_default(Capture).unwrap());
}

const TOKEN: &str = "TOKEN-c0ffee-0123456789";

/// A login answer that fails, or whose `me` is refused or invalid, quotes
/// nothing of the token: not in the error's text, not in its `Debug`, not
/// in a log line of this crate.
#[tokio::test]
async fn login_errors_never_quote_the_token() {
    let _one = SERIAL.lock().await;
    capture();
    let data = |d: Value| json!({"status": "success", "data": d}).to_string();
    let failing = [
        data(json!(TOKEN)),
        data(json!([TOKEN])),
        data(json!({"userId": 5, "authToken": TOKEN})),
        data(json!({"userId": TOKEN, "authToken": 7})),
        data(json!({"userId": "U1", "authToken": {"t": TOKEN}})),
        format!(r#"{{"status":"success","data":{{"userId":"U1","authToken":"{TOKEN}"}},}}"#),
        format!(r#"{{"status":"success","data":{{"userId":"U1","authToken":"{TOKEN}"#),
        json!({"status": "error", "message": "no", "data": {"userId": "U1", "authToken": TOKEN}})
            .to_string(),
        data(json!({"userId": "U1", "authToken": TOKEN, "pad": "p".repeat(IN_PLACE)})),
    ];
    let mut texts = String::new();
    for body in failing {
        let c = serving(body.clone()).await;
        let e = c.login_raw(json!({})).await.err().unwrap_or_else(|| {
            panic!("{}", &body[..body.len().min(200)]);
        });
        writeln!(texts, "{e} {e:?}").unwrap();
        assert_eq!(c.user_id().as_deref(), Some("UID123"));
    }
    // Kept: the login works, the bad `me` is left out (and logged).
    for me in [
        json!(TOKEN),
        json!({"_id": TOKEN.repeat(20), "username": "u"}),
        json!({"_id": "U1", "username": "u", "emails": TOKEN, "roles": {"r": TOKEN}}),
    ] {
        let body = data(json!({"userId": "U1", "authToken": TOKEN, "me": me}));
        let got = serving(body).await.login_raw(json!({})).await.unwrap();
        assert_eq!(got.auth_token, TOKEN);
        writeln!(texts, "{got:?}").unwrap();
    }
    assert!(!texts.contains(TOKEN), "{texts}");
    assert!(texts.contains("BodyTooLarge"), "{texts}");
    let lines = LINES.lock().unwrap().clone();
    let ours: Vec<&str> = lines
        .lines()
        .filter(|l| {
            l.split(' ')
                .nth(1)
                .is_some_and(|t| t.starts_with("rocketchat"))
        })
        .collect();
    assert!(!ours.is_empty());
    for l in &ours {
        assert!(!l.contains(TOKEN), "{l}");
    }
}
