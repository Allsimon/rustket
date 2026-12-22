//! Push notifications, the app's side: the device's push token the host
//! hands in (`Rustket.set_push_token`, `clear_push_token`), which every
//! signed-in account registers with its server (`account::push`), and the
//! reading of an incoming push's data (`Rustket.push_note`), the one place
//! that decides which account a push is for.
//!
//! The token is treated as an auth token: kept in memory only, in a type
//! without `Debug`, never in a snapshot, an error text or a log line.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::oneshot;

use rocketchat::ServerUrl;
use rocketchat::models::without_quote_links;
use serde_json::Value;

use crate::account::Cmd;
use crate::account::push::PushCmd;
use crate::dto::push::{PushNote, PushNoteKind, PushTokenKind};
use crate::dto::rich::MAX_URL_LEN;
use crate::dto::room_list::RoomKind;
use crate::dto::text::{MAX_ID_LEN, MAX_LABEL, MAX_LINE, label};
use crate::{FfiError, Rustket};

/// The longest token value taken, in bytes.
pub(crate) const MAX_TOKEN: usize = 4096;
/// The longest app name taken, in bytes.
pub(crate) const MAX_APP_NAME: usize = 256;
/// The largest push data read, in bytes (keys and values; Firebase allows
/// 4 KiB).
pub(crate) const MAX_DATA: usize = 8 * 1024;
/// The longest `notId` read, in bytes (an `i32` and its sign: 11).
const MAX_GROUP_LEN: usize = 16;

/// The device's push token as the host gave it. No `Debug`, no `Clone`:
/// shared as an `Arc`, compared with [`Self::same`].
pub(crate) struct DeviceToken {
    pub(crate) kind: PushTokenKind,
    pub(crate) value: String,
    pub(crate) app_name: String,
}

impl DeviceToken {
    pub(crate) fn same(&self, other: &Self) -> bool {
        self.kind == other.kind && self.value == other.value && self.app_name == other.app_name
    }
}

/// The token the host holds now. Its mutex is a leaf: held only to read or
/// replace the `Arc`.
#[derive(Default)]
pub(crate) struct PushShared {
    token: Mutex<Option<Arc<DeviceToken>>>,
}

impl PushShared {
    pub(crate) fn token(&self) -> Option<Arc<DeviceToken>> {
        self.token
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Replaces the token; the old one is dropped after the lock.
    fn replace(&self, token: Option<Arc<DeviceToken>>) {
        let old = std::mem::replace(
            &mut *self.token.lock().unwrap_or_else(PoisonError::into_inner),
            token,
        );
        drop(old);
    }
}

fn check_arg(value: &str, max: usize, what: &str) -> Result<(), FfiError> {
    if value.is_empty() {
        return Err(FfiError::invalid_argument(format!("the {what} is empty")));
    }
    if value.len() > max {
        return Err(FfiError::invalid_argument(format!(
            "the {what} is longer than {max} bytes"
        )));
    }
    Ok(())
}

impl Rustket {
    /// Every account's actor reads the app's token again; the receivers
    /// answer once each has published the state that shows it (an actor that
    /// is gone drops its sender).
    fn tell_accounts(&self) -> Vec<oneshot::Receiver<()>> {
        let mut waits = Vec::new();
        for a in self.shared.account_handles() {
            let (tx, rx) = oneshot::channel();
            if a.send(Cmd::Push(PushCmd::TokenChanged(Some(tx)))).is_ok() {
                waits.push(rx);
            }
        }
        waits
    }
}

/// Waits for the actors' answers; a cancelled caller stops only the wait.
async fn published(waits: Vec<oneshot::Receiver<()>>) {
    for rx in waits {
        let _ = rx.await;
    }
}

#[uniffi::export]
impl Rustket {
    /// The device's push token, from the platform's push service (`Fcm` on
    /// Android, `Apns` on iOS), and the app's name as the push gateway knows
    /// it. Kept in memory only: give it again at every start, and whenever the
    /// platform renews it. Every signed-in account registers it with its
    /// server, unless that one sends through Rocket.Chat's own gateway
    /// (`AccountSnapshot.push`): at once when it has a session, else at its
    /// next session start; again at every session start (at most once an hour
    /// for the same token and login). `InvalidArgument`, changing nothing, for
    /// an empty value or app name, a value longer than 4096 bytes or an app
    /// name longer than 256. The token is stored and the accounts are told
    /// before the call first waits; it returns once every account's state
    /// shows the token (`Waiting`, `Registered`, `Failed`, `ServerOff`,
    /// `OfficialGateway`), never waiting for a server. A cancelled call stops
    /// only that wait.
    pub async fn set_push_token(
        &self,
        kind: PushTokenKind,
        value: String,
        app_name: String,
    ) -> Result<(), FfiError> {
        check_arg(&value, MAX_TOKEN, "push token")?;
        check_arg(&app_name, MAX_APP_NAME, "app name")?;
        let token = DeviceToken {
            kind,
            value,
            app_name,
        };
        if !self.shared.push.token().is_some_and(|t| t.same(&token)) {
            self.shared.push.replace(Some(Arc::new(token)));
        }
        published(self.tell_accounts()).await;
        Ok(())
    }

