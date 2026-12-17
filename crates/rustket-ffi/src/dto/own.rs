//! The user's own status as the phone reads and sets it
//! (`Account.status_options`, `set_status`, `set_custom_status`,
//! `set_status_text`, `keep_status`).
//!
//! Built from the core's rules (`rustket_core::own_status`). Every string is
//! bounded where its record is built: a custom status's name as a label of
//! at most 300 characters, its id against 255 bytes (a longer one is left
//! out, never cut), at most [`MAX_CUSTOM`] of them; the recent texts are
//! the config's, at most five, each at most [`own_status::MAX_TEXT`]
//! characters (a longer one is left out). The texts are the user's: no
//! `Debug` here prints them.

use std::fmt;

use rocketchat::models::{CustomUserStatus, UserStatus};
use rustket_core::Workspace;
use rustket_core::own_status;

use super::account::PresenceStatus;
use super::text::{MAX_ID_LEN, MAX_LABEL, label};

/// Most custom statuses `StatusOptions` lists.
pub(crate) const MAX_CUSTOM: usize = 100;

/// What can be chosen for the own status now (`Account.status_options`).
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct StatusOptions {
    /// A write can be sent now: signed in, the first load of this sign-in
    /// applied, a client to send with and the app not suspended. When
    /// false the writes answer `NotConnected` (or `NotSignedIn`,
    /// `CleartextNotAllowed`).
    pub can_send: bool,
    /// The statuses offered on this server, in menu order: online, away,
    /// busy, and `Offline` ("Invisible") where the server allows it.
    pub offered: Vec<PresenceStatus>,
    /// The status the user chose (the radio button that is on); `None`
    /// when it is not known (no chosen status and shown offline).
    pub chosen: Option<PresenceStatus>,
    /// The server's custom statuses this user may pick, by name; none
    /// without `text_allowed`, no invisible ones where invisible is not
    /// offered.
    pub custom: Vec<CustomStatus>,
    /// The server lets users set a status text.
    pub text_allowed: bool,
    /// The longest status text: 120 UTF-16 code units (Kotlin's
    /// `String.length`, Swift's `utf16.count`), as the server counts.
    pub text_max: u32,
    /// The server clears statuses itself (Rocket.Chat 8.6 or later): "Clear
    /// after" may be offered. When false any `StatusClear` with a time is
    /// `Unsupported`.
    pub clear_after: bool,
    /// The texts used last on this device (all accounts), newest first, at
    /// most five.
    pub recent_texts: Vec<String>,
}

impl fmt::Debug for StatusOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StatusOptions")
            .field("can_send", &self.can_send)
            .field("offered", &self.offered)
            .field("chosen", &self.chosen)
            .field("custom", &self.custom)
            .field("text_allowed", &self.text_allowed)
            .field("text_max", &self.text_max)
            .field("clear_after", &self.clear_after)
            .field("recent_texts", &self.recent_texts.len())
            .finish()
    }
}

/// A custom status of the server (`custom-user-status.list`): a status with
/// its name as the text.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct CustomStatus {
    /// Pass it to `Account.set_custom_status`.
    pub id: String,
    /// On one line, at most 300 characters (a longer one ends with `…`).
    pub name: String,
    pub status: PresenceStatus,
}

impl fmt::Debug for CustomStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CustomStatus")
            .field("id", &self.id)
            .field("name_chars", &self.name.chars().count())
            .field("status", &self.status)
            .finish()
    }
}

/// When a status set now clears itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum StatusClear {
    /// It does not: any expiry the status had goes.
    Never,
    /// After a preset; `Today` and `ThisWeek` end at midnight at
    /// `utc_offset_min` (the device's current offset from UTC in minutes,
    /// east positive: +420 for UTC+7).
    After {
        after: ClearAfter,
        utc_offset_min: i32,
    },
    /// At `at_ms` (Unix ms), which must lie in the future.
    At { at_ms: i64 },
    /// When the current status clears (`Me.status_expires_at_ms`), or never
    /// when it does not: the default for a text change.
    Current,
}

/// "Clear after" presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum ClearAfter {
    Min30,
    Hour1,
    Hour4,
    /// At the next midnight.
    Today,
    /// At midnight before the next Monday.
    ThisWeek,
}

impl From<ClearAfter> for rustket_core::quiet::ClearAfter {
    fn from(c: ClearAfter) -> Self {
        match c {
            ClearAfter::Min30 => Self::Min30,
            ClearAfter::Hour1 => Self::Hour1,
            ClearAfter::Hour4 => Self::Hour4,
            ClearAfter::Today => Self::Today,
            ClearAfter::ThisWeek => Self::ThisWeek,
        }
    }
}

