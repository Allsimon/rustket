//! REST calls and payloads of the right panel, verified against Rocket.Chat
//! 8.9.1. Payload builders are plain functions so they can be unit-tested.

pub use rocketchat::models::FileItem;
pub use rocketchat::models::admin::CustomSound;
use rocketchat::models::{Message, Paginated, Subscription};
use rocketchat::{RestClient, Result};
pub use rustket_core::room_details::{
    FILE_TYPES, MessageList, PAGE, RoomRole, files, members, message_list, prefix, room_roles,
};
use serde_json::{Value, json};

// ---- lists ---------------------------------------------------------------

/// Filter of `chat.getThreadsList`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThreadFilter {
    #[default]
    All,
    Following,
    Unread,
}

impl ThreadFilter {
    pub const ALL: [ThreadFilter; 3] = [Self::All, Self::Following, Self::Unread];

    pub fn param(self) -> Option<&'static str> {
        match self {
            Self::All => None,
            Self::Following => Some("following"),
            Self::Unread => Some("unread"),
        }
    }
}

pub async fn threads(
    rest: RestClient,
    rid: String,
    filter: ThreadFilter,
    text: String,
    offset: u64,
) -> Result<Paginated<Message>> {
    let text = text.trim().to_owned();
    rest.threads_list(
        &rid,
        filter.param(),
        (!text.is_empty()).then_some(text.as_str()),
        offset,
        PAGE,
    )
    .await
}

/// `chat.search` has no total: a full page means there may be more.
pub async fn search(
    rest: RestClient,
    rid: String,
    text: String,
    offset: u64,
) -> Result<Paginated<Message>> {
    let page = rest
        .search_messages_page(&rid, text.trim(), offset, PAGE)
        .await?;
    Ok(search_page(page, offset))
}

/// A `chat.search` page as the panel pages it: by the elements the server
/// sent, kept or not.
fn search_page(page: Paginated<Message>, offset: u64) -> Paginated<Message> {
    let n = page.raw_len as u64;
    Paginated {
        raw_len: page.raw_len,
        count: n,
        offset,
        total: if n >= PAGE {
            offset + n + 1
        } else {
            offset + n
        },
        refused: page.refused,
        dropped: page.dropped,
        items: page.items,
    }
}

// ---- notification preferences ----------------------------------------------

/// Alert level of a notification channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Alert {
    #[default]
    Default,
    All,
    Mentions,
    Nothing,
}

impl Alert {
    pub const ALL: [Alert; 4] = [Self::Default, Self::All, Self::Mentions, Self::Nothing];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::All => "all",
            Self::Mentions => "mentions",
            Self::Nothing => "nothing",
        }
    }

    /// The web client's rule: the subscription value counts only when its
    /// origin is `subscription`.
    pub fn from_sub(origin: Option<&str>, value: Option<&str>) -> Self {
        if origin != Some("subscription") {
            return Self::Default;
        }
        match value {
            Some("all") => Self::All,
            Some("mentions") => Self::Mentions,
            Some("nothing") => Self::Nothing,
            _ => Self::Default,
        }
    }
}

/// The notification form, as loaded from the subscription.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NotificationPrefs {
    pub turn_on: bool,
    pub mute_group_mentions: bool,
    pub show_counter: bool,
    pub show_mentions: bool,
    pub desktop: Alert,
    pub mobile: Alert,
    pub email: Alert,
    /// `none`, `default` or a custom sound id.
    pub sound: String,
}

impl NotificationPrefs {
    pub fn from_subscription(s: &Subscription) -> Self {
        Self {
            turn_on: s.disable_notifications != Some(true),
            mute_group_mentions: s.mute_group_mentions == Some(true),
            show_counter: s.hide_unread_status != Some(true),
            show_mentions: s.hide_mention_status != Some(true),
            desktop: Alert::from_sub(
                s.desktop_pref_origin.as_deref(),
                s.desktop_notifications.as_deref(),
            ),
            mobile: Alert::from_sub(
                s.mobile_pref_origin.as_deref(),
                s.mobile_push_notifications.as_deref(),
            ),
            email: Alert::from_sub(
                s.email_pref_origin.as_deref(),
                s.email_notifications.as_deref(),
            ),
            sound: s
                .audio_notification_value
                .clone()
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| "default".into()),
        }
    }

    /// Body of `rooms.saveNotification` (flags are `"0"`/`"1"` strings).
    pub fn payload(&self, rid: &str) -> Value {
        let flag = |b: bool| if b { "1" } else { "0" };
        json!({
            "roomId": rid,
            "notifications": {
                "disableNotifications": flag(!self.turn_on),
                "muteGroupMentions": flag(self.mute_group_mentions),
                "hideUnreadStatus": flag(!self.show_counter),
                "hideMentionStatus": flag(!self.show_mentions),
                "desktopNotifications": self.desktop.as_str(),
                "audioNotificationValue": self.sound,
                "mobilePushNotifications": self.mobile.as_str(),
                "emailNotifications": self.email.as_str(),
            }
        })
    }
}