    /// Forgets the device's push token (the user turned pushes off, or the
    /// platform withdrew the token): each account with a session removes it
    /// from its server, once and best effort (the server forgets it anyway
    /// when the login ends; a host that must be sure also deletes the token
    /// at the platform); every account's `push.status` becomes `NoToken`. As
    /// `set_push_token`, it returns once every account's state shows it.
    pub async fn clear_push_token(&self) {
        if self.shared.push.token().is_some() {
            self.shared.push.replace(None);
        }
        published(self.tell_accounts()).await;
    }

    /// Reads the data of an incoming push (the platform's data map, every
    /// value a string) into what to show and which account it is for.
    /// Synchronous: no network, no session started; works while suspended
    /// and before the accounts are restored (after `start`: it reads the
    /// configured servers as `accounts()` does). `None` when the data is not
    /// a push of ours to show: more than 8 KiB in all; an `ejson` that is
    /// not a JSON object or whose `host` is no server address; a `host` that
    /// no account with a user here has (a signed-out account, whose config
    /// entry has no user, gets none; one waiting for a new sign-in after its
    /// stored token was missing keeps its user and does), or that two share when the push names no user (`userId`; an empty one
    /// counts as absent); a `userId` that the account's user is not; a map
    /// without `ejson` that has neither a title nor a text; a video call's
    /// push (`notificationType` `videoconf`) that says the ringing is over (a
    /// `status` other than 0: somebody joined, or it was given up), which is
    /// no news to show. A call that rings is an ordinary `Message` note. The
    /// note is untrusted input even when it names an account: whoever holds the
    /// device token can send one.
    pub fn push_note(&self, data: HashMap<String, String>) -> Option<PushNote> {
        let servers = |url: &str| {
            self.shared
                .config
                .read(|c| {
                    c.servers
                        .iter()
                        .filter(|e| e.url == url)
                        .map(|e| (e.id.as_str().to_owned(), e.user_id.clone()))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        };
        read_note(&data, servers)
    }
}

/// [`Rustket::push_note`]: `servers` gives the configured servers at a
/// normalised address, as (server id, user id).
pub(crate) fn read_note(
    data: &HashMap<String, String>,
    servers: impl FnOnce(&str) -> Vec<(String, Option<String>)>,
) -> Option<PushNote> {
    let mut size = 0usize;
    for (k, v) in data {
        size = size.saturating_add(k.len()).saturating_add(v.len());
        if size > MAX_DATA {
            return None;
        }
    }
    let top = |key: &str| data.get(key).map(String::as_str);
    let title = top("title").and_then(|t| some(label(t, MAX_LABEL)));
    // The server sends the message's source: without the link of a quote.
    let text = top("message").and_then(|t| some(label(&without_quote_links(t), MAX_LINE)));
    let group = top("notId").map_or(0, group_of);
    let Some(ejson) = top("ejson") else {
        if title.is_none() && text.is_none() {
            return None;
        }
        return Some(PushNote {
            account_id: None,
            kind: PushNoteKind::Plain,
            room_id: None,
            room_kind: None,
            room_name: None,
            thread_id: None,
            message_id: None,
            sender_name: None,
            sender_username: None,
            encrypted: false,
            title,
            text,
            group,
        });
    };
    let Ok(Value::Object(e)) = serde_json::from_str::<Value>(&mend_surrogates(ejson)) else {
        return None;
    };
    let field = |key: &str| e.get(key).and_then(Value::as_str);
    // The end of a ringing (the call was joined or given up): not news.
    let ended = |status: &Value| status.as_f64().is_some_and(|s| s != 0.0);
    if field("notificationType") == Some("videoconf") && e.get("status").is_some_and(ended) {
        return None;
    }
    let host = field("host").filter(|h| h.len() <= MAX_URL_LEN)?;
    let url = ServerUrl::parse(host).ok()?;
    // An empty `userId` counts as absent.
    let user = match top("userId").filter(|u| !u.is_empty()) {
        Some(u) => Some(id(u)?),
        None => None,
    };
    let found = servers(url.as_str());
    // Only a signed-in account (its config entry has a user); with a
    // `userId`, that user.
    let mine = |uid: &Option<String>| {
        uid.as_deref()
            .filter(|have| !have.is_empty())
            .is_some_and(|have| user.is_none_or(|u| have == u))
    };
    let mut matching = found.into_iter().filter(|(_, uid)| mine(uid));
    let account_id = match (matching.next(), matching.next()) {
        (Some((sid, _)), None) => sid,
        _ => return None,
    };
    let kind = if field("notificationType") == Some("message-id-only") {
        PushNoteKind::IdOnly
    } else {
        PushNoteKind::Message
    };
    let sender = e.get("sender").and_then(Value::as_object);
    let sender_field = |key: &str| sender.and_then(|s| s.get(key)).and_then(Value::as_str);
    let name = |n: &str| some(label(n, MAX_LABEL));
    let owned_id = |s: &str| id(s).map(str::to_owned);
    Some(PushNote {
        account_id: Some(account_id),
        kind,
        room_id: field("rid").and_then(owned_id),
        room_kind: field("type").and_then(room_kind),
        room_name: field("name").and_then(name),
        thread_id: field("tmid").and_then(owned_id),
        message_id: field("messageId").and_then(owned_id),
        sender_name: field("senderName")
            .and_then(name)
            .or_else(|| sender_field("name").and_then(name)),
        sender_username: sender_field("username").and_then(owned_id),
        encrypted: field("messageType") == Some("e2e"),
        title,
        text,
        group,
    })
}

/// `s` when something of it is left.
fn some(s: String) -> Option<String> {
    (!s.is_empty()).then_some(s)
}

/// An id, never cut: absent when empty or longer than [`MAX_ID_LEN`].
fn id(s: &str) -> Option<&str> {
    (!s.is_empty() && s.len() <= MAX_ID_LEN).then_some(s)
}

fn room_kind(t: &str) -> Option<RoomKind> {
    match t {
        "c" => Some(RoomKind::Channel),
        "p" => Some(RoomKind::Private),
        "d" => Some(RoomKind::Direct),
        "l" => Some(RoomKind::Omnichannel),
        _ => None,
    }
}

/// `notId` as a 32-bit integer; 0 when it is none.
fn group_of(s: &str) -> i32 {
    if s.len() > MAX_GROUP_LEN {
        return 0;
    }
    s.trim().parse::<i32>().unwrap_or(0)
}

/// `json` with every escaped lone UTF-16 surrogate (`\ud800` without its
/// pair, which JavaScript's `JSON.stringify` writes for a broken name) made
/// `\ufffd`: the JSON parser refuses them, and the push would be lost.
fn mend_surrogates(json: &str) -> Cow<'_, str> {
    fn hex4(b: &[u8], at: usize) -> Option<u32> {
        let digits = b.get(at..at + 4)?;
        let s = std::str::from_utf8(digits).ok()?;
        u32::from_str_radix(s, 16).ok()
    }
    let lead = |c: u32| (0xD800..=0xDBFF).contains(&c);
    let trail = |c: u32| (0xDC00..=0xDFFF).contains(&c);
    if !json.contains("\\u") {
        return Cow::Borrowed(json);
    }
    let b = json.as_bytes();
    let mut out = String::new();
    let (mut i, mut kept) = (0, 0);
    while i < b.len() {
        if b[i] != b'\\' {
            i += 1;
            continue;
        }
        if b.get(i + 1) != Some(&b'u') {
            i += 2;
            continue;
        }
        let Some(c) = hex4(b, i + 2) else {
            i += 2;
            continue;
        };
        if lead(c)
            && b.get(i + 6) == Some(&b'\\')
            && b.get(i + 7) == Some(&b'u')
            && hex4(b, i + 8).is_some_and(trail)
        {
            i += 12;
            continue;
        }
        if !lead(c) && !trail(c) {
            i += 6;
            continue;
        }
        out.push_str(&json[kept..i]);
        out.push_str("\\ufffd");
        i += 6;
        kept = i;
    }
    if kept == 0 {
        return Cow::Borrowed(json);
    }
    out.push_str(&json[kept..]);
    Cow::Owned(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use serde_json::json;

    use super::*;

    const HOST: &str = "https://chat.example.com";

    /// `read_note` with one configured server at [`HOST`], user `u1`.
    fn note(data: &[(&str, String)]) -> Option<PushNote> {
        note_on(data, &[("s1", Some("u1"))])
    }

    fn note_on(data: &[(&str, String)], list: &[(&str, Option<&str>)]) -> Option<PushNote> {
        let map: HashMap<String, String> = data
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect();
        let list: Vec<(String, Option<String>)> = list
            .iter()
            .map(|(sid, uid)| ((*sid).to_owned(), uid.map(str::to_owned)))
            .collect();
        read_note(&map, |url| if url == HOST { list } else { Vec::new() })
    }

    fn ejson(fields: Value) -> (&'static str, String) {
        let mut e = json!({"host": HOST});
        for (k, v) in fields.as_object().unwrap() {
            e[k] = v.clone();
        }
        ("ejson", e.to_string())
    }

    fn full() -> Vec<(&'static str, String)> {
        vec![
            ejson(json!({
                "rid": "r1", "type": "p", "name": "dev", "messageId": "m1", "tmid": "t1",
                "messageType": "e2e", "notificationType": "message",
                "sender": {"_id": "u2", "username": "bob", "name": "Bob B"},
                "senderName": "Bob"})),
            ("title", "dev".to_owned()),
            ("message", "hello\nthere".to_owned()),
            ("notId", "-7".to_owned()),
            ("msgcnt", "1".to_owned()),
            ("soundname", "default".to_owned()),
        ]
    }

    /// The push of a ringing call is an ordinary note; the ones that say it
    /// stopped ringing (joined, given up) are none.
    #[test]
    fn the_end_of_a_ringing_is_no_note() {
        let call = |status: Value| {
            let mut fields = json!({"rid": "r1", "type": "d", "notificationType": "videoconf",
                                    "callId": "c1"});
            if !status.is_null() {
                fields["status"] = status;
            }
            let title = ("title", "bob".to_owned());
            note(&[ejson(fields), title, ("message", "Video conference".into())])
        };
        for ringing in [json!(0), Value::Null, json!("4")] {
            let n = call(ringing).unwrap();
            assert_eq!(n.kind, PushNoteKind::Message);
            assert_eq!(n.room_id.as_deref(), Some("r1"));
        }
        for ended in [1, 2, 3, 4] {
            assert_eq!(call(json!(ended)), None, "{ended}");
        }
        // A `status` of another push says nothing.
        let mut d = full();
        d[0] = ejson(json!({"rid": "r1", "notificationType": "message", "status": 4}));
        assert!(note(&d).is_some());
    }

    #[test]
    fn a_message_is_read_whole() {
        let n = note(&full()).unwrap();
        assert_eq!(
            n,
            PushNote {
                account_id: Some("s1".into()),
                kind: PushNoteKind::Message,
                room_id: Some("r1".into()),
                room_kind: Some(RoomKind::Private),
                room_name: Some("dev".into()),
                thread_id: Some("t1".into()),
                message_id: Some("m1".into()),
                sender_name: Some("Bob".into()),
                sender_username: Some("bob".into()),
                encrypted: true,
                title: Some("dev".into()),
                text: Some("hello there".into()),
                group: -7,
            }
        );
        let mut d = full();
        d[0] = ejson(json!({"type": "c", "sender": {"name": "Ann"}, "tmid": null,
                            "name": null, "messageType": null}));
        let n = note(&d).unwrap();
        assert_eq!(n.room_kind, Some(RoomKind::Channel));
        assert_eq!(n.sender_name.as_deref(), Some("Ann"));
        assert_eq!((n.thread_id, n.room_name, n.encrypted), (None, None, false));
        for (t, k) in [
            ("d", Some(RoomKind::Direct)),
            ("l", Some(RoomKind::Omnichannel)),
            ("x", None),
        ] {
            d[0] = ejson(json!({ "type": t }));
            assert_eq!(note(&d).unwrap().room_kind, k, "{t}");
        }
    }

    /// The server's push of an end-to-end encrypted room carries the
    /// encrypted message in `ejson` (`msg`, `content`): nothing of it is read
    /// into the note, which keeps the server's placeholder text.
    #[test]
    fn an_encrypted_message_body_is_never_read() {
        const MARK: &str = "zq7CIPHERMARKzq7";
        let mut d = full();
        d[0] = ejson(json!({
            "rid": "r1", "type": "p", "messageId": "m1", "messageType": "e2e",
            "msg": format!("abc{MARK}"),
            "content": {"algorithm": "rc.v1.aes-sha2", "ciphertext": MARK, "kid": MARK},
            "sender": {"_id": "u2", "username": "bob"}}));
        d[2] = ("message", "Encrypted message".to_owned());
        let n = note(&d).unwrap();
        assert!(n.encrypted);
        assert_eq!(n.text.as_deref(), Some("Encrypted message"));
        assert!(
            !format!("{n:?}").contains(MARK),
            "the encrypted body in the note"
        );
    }

    #[test]
    fn the_short_form_and_a_plain_push() {
        let n = note(&[ejson(
            json!({"messageId": "m1", "notificationType": "message-id-only"}),
        )])
        .unwrap();
        assert_eq!(n.kind, PushNoteKind::IdOnly);
        assert_eq!(n.account_id.as_deref(), Some("s1"));
        assert_eq!(n.message_id.as_deref(), Some("m1"));
        assert_eq!((n.title, n.text, n.room_id), (None, None, None));

        let n = note(&[("title", "Test".into()), ("message", "It works".into())]).unwrap();
        assert_eq!(n.kind, PushNoteKind::Plain);
        assert_eq!(n.account_id, None);
        assert_eq!(n.title.as_deref(), Some("Test"));
        assert_eq!(n.text.as_deref(), Some("It works"));
        // Neither a message nor a title: nothing to show.
        assert_eq!(note(&[("msgcnt", "1".into())]), None);
        assert_eq!(note(&[("title", " \u{202e} ".into())]), None);
    }

    /// The text of a reply that quotes a message comes without the quote's
    /// link; one that only quotes has none.
    #[test]
    fn the_link_of_a_quote_is_not_in_the_text() {
        let text = |message: &str| {
            let mut d = full();
            d[2] = ("message", message.to_owned());
            note(&d).unwrap().text
        };
        let quote = "[ ](https://chat.example.com/channel/x?msg=abc)";
        assert_eq!(text(&format!("{quote} agreed")).as_deref(), Some("agreed"));
        assert_eq!(
            text(&format!("bob: {quote} agreed")).as_deref(),
            Some("bob: agreed")
        );
        assert_eq!(text(quote), None);
        let other = "[ ](https://example.com/x) agreed";
        assert_eq!(text(other).as_deref(), Some(other));
    }

    #[test]
    fn every_bound_at_its_limit_and_past_it() {
        // The whole map.
        let pad = |total: usize| {
            let used: usize = full().iter().map(|(k, v)| k.len() + v.len()).sum();
            let mut d = full();
            d.push(("pad", "x".repeat(total - used - "pad".len())));
            d
        };
        assert!(note(&pad(MAX_DATA)).is_some());
        assert_eq!(note(&pad(MAX_DATA + 1)), None);
        // Labels and the text.
        let d = |name: String, text: String| {
            let mut d = full();
            d[0] = ejson(json!({"name": name, "senderName": name}));
            d[1] = ("title", name);
            d[2] = ("message", text);
            note(&d).unwrap()
        };
        let n = d("n".repeat(MAX_LABEL), "t".repeat(MAX_LINE));
        for label in [n.room_name, n.sender_name, n.title] {
            let label = label.unwrap();
            assert_eq!(label.chars().count(), MAX_LABEL);
            assert!(!label.ends_with('…'));
        }
        assert!(!n.text.unwrap().ends_with('…'));
        let n = d("n".repeat(MAX_LABEL + 1), "t".repeat(MAX_LINE + 1));
        for label in [n.room_name, n.sender_name, n.title] {
            let label = label.unwrap();
            assert_eq!(label.chars().count(), MAX_LABEL);
            assert!(label.ends_with('…'));
        }
        let text = n.text.unwrap();
        assert_eq!(text.chars().count(), MAX_LINE);
        assert!(text.ends_with('…'));
        // Ids are never cut: a longer one is absent.
        let ids = |len: usize| {
            let id = "i".repeat(len);
            let mut d = full();
            d[0] = ejson(json!({"rid": id, "tmid": id, "messageId": id,
                                "sender": {"username": id}}));
            note(&d).unwrap()
        };
        let n = ids(MAX_ID_LEN);
        assert!(n.room_id.is_some() && n.thread_id.is_some());
        assert!(n.message_id.is_some() && n.sender_username.is_some());
        let n = ids(MAX_ID_LEN + 1);
        assert_eq!((n.room_id, n.thread_id), (None, None));
        assert_eq!((n.message_id, n.sender_username), (None, None));
        // A user id past the bound names no account.
        let long = "u".repeat(MAX_ID_LEN + 1);
        let mut d = full();
        d.push(("userId", long.clone()));
        assert_eq!(note_on(&d, &[("s1", Some(&long))]), None);
        let at_limit = "u".repeat(MAX_ID_LEN);
        let mut d = full();
        d.push(("userId", at_limit.clone()));
        assert!(note_on(&d, &[("s1", Some(&at_limit))]).is_some());
    }

    #[test]
    fn hostile_data_is_refused_or_bounded() {
        let with = |ejson: String| {
            let mut d = full();
            d[0] = ("ejson", ejson);
            note(&d)
        };
        // Deep nesting, inside the field and as the field.
        let deep = format!(
            r#"{{"host":"{HOST}","x":{}{}}}"#,
            "[".repeat(3000),
            "]".repeat(3000)
        );
        assert_eq!(with(deep), None);
        assert_eq!(with("[".repeat(8000)), None);
        // Not an object, no host, a host that is no address or carries a
        // password, a host of no account.
        for e in [
            "[]",
            r#""x""#,
            "{",
            r#"{"rid":"r1"}"#,
            r#"{"host":7}"#,
            r#"{"host":"ftp://chat.example.com"}"#,
            r#"{"host":"https://user:secret@chat.example.com"}"#,
            r#"{"host":"https://other.example.com"}"#,
        ] {
            assert_eq!(with(e.to_owned()), None, "{e}");
        }
        // The host normalised as the facade's addresses are.
        assert!(with(format!(r#"{{"host":"{HOST}/?a=1"}}"#)).is_some());
        assert!(with(r#"{"host":"chat.example.com"}"#.to_owned()).is_some());
        // A notId out of range.
        let mut d = full();
        d[3] = ("notId", "99999999999".to_owned());
        assert_eq!(note(&d).unwrap().group, 0);
        d[3] = ("notId", "2147483648".to_owned());
        assert_eq!(note(&d).unwrap().group, 0);
        // Lone surrogates: the push is kept, the broken character shown as
        // U+FFFD.
        let n = with(format!(
            r#"{{"host":"{HOST}","name":"a\ud800b","senderName":"\udc00"}}"#
        ))
        .unwrap();
        assert_eq!(n.room_name.as_deref(), Some("a\u{fffd}b"));
        assert_eq!(n.sender_name.as_deref(), Some("\u{fffd}"));
        // Ten thousand keys.
        let keys: Vec<String> = (0..10_000).map(|i| format!("k{i}")).collect();
        let mut many = full();
        for k in &keys {
            many.push((k.as_str(), String::new()));
        }
        assert_eq!(note(&many), None);
    }

    #[test]
    fn the_account_is_chosen_by_host_and_user() {
        let mut d = full();
        let two = [("s1", Some("u1")), ("s2", Some("u2"))];
        assert_eq!(note_on(&d, &two), None, "two accounts on the host, no user");
        d.push(("userId", "u2".to_owned()));
        assert_eq!(note_on(&d, &two).unwrap().account_id.as_deref(), Some("s2"));
        assert_eq!(note_on(&d, &[("s1", Some("u1"))]), None, "another user");
        assert_eq!(note_on(&d, &[("s1", None)]), None, "no user signed in");
        assert_eq!(note_on(&d, &[]), None);
        // Without `userId` only a signed-in account matches: the signed-out
        // one beside it neither takes the push nor makes it ambiguous.
        let d = full();
        assert_eq!(note_on(&d, &[("s1", None)]), None, "a signed-out account");
        assert_eq!(note_on(&d, &[("s1", Some(""))]), None, "an empty user id");
        let one = [("s1", None), ("s2", Some("u2"))];
        assert_eq!(note_on(&d, &one).unwrap().account_id.as_deref(), Some("s2"));
        // An empty `userId` counts as absent.
        let mut e = full();
        e.push(("userId", String::new()));
        assert_eq!(note_on(&e, &one).unwrap().account_id.as_deref(), Some("s2"));
        assert_eq!(note_on(&e, &two), None, "an empty user id names nobody");
    }

    #[test]
    fn surrogates_are_mended_only_when_lone() {
        assert_eq!(mend_surrogates(r#"{"a":"x"}"#), r#"{"a":"x"}"#);
        assert_eq!(mend_surrogates(r#""\ud83d\ude00""#), r#""\ud83d\ude00""#);
        assert_eq!(mend_surrogates(r#""\ud83d""#), r#""\ufffd""#);
        assert_eq!(mend_surrogates(r#""\ude00x""#), r#""\ufffdx""#);
        assert_eq!(mend_surrogates(r#""\ud83d\u0041""#), r#""\ufffd\u0041""#);
        // An escaped backslash before `u` is no escape.
        assert_eq!(mend_surrogates(r#""\\ud83d""#), r#""\\ud83d""#);
        assert_eq!(mend_surrogates(r#""é\ud800é""#), r#""é\ufffdé""#);
        // A cut escape at the end.
        assert_eq!(mend_surrogates(r#""\ud8"#), r#""\ud8"#);
    }

    #[test]
    fn group_is_an_i32_or_zero() {
        assert_eq!(group_of("123"), 123);
        assert_eq!(group_of("-2147483648"), i32::MIN);
        assert_eq!(group_of("2147483648"), 0);
        assert_eq!(group_of("x"), 0);
        assert_eq!(group_of(&"1".repeat(100)), 0);
    }
}