impl From<PresenceStatus> for UserStatus {
    fn from(s: PresenceStatus) -> Self {
        match s {
            PresenceStatus::Online => Self::Online,
            PresenceStatus::Away => Self::Away,
            PresenceStatus::Busy => Self::Busy,
            PresenceStatus::Offline => Self::Offline,
        }
    }
}

/// The custom statuses of `ws` as `StatusOptions.custom` lists them: by
/// name, then id; one with an id longer than 255 bytes, an empty name or a
/// status this version does not know is left out; at most [`MAX_CUSTOM`].
pub(crate) fn custom_statuses(ws: &Workspace) -> Vec<CustomStatus> {
    let mut all: Vec<_> = own_status::offered_custom(ws)
        .into_iter()
        .filter(|c| usable(c))
        .map(|c| (label(&c.name, MAX_LABEL), c))
        .filter(|(name, _)| !name.is_empty())
        .collect();
    all.sort_by(|(a, x), (b, y)| a.cmp(b).then_with(|| x.id.cmp(&y.id)));
    all.into_iter()
        .take(MAX_CUSTOM)
        .map(|(name, c)| CustomStatus {
            id: c.id.clone(),
            name,
            status: c.status_type.into(),
        })
        .collect()
}

/// Whether custom status `c` may be listed and set: an id of at most 255
/// bytes and a status this version knows (its name is tested by the
/// caller's label).
pub(crate) fn usable(c: &CustomUserStatus) -> bool {
    !c.id.is_empty() && c.id.len() <= MAX_ID_LEN && c.status_type != UserStatus::Unknown
}

/// The recent texts of the config as `StatusOptions.recent_texts` lists
/// them: at most five, a text longer than [`own_status::MAX_TEXT`]
/// UTF-16 code units, blank or with a line break left out.
pub(crate) fn recent_texts(recent: &[String]) -> Vec<String> {
    recent
        .iter()
        .filter(|t| {
            t.len() <= own_status::MAX_TEXT * 4
                && t.encode_utf16().count() <= own_status::MAX_TEXT
                && !t.trim().is_empty()
                && !t.contains(['\n', '\r'])
        })
        .take(own_status::MAX_RECENT)
        .cloned()
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use rustket_core::Change;
    use serde_json::json;

    fn ws() -> Workspace {
        let mut ws = Workspace::new();
        ws.apply_me(serde_json::from_value(json!({"_id": "me", "username": "me"})).unwrap());
        ws
    }

    /// Ids over 255 bytes, empty names and unknown types are left out, the
    /// names are labels, the order is by name, at most 100.
    #[test]
    fn custom_statuses_are_bounded() {
        let mut ws = ws();
        let mut add = |id: String, name: String, ty: &str| {
            ws.apply_custom_status(
                Change::Inserted,
                serde_json::from_value(json!({"_id": id, "name": name, "statusType": ty})).unwrap(),
            );
        };
        add("long".repeat(70), "Long id".into(), "busy");
        add("empty".into(), "  ".into(), "busy");
        add("odd".into(), "Odd".into(), "nonsense");
        add("big".into(), "A".repeat(5000), "away");
        for i in 0..150 {
            add(format!("c{i:03}"), format!("Status {i:03}"), "online");
        }
        let custom = custom_statuses(&ws);
        assert_eq!(custom.len(), MAX_CUSTOM);
        assert!(custom.iter().all(|c| c.id.len() <= MAX_ID_LEN));
        assert!(custom.iter().all(|c| c.name.chars().count() <= MAX_LABEL));
        assert_eq!(custom[0].id, "big");
        assert!(custom[0].name.ends_with('…'));
        assert_eq!(custom[1].name, "Status 000");
        assert!(!custom.iter().any(|c| c.id == "odd" || c.id == "empty"));
    }

    #[test]
    fn recent_texts_are_bounded() {
        let recent: Vec<String> = [
            "a",
            &"x".repeat(121),
            &"😀".repeat(61),
            "b\nc",
            " ",
            "d",
            "e",
            "f",
            "g",
            "h",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        assert_eq!(recent_texts(&recent), ["a", "d", "e", "f", "g"]);
    }

    #[test]
    fn debug_shows_no_text() {
        let o = StatusOptions {
            can_send: true,
            offered: vec![PresenceStatus::Online],
            chosen: None,
            custom: vec![CustomStatus {
                id: "c1".into(),
                name: "secret-name".into(),
                status: PresenceStatus::Busy,
            }],
            text_allowed: true,
            text_max: 120,
            clear_after: true,
            recent_texts: vec!["secret-text".into()],
        };
        let shown = format!("{o:?}");
        assert!(!shown.contains("secret"), "{shown}");
    }
}