/// The server's custom sounds (administrator data), at most about 1,000.
pub async fn custom_sounds(rest: RestClient) -> Result<Vec<CustomSound>> {
    let mut out = Vec::new();
    let mut offset = 0;
    loop {
        let page = rest
            .custom_sounds_list("", &rocketchat::rest::admin::Page::new(offset, 100))
            .await?;
        let more = page.has_more() && page.raw_len > 0;
        offset += page.raw_len as u64;
        out.extend(page.items);
        if !more || out.len() > 1000 {
            return Ok(out);
        }
    }
}

pub async fn save_notifications(
    rest: RestClient,
    rid: String,
    prefs: NotificationPrefs,
) -> Result<()> {
    rest.post_ok("rooms.saveNotification", &prefs.payload(&rid))
        .await
}

// ---- room settings, members, invites -------------------------------------------

pub use rustket_core::room_admin::{
    Call, INVITE_DAYS, INVITE_DAYS_OPTIONS, INVITE_MAX_USES, INVITE_MAX_USES_OPTIONS, Invite,
    Locked, Role, RoomSettings, SYSTEM_MESSAGE_TYPES, UserAction, find_or_create_invite,
    invite_users, run_call, save_room_settings, set_archived, user_action_call,
};

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use rocketchat::models::{RoomType, lenient};

    /// A search page with a refused and a dropped message still counts
    /// them: the next page starts after them and a full page has more.
    #[test]
    fn search_pages_by_what_the_server_sent() {
        let m = |id: &str| Message {
            id: id.into(),
            ..Default::default()
        };
        let sent = Paginated {
            items: (0..PAGE - 2).map(|i| m(&i.to_string())).collect(),
            count: PAGE,
            offset: 0,
            total: 0,
            raw_len: PAGE as usize,
            refused: 1,
            dropped: 1,
        };
        let p = search_page(sent, 50);
        assert_eq!(p.raw_len, PAGE as usize);
        assert_eq!((p.refused, p.dropped), (1, 1));
        assert!(p.total > 50 + PAGE, "a full page has more");
        assert_eq!(p.items.len(), PAGE as usize - 2);
    }

    /// A client whose server answers `bodies` in turn, one per connection,
    /// and the request lines it was sent. An element past 16 KiB is refused
    /// by the record transport.
    async fn serve(bodies: Vec<String>) -> (RestClient, tokio::task::JoinHandle<Vec<String>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let mut lines = Vec::new();
            for body in bodies {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut head = Vec::new();
                let mut chunk = [0u8; 4096];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    let n = sock.read(&mut chunk).await.unwrap();
                    assert!(n > 0);
                    head.extend_from_slice(&chunk[..n]);
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                lines.push(head.lines().next().unwrap().to_owned());
                let answer = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                sock.write_all(answer.as_bytes()).await.unwrap();
            }
            lines
        });
        let tls = rocketchat::TlsConfig::new().build().unwrap();
        let url = rocketchat::ServerUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap();
        let config = rocketchat::rest::RestConfig {
            element_weight_cap: 16 << 10,
            ..Default::default()
        };
        let rest = RestClient::with_config(url, &tls, config).unwrap();
        (rest, server)
    }

    /// The page the panel read before the record transport: the whole body,
    /// then each element of the list under `key` on its own.
    fn whole_body<T: serde::de::DeserializeOwned>(body: &str, key: &str) -> Paginated<T> {
        let v: Value = serde_json::from_str(body).unwrap();
        let num = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
        let c = lenient::counted::<T>(v[key].clone());
        Paginated {
            items: c.items,
            count: num("count"),
            offset: num("offset"),
            total: num("total"),
            raw_len: c.raw_len,
            refused: c.refused,
            dropped: c.dropped,
        }
    }

    const ROOM_MEMBERS: &str =
        include_str!("../../../../rocketchat/tests/fixtures/room_members.json");
    const CHANNELS_MEMBERS: &str =
        include_str!("../../../../rocketchat/tests/fixtures/channels_members.json");
    const CHANNELS_FILES: &str =
        include_str!("../../../../rocketchat/tests/fixtures/channels_files.json");

    /// The members, files and custom sounds readers send the requests the
    /// panel has always sent (path, every parameter, in order) and show the
    /// rows and numbers of an ordinary answer as the whole-body read did.
    #[tokio::test]
    async fn panel_lists_send_the_same_requests() {
        let sounds = json!({"sounds": [{"_id": "s1", "name": "ding", "extension": "mp3"}],
                            "count": 1, "offset": 0, "total": 1, "success": true})
        .to_string();
        let bodies = [
            ROOM_MEMBERS,
            CHANNELS_MEMBERS,
            CHANNELS_FILES,
            CHANNELS_FILES,
        ];
        let (rest, server) = serve(
            bodies
                .iter()
                .map(|b| (*b).to_owned())
                .chain([sounds])
                .collect(),
        )
        .await;
        let m = members(
            rest.clone(),
            RoomType::Channel,
            "R".into(),
            " bo ".into(),
            true,
            25,
        )
        .await
        .unwrap();
        assert!(!m.items.is_empty());
        assert_eq!(m, whole_body(ROOM_MEMBERS, "members"));
        let m = members(
            rest.clone(),
            RoomType::Direct,
            "D".into(),
            String::new(),
            false,
            0,
        )
        .await
        .unwrap();
        assert!(!m.items.is_empty());
        assert_eq!(m, whole_body(CHANNELS_MEMBERS, "members"));
        let f = files(
            rest.clone(),
            RoomType::Channel,
            "R".into(),
            Some("image"),
            " cat ".into(),
            25,
        )
        .await
        .unwrap();
        assert_eq!(f.items.len(), 2);
        assert_eq!(f, whole_body(CHANNELS_FILES, "files"));
        let f = files(
            rest.clone(),
            RoomType::Private,
            "G".into(),
            None,
            String::new(),
            0,
        )
        .await
        .unwrap();
        assert_eq!(f, whole_body(CHANNELS_FILES, "files"));
        let s = custom_sounds(rest).await.unwrap();
        assert_eq!(
            s.iter()
                .map(|s| (s.id.as_str(), s.name.as_str()))
                .collect::<Vec<_>>(),
            [("s1", "ding")]
        );
        // The lines the whole-body readers sent; custom sounds now name
        // `count` before `offset` (`admin::Page`), the same parameters.
        assert_eq!(
            server.await.unwrap(),
            [
                "GET /api/v1/rooms.membersOrderedByRole?roomId=R&offset=25&count=25&filter=bo&status%5B%5D=online HTTP/1.1",
                "GET /api/v1/im.members?roomId=D&offset=0&count=25 HTTP/1.1",
                "GET /api/v1/channels.files?roomId=R&offset=25&count=25&sort=%7B%22uploadedAt%22%3A-1%7D&name=cat&typeGroup=image&onlyConfirmed=true HTTP/1.1",
                "GET /api/v1/groups.files?roomId=G&offset=0&count=25&sort=%7B%22uploadedAt%22%3A-1%7D&onlyConfirmed=true HTTP/1.1",
                "GET /api/v1/custom-sounds.list?count=100&offset=0 HTTP/1.1",
            ]
        );
    }

    #[test]
    fn notification_prefs_roundtrip() {
        let sub: Subscription = serde_json::from_value(json!({
            "_id": "s", "rid": "r", "name": "n", "t": "c", "u": {"_id": "u"},
            "disableNotifications": false, "hideMentionStatus": true,
            "audioNotificationValue": "none", "muteGroupMentions": true,
            "desktopNotifications": "mentions", "desktopPrefOrigin": "subscription",
            "emailNotifications": "nothing", "emailPrefOrigin": "user",
            "mobilePushNotifications": "all"
        }))
        .unwrap();
        let p = NotificationPrefs::from_subscription(&sub);
        assert!(p.turn_on && p.mute_group_mentions && p.show_counter && !p.show_mentions);
        assert_eq!(p.desktop, Alert::Mentions);
        assert_eq!(p.email, Alert::Default, "origin user is not the room's");
        assert_eq!(p.mobile, Alert::Default, "no origin");
        assert_eq!(
            p.payload("r"),
            json!({"roomId": "r", "notifications": {
                "disableNotifications": "0", "muteGroupMentions": "1",
                "hideUnreadStatus": "0", "hideMentionStatus": "1",
                "desktopNotifications": "mentions", "audioNotificationValue": "none",
                "mobilePushNotifications": "default", "emailNotifications": "default"
            }})
        );
    }

    #[test]
    fn alert_from_sub() {
        assert_eq!(
            Alert::from_sub(Some("subscription"), Some("all")),
            Alert::All
        );
        assert_eq!(Alert::from_sub(None, Some("all")), Alert::Default);
    }
}
