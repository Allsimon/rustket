//! The Firebase message (data only) and the `messages:send` call.

use std::io::Write;
use std::sync::Arc;

use serde_json::{Map, Value, json};

use crate::config::Content;
use crate::decision::{FailKind, SendOutcome};
use crate::limits::{
    MAX_DATA_BYTES, MAX_GOOGLE_BODY, MAX_SHORT_HOST, MAX_SHORT_MESSAGE_ID, MAX_SHORT_TITLE,
};
use crate::net::read_capped;
use crate::oauth::AccessTokens;

/// The `data` map of a message, in the order the keys were added.
pub type Data = Vec<(&'static str, String)>;

/// The data could not be made to fit even in its short form.
#[derive(Debug, PartialEq, Eq)]
pub struct TooLarge;

/// Builds the `data` map from a request's `options` (keys as Rocket.Chat's own
/// Firebase sender uses them). Lengths are tested before anything is copied or
/// serialised.
pub fn build_data(options: &Map<String, Value>, content: Content) -> Result<Data, TooLarge> {
    if content == Content::Full
        && let Some(d) = full_form(options)
    {
        return Ok(d);
    }
    short_form(options)
}

struct Budget {
    data: Data,
    used: usize,
}

impl Budget {
    fn new() -> Self {
        Self {
            data: Vec::new(),
            used: 0,
        }
    }

    fn room(&self, key: &str) -> usize {
        MAX_DATA_BYTES.saturating_sub(self.used + key.len())
    }

    /// Adds the entry if it fits; `false` otherwise.
    fn add(&mut self, key: &'static str, value: &str) -> bool {
        if value.len() > self.room(key) || self.used + key.len() > MAX_DATA_BYTES {
            return false;
        }
        self.used += key.len() + value.len();
        self.data.push((key, value.to_string()));
        true
    }

    /// Adds `value` serialised, if its serialisation fits.
    fn add_json(&mut self, key: &'static str, value: &Value) -> bool {
        if self.used + key.len() > MAX_DATA_BYTES {
            return false;
        }
        match serialize_bounded(value, self.room(key)) {
            Some(s) => {
                self.used += key.len() + s.len();
                self.data.push((key, s));
                true
            }
            None => false,
        }
    }
}

fn non_empty_str(v: Option<&Value>) -> Option<&str> {
    match v {
        Some(Value::String(s)) if !s.is_empty() => Some(s),
        _ => None,
    }
}

/// A number with an integer value other than 0, in decimal.
fn non_zero_int(v: Option<&Value>) -> Option<String> {
    let n = match v {
        Some(Value::Number(n)) => n,
        _ => return None,
    };
    if let Some(i) = n.as_i64() {
        (i != 0).then(|| i.to_string())
    } else if let Some(u) = n.as_u64() {
        (u != 0).then(|| u.to_string())
    } else {
        let f = n.as_f64()?;
        (f.is_finite() && f.fract() == 0.0 && f != 0.0 && f.abs() < 9.0e15)
            .then(|| format!("{f:.0}"))
    }
}

/// The optional keys after `title` and `message`, in table order.
fn tail_entries(options: &Map<String, Value>) -> Vec<(&'static str, String)> {
    let gcm = options.get("gcm").and_then(|g| g.as_object());
    let mut out = Vec::new();
    // These are short or bounded by the caller's budget; each is length-tested in `add`.
    let image = gcm.and_then(|g| non_empty_str(g.get("image")));
    let style = gcm.and_then(|g| non_empty_str(g.get("style")));
    if let Some(s) = image.filter(|s| s.len() <= MAX_DATA_BYTES) {
        out.push(("image", s.to_string()));
    }
    if let Some(s) = style.filter(|s| s.len() <= MAX_DATA_BYTES) {
        out.push(("style", s.to_string()));
    }
    if let Some(n) = non_zero_int(options.get("badge")) {
        out.push(("msgcnt", n));
    }
    if let Some(s) = non_empty_str(options.get("sound")).filter(|s| s.len() <= MAX_DATA_BYTES) {
        out.push(("soundname", s.to_string()));
    }
    if let Some(n) = non_zero_int(options.get("notId")) {
        out.push(("notId", n));
    }
    out
}

fn full_form(options: &Map<String, Value>) -> Option<Data> {
    let mut b = Budget::new();
    if let Some(p @ Value::Object(_)) = options.get("payload")
        && !b.add_json("ejson", p)
    {
        return None;
    }
    if let Some(t) = non_empty_str(options.get("title"))
        && !b.add("title", t)
    {
        return None;
    }
    if let Some(t) = non_empty_str(options.get("text"))
        && !b.add("message", t)
    {
        return None;
    }
    for (k, v) in tail_entries(options) {
        if !b.add(k, &v) {
            return None;
        }
    }
    Some(b.data)
}

fn short_form(options: &Map<String, Value>) -> Result<Data, TooLarge> {
    let mut b = Budget::new();
    match options.get("payload") {
        Some(Value::Object(p)) => {
            let mut e = Map::new();
            if let Some(Value::String(h)) = p.get("host")
                && h.len() <= MAX_SHORT_HOST
            {
                e.insert("host".into(), Value::String(h.clone()));
            }
            if let Some(Value::String(m)) = p.get("messageId")
                && m.len() <= MAX_SHORT_MESSAGE_ID
            {
                e.insert("messageId".into(), Value::String(m.clone()));
            }
            e.insert(
                "notificationType".into(),
                Value::String("message-id-only".into()),
            );
            if !b.add_json("ejson", &Value::Object(e)) {
                return Err(TooLarge);
            }
            for (k, v) in tail_entries(options) {
                b.add(k, &v);
            }
        }
        _ => {
            // A test push: only its title, cut.
            if let Some(t) = non_empty_str(options.get("title")) {
                b.add("title", cut(t, MAX_SHORT_TITLE));
            }
        }
    }
    Ok(b.data)
}

/// `s` cut to at most `max` bytes at a character boundary.
pub fn cut(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

struct Limited {
    buf: Vec<u8>,
    limit: usize,
}

impl Write for Limited {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if self.buf.len() + data.len() > self.limit {
            return Err(std::io::Error::other("limit"));
        }
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Compact JSON of `v`, or `None` as soon as it passes `limit` bytes.
fn serialize_bounded(v: &Value, limit: usize) -> Option<String> {
    let mut w = Limited {
        buf: Vec::new(),
        limit,
    };
    serde_json::to_writer(&mut w, v).ok()?;
    String::from_utf8(w.buf).ok()
}

/// The JSON body of a real send.
pub fn message_body(token: &str, data: &Data) -> Vec<u8> {
    let data: Map<String, Value> = data
        .iter()
        .map(|(k, v)| ((*k).to_string(), Value::String(v.clone())))
        .collect();
    json!({"message": {"token": token, "data": data, "android": {"priority": "HIGH"}}})
        .to_string()
        .into_bytes()
}

/// The JSON body of a probe: a constant message, nothing of the notification.
pub fn probe_body(token: &str) -> Vec<u8> {
    json!({"validate_only": true, "message": {"token": token, "data": {"probe": "1"}}})
        .to_string()
        .into_bytes()
}

/// Classifies a `messages:send` answer by the `FcmError` code in `error.details`.
pub fn classify(status: u16, body: &[u8]) -> SendOutcome {
    if (200..300).contains(&status) {
        return SendOutcome::Sent;
    }
    let code = serde_json::from_slice::<Value>(body).ok().and_then(|v| {
        v.get("error")?
            .get("details")?
            .as_array()?
            .iter()
            .find(|d| {
                d.get("@type")
                    .and_then(|t| t.as_str())
                    .is_some_and(|t| t.ends_with("FcmError"))
                    && d.get("errorCode").is_some_and(|c| c.is_string())
            })
            .and_then(|d| d.get("errorCode")?.as_str().map(str::to_string))
    });
    match code.as_deref() {
        Some("UNREGISTERED") => SendOutcome::Unregistered,
        Some("SENDER_ID_MISMATCH") => SendOutcome::SenderIdMismatch,
        Some("INVALID_ARGUMENT") => SendOutcome::InvalidArgument,
        Some("QUOTA_EXCEEDED") => SendOutcome::Failed(FailKind::QuotaExceeded),
        Some("UNAVAILABLE") => SendOutcome::Failed(FailKind::Unavailable),
        Some("INTERNAL") => SendOutcome::Failed(FailKind::Internal),
        Some("THIRD_PARTY_AUTH_ERROR") => SendOutcome::Failed(FailKind::ThirdPartyAuth),
        Some(_) => SendOutcome::Failed(FailKind::OtherCode),
        None => match status {
            401 => SendOutcome::Failed(FailKind::Unauthorized),
            403 => SendOutcome::Failed(FailKind::Forbidden),
            _ if serde_json::from_slice::<Value>(body).is_err() => {
                SendOutcome::Failed(FailKind::Unreadable)
            }
            _ => SendOutcome::Failed(FailKind::OtherCode),
        },
    }
}

/// Our Firebase project.
pub struct Firebase {
    http: reqwest::Client,
    send_url: String,
    tokens: Arc<AccessTokens>,
    pub content: Content,
}

impl Firebase {
    pub fn new(
        http: reqwest::Client,
        api_base: &str,
        project_id: &str,
        tokens: Arc<AccessTokens>,
        content: Content,
    ) -> Self {
        Self {
            http,
            send_url: format!("{api_base}/v1/projects/{project_id}/messages:send"),
            tokens,
            content,
        }
    }

    pub async fn probe(&self, token: &str) -> SendOutcome {
        self.post(probe_body(token)).await
    }

    pub async fn send(&self, token: &str, data: &Data) -> SendOutcome {
        self.post(message_body(token, data)).await
    }

    async fn post(&self, body: Vec<u8>) -> SendOutcome {
        let Ok(access) = self.tokens.get().await else {
            return SendOutcome::Failed(FailKind::NoAccessToken);
        };
        let mut auth = String::with_capacity(7 + access.len());
        auth.push_str("Bearer ");
        auth.push_str(&access);
        let sent = self
            .http
            .post(&self.send_url)
            .header("authorization", auth)
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await;
        let mut resp = match sent {
            Ok(r) => r,
            Err(e) if e.is_timeout() => return SendOutcome::Failed(FailKind::Timeout),
            Err(_) => return SendOutcome::Failed(FailKind::Network),
        };
        let status = resp.status().as_u16();
        if status == 401 {
            self.tokens.drop_token(&access).await;
        }
        if (200..300).contains(&status) {
            return SendOutcome::Sent;
        }
        match read_capped(&mut resp, MAX_GOOGLE_BODY).await {
            Ok((body, _)) => classify(status, &body),
            Err(e) if e.is_timeout() => SendOutcome::Failed(FailKind::Timeout),
            Err(_) => SendOutcome::Failed(FailKind::Network),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(v: Value) -> Map<String, Value> {
        match v {
            Value::Object(m) => m,
            _ => panic!("object"),
        }
    }

    fn size(d: &Data) -> usize {
        d.iter().map(|(k, v)| k.len() + v.len()).sum()
    }

    #[test]
    fn classify_by_fcm_error_code() {
        let err = |http: u16, code: &str| {
            let b = json!({"error": {"code": http, "status": "X", "message": "m",
                "details": [{"@type": "type.googleapis.com/google.rpc.BadRequest"},
                            {"@type": "type.googleapis.com/google.firebase.fcm.v1.FcmError", "errorCode": code}]}});
            classify(http, b.to_string().as_bytes())
        };
        assert_eq!(err(404, "UNREGISTERED"), SendOutcome::Unregistered);
        assert_eq!(
            err(403, "SENDER_ID_MISMATCH"),
            SendOutcome::SenderIdMismatch
        );
        assert_eq!(err(400, "INVALID_ARGUMENT"), SendOutcome::InvalidArgument);
        assert_eq!(
            err(429, "QUOTA_EXCEEDED"),
            SendOutcome::Failed(FailKind::QuotaExceeded)
        );
        assert_eq!(
            err(503, "UNAVAILABLE"),
            SendOutcome::Failed(FailKind::Unavailable)
        );
        assert_eq!(
            err(500, "INTERNAL"),
            SendOutcome::Failed(FailKind::Internal)
        );
        assert_eq!(
            err(401, "THIRD_PARTY_AUTH_ERROR"),
            SendOutcome::Failed(FailKind::ThirdPartyAuth)
        );
        assert_eq!(
            err(400, "SOMETHING_NEW"),
            SendOutcome::Failed(FailKind::OtherCode)
        );
        assert_eq!(classify(200, b""), SendOutcome::Sent);
        assert_eq!(
            classify(401, b"{}"),
            SendOutcome::Failed(FailKind::Unauthorized)
        );
        assert_eq!(
            classify(403, b"nope"),
            SendOutcome::Failed(FailKind::Forbidden)
        );
        assert_eq!(
            classify(500, b"<html>"),
            SendOutcome::Failed(FailKind::Unreadable)
        );
        // error.status alone is not a code
        let b = json!({"error": {"status": "NOT_FOUND"}}).to_string();
        assert_eq!(
            classify(404, b.as_bytes()),
            SendOutcome::Failed(FailKind::OtherCode)
        );
    }

    #[test]
    fn wrong_types_are_skipped() {
        let o = opts(json!({
            "title": 5, "text": ["x"], "payload": "str", "badge": "3", "sound": "",
            "notId": 0, "gcm": {"image": 1, "style": null}
        }));
        assert_eq!(build_data(&o, Content::Full), Ok(vec![]));
        let o = opts(json!({"badge": 2.0, "notId": -7, "gcm": "x"}));
        assert_eq!(
            build_data(&o, Content::Full),
            Ok(vec![
                ("msgcnt", "2".to_string()),
                ("notId", "-7".to_string())
            ])
        );
        let o = opts(json!({"badge": 1.5}));
        assert_eq!(build_data(&o, Content::Full), Ok(vec![]));
    }

    #[test]
    fn nulls_inside_payload_stay() {
        let o = opts(json!({"payload": {"name": null, "tmid": null}}));
        let d = build_data(&o, Content::Full).expect("fits");
        assert_eq!(
            d,
            vec![("ejson", "{\"name\":null,\"tmid\":null}".to_string())]
        );
    }

    #[test]
    fn size_limit_boundary() {
        // "message" (7) + text: exactly at the limit stays full; one over goes short.
        let at = "a".repeat(MAX_DATA_BYTES - 7);
        let o = opts(json!({"text": at, "payload": {}}));
        // ejson "{}" adds 5+2 bytes: make room for it
        let at = "a".repeat(MAX_DATA_BYTES - 7 - 7);
        let o2 = opts(json!({"text": at, "payload": {}}));
        let d = build_data(&o2, Content::Full).expect("fits");
        assert_eq!(size(&d), MAX_DATA_BYTES);
        assert!(d.iter().any(|(k, _)| *k == "message"));
        let d = build_data(&o, Content::Full).expect("short");
        assert!(d.iter().all(|(k, _)| *k != "message"));
        assert_eq!(
            d,
            vec![(
                "ejson",
                "{\"notificationType\":\"message-id-only\"}".to_string()
            )]
        );
    }

    #[test]
    fn short_form_for_huge_text_and_payload() {
        let big = "x".repeat(200 * 1024);
        let o = opts(json!({
            "title": "t", "text": big, "badge": 3, "sound": "default", "notId": 9,
            "gcm": {"image": "i", "style": "inbox"},
            "payload": {"host": "h/", "messageId": "m1", "rid": "r", "sender": {"name": big}}
        }));
        let want = vec![
            (
                "ejson",
                "{\"host\":\"h/\",\"messageId\":\"m1\",\"notificationType\":\"message-id-only\"}"
                    .to_string(),
            ),
            ("image", "i".to_string()),
            ("style", "inbox".to_string()),
            ("msgcnt", "3".to_string()),
            ("soundname", "default".to_string()),
            ("notId", "9".to_string()),
        ];
        assert_eq!(build_data(&o, Content::Full), Ok(want.clone()));
        assert_eq!(build_data(&o, Content::IdOnly), Ok(want));
        // host and messageId over their limits are left out; a long image does not fit
        let o = opts(json!({
            "payload": {"host": "h".repeat(MAX_SHORT_HOST + 1), "messageId": "m".repeat(129)},
            "gcm": {"image": "i".repeat(3050)}, "sound": "s"
        }));
        let d = build_data(&o, Content::IdOnly).expect("short");
        assert_eq!(
            d,
            vec![
                (
                    "ejson",
                    "{\"notificationType\":\"message-id-only\"}".to_string()
                ),
                ("soundname", "s".to_string())
            ]
        );
        let o = opts(
            json!({"payload": {"host": "h".repeat(MAX_SHORT_HOST), "messageId": "m".repeat(128)}}),
        );
        let d = build_data(&o, Content::IdOnly).expect("short");
        assert!(d[0].1.contains(&"h".repeat(MAX_SHORT_HOST)) && d[0].1.contains(&"m".repeat(128)));
    }

    #[test]
    fn test_push_short_form_is_the_cut_title() {
        let title = format!("{}é", "a".repeat(255));
        let o = opts(json!({"title": title, "text": "x".repeat(5000)}));
        let d = build_data(&o, Content::Full).expect("short");
        assert_eq!(d, vec![("title", "a".repeat(255))]);
        let o = opts(json!({"title": "@user", "text": "This is a push test message"}));
        assert_eq!(
            build_data(&o, Content::IdOnly),
            Ok(vec![("title", "@user".to_string())])
        );
    }

    #[test]
    fn cut_respects_char_boundaries() {
        assert_eq!(cut("abc", 5), "abc");
        assert_eq!(cut("aé", 2), "a");
        assert_eq!(cut("aé", 3), "aé");
    }

    #[test]
    fn bodies() {
        let p: Value = serde_json::from_slice(&probe_body("tok")).expect("json");
        assert_eq!(
            p,
            json!({"validate_only": true, "message": {"token": "tok", "data": {"probe": "1"}}})
        );
        let m: Value = serde_json::from_slice(&message_body("tok", &vec![("title", "t".into())]))
            .expect("json");
        assert_eq!(
            m,
            json!({"message": {"token": "tok", "data": {"title": "t"}, "android": {"priority": "HIGH"}}})
        );
        assert!(m["message"].get("notification").is_none());
    }
}
