//! The user's own status as the phone reads and sets it
//! (`Account.status_options`, `set_status`, `set_custom_status`,
//! `set_status_text`, `keep_status`), the own profile
//! (`Account.profile`, `check_profile`, `save_profile`), and the change of
//! the own e-mail address and password (`Account.password_policy`,
//! `check_password`, `change_password`, `change_email`).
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

/// The user's own profile (`Account.profile`): what it holds and what the
/// server lets the user change. Every string is bounded where the record is
/// built; its `Debug` prints lengths and states, never a value.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct OwnProfile {
    /// A write can be sent now (as `StatusOptions.can_send`).
    pub can_send: bool,
    /// The full name: a label of at most 300 characters, no limit of its own.
    pub name: ProfileField,
    /// At most 120 characters.
    pub nickname: ProfileField,
    /// Keeps its line breaks; at most 260 characters.
    pub bio: ProfileField,
    /// Shown, not changed here; `None` without one or when it is longer
    /// than 255 bytes (never cut).
    pub username: Option<String>,
    /// The first address; `None` without one or when it is longer than 255
    /// bytes (never cut). Shown, not changed here.
    pub email: Option<OwnEmail>,
    pub avatar: AvatarRights,
    /// Whether the e-mail address and the password may change on this server
    /// (`Account.change_email`, `change_password`).
    pub credentials: CredentialRights,
    /// Whether the user may delete the own account, and what confirms it
    /// (`Account.delete_own_account`). Show the entry also when
    /// `deletion.allowed` is false, saying that the workspace's
    /// administrators delete accounts; the call is refused then with
    /// nothing sent.
    pub deletion: AccountDeletion,
}

impl fmt::Debug for OwnProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OwnProfile")
            .field("can_send", &self.can_send)
            .field("name", &self.name)
            .field("nickname", &self.nickname)
            .field("bio", &self.bio)
            .field("username_len", &self.username.as_ref().map(String::len))
            .field("email", &self.email)
            .field("avatar", &self.avatar)
            .field("credentials", &self.credentials)
            .field("deletion", &self.deletion)
            .finish()
    }
}

/// A field of the own profile.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct ProfileField {
    /// The value as shown (one line for the name and the nickname; the bio
    /// keeps its line breaks). Passed back unchanged in `ProfileEdits` it
    /// counts as untouched.
    pub value: String,
    pub state: FieldState,
    /// The longest value the facade sends, in UTF-16 code units (Kotlin's
    /// `String.length`) of the trimmed text, as the server counts; `None`: no
    /// limit of its own.
    pub max_chars: Option<u32>,
}

impl fmt::Debug for ProfileField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProfileField")
            .field("value_chars", &self.value.chars().count())
            .field("state", &self.state)
            .field("max_chars", &self.max_chars)
            .finish()
    }
}

/// Whether a field of the own profile can be changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FieldState {
    Editable,
    /// The server does not let users change it (its settings).
    Locked,
    /// The stored value is longer than this version keeps or sends: shown
    /// cut, never sent back, and it cannot be replaced from here.
    Cut,
}

/// The own e-mail address.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct OwnEmail {
    pub address: String,
    pub verified: bool,
}

impl fmt::Debug for OwnEmail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OwnEmail")
            .field("address_len", &self.address.len())
            .field("verified", &self.verified)
            .finish()
    }
}

/// Whether the own avatar may change, and how large a picture may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct AvatarRights {
    /// `Accounts_AllowUserAvatarChange`: `set_avatar` and `reset_avatar`.
    pub change: bool,
    /// The largest file `set_avatar` takes, in bytes: the server's
    /// `FileUpload_MaxFileSize`, at most 16 MiB (the facade reads the file
    /// into memory).
    pub max_bytes: u64,
}

/// Whether the e-mail address and the password may change, and the second
/// factor such a change would need.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CredentialRights {
    /// `Locked` when the server does not let users change it.
    pub email: FieldState,
    /// `Locked` also when the user has no password on this server (signed
    /// in only through another service).
    pub password: FieldState,
    pub factor: CredentialFactor,
}

/// Whether the user may delete the own account, and what the person types to
/// confirm it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct AccountDeletion {
    /// The server lets users delete their account
    /// (`Accounts_AllowDeleteOwnAccount`, off by default). When false its
    /// administrators do it.
    pub allowed: bool,
    pub confirm: DeletionConfirm,
}

/// What confirms the deletion of the own account: the `secret` of
/// `Account.delete_own_account`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum DeletionConfirm {
    /// The current password (also while it is not known whether the user
    /// has one).
    Password,
    /// The own user name: the user has no password on this server (signed
    /// in only through another service).
    Username,
}

/// How `Account.delete_own_account` ended. Its `Debug` prints counts, never
/// a room's name.
#[derive(Clone, PartialEq, Eq, uniffi::Enum)]
pub enum DeletionOutcome {
    /// The account is gone on the server and signed out on this device.
    Deleted,
    /// Nothing was deleted: the user is the last owner of rooms. Show them
    /// and call again with `relinquish` true when the person goes on.
    /// Names are labels of at most 300 characters, at most 20 in each list;
    /// each count is of the rooms its list leaves out: past the 20, or with
    /// a name that has nothing to show. Always say that rooms are deleted
    /// when `removed` is not empty or `more_removed` is not 0. All empty and
    /// 0: the server did not name the rooms, or named more than the app
    /// reads; say so without a list.
    LastOwner {
        /// Rooms another member becomes the owner of.
        new_owner: Vec<String>,
        more_new_owner: u32,
        /// Rooms that are deleted, with their messages.
        removed: Vec<String>,
        more_removed: u32,
    },
}

impl fmt::Debug for DeletionOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Deleted => f.write_str("Deleted"),
            Self::LastOwner {
                new_owner,
                more_new_owner,
                removed,
                more_removed,
            } => f
                .debug_struct("LastOwner")
                .field("new_owner", &new_owner.len())
                .field("more_new_owner", more_new_owner)
                .field("removed", &removed.len())
                .field("more_removed", more_removed)
                .finish(),
        }
    }
}

/// Most room names in each list of `DeletionOutcome::LastOwner`.
const MAX_OWNER_ROOMS: usize = 20;

impl DeletionOutcome {
    /// The server's last-owner answer; `None` for any other error. A name is
    /// read only as far as its label goes.
    pub(crate) fn last_owner(e: &rocketchat::Error) -> Option<Self> {
        if !e.is_last_owner() {
            return None;
        }
        let details = match e {
            rocketchat::Error::Api { details, .. } => details.as_ref(),
            _ => None,
        };
        let names = |key: &str| -> (Vec<String>, u32) {
            let (mut out, mut more) = (Vec::new(), 0u32);
            let all = details.and_then(|d| d.get(key)).and_then(|v| v.as_array());
            for name in all.into_iter().flatten() {
                let name = name
                    .as_str()
                    .filter(|_| out.len() < MAX_OWNER_ROOMS)
                    .map(|n| label(n, MAX_LABEL))
                    .filter(|n| !n.is_empty());
                match name {
                    Some(n) => out.push(n),
                    None => more = more.saturating_add(1),
                }
            }
            (out, more)
        };
        let (new_owner, more_new_owner) = names("shouldChangeOwner");
        let (removed, more_removed) = names("shouldBeRemoved");
        Some(Self::LastOwner {
            new_owner,
            more_new_owner,
            removed,
            more_removed,
        })
    }
}

/// The second factor a change of the e-mail address or the password needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum CredentialFactor {
    /// None: two-factor authentication is off on the server.
    None,
    /// The current password.
    Password,
    /// A code of the user's authenticator app.
    Totp,
    /// A code the server mails.
    Email,
}

impl From<rustket_core::profile::Factor> for CredentialFactor {
    fn from(f: rustket_core::profile::Factor) -> Self {
        use rustket_core::profile::Factor;
        match f {
            Factor::None => Self::None,
            Factor::Password => Self::Password,
            Factor::Totp => Self::Totp,
            Factor::Email => Self::Email,
        }
    }
}

/// Edits of the own profile (`Account.check_profile`, `save_profile`).
/// `None`, or the value `OwnProfile` shows passed back unchanged: untouched.
/// A value is trimmed before it is compared and sent.
#[derive(Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct ProfileEdits {
    #[uniffi(default)]
    pub name: Option<String>,
    #[uniffi(default)]
    pub nickname: Option<String>,
    #[uniffi(default)]
    pub bio: Option<String>,
}

impl fmt::Debug for ProfileEdits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let len = |s: &Option<String>| s.as_ref().map(String::len);
        f.debug_struct("ProfileEdits")
            .field("name_len", &len(&self.name))
            .field("nickname_len", &len(&self.nickname))
            .field("bio_len", &len(&self.bio))
            .finish()
    }
}

/// The checks of `ProfileEdits` (`Account.check_profile`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ProfileCheck {
    pub name: Option<FieldError>,
    pub nickname: Option<FieldError>,
    pub bio: Option<FieldError>,
    /// `save_profile` would send something (when no field has an error).
    pub changes: bool,
}

/// Why a field of `ProfileEdits` cannot be saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FieldError {
    /// The name is empty.
    Required,
    /// The name contains `<`, `>`, `\` or `/`.
    NameChars,
    /// Longer than `max` characters.
    TooLong { max: u32 },
    /// The field changed, but it is `Locked` or `Cut`.
    Locked,
}

/// The server's password policy as a form shows it
/// (`Account.password_policy`): the rules a new password must meet, none
/// when the policy is off.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PasswordPolicy {
    pub rules: Vec<PasswordRule>,
}

/// One rule of the password policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum PasswordRule {
    /// At least `min` characters.
    MinLength { min: u32 },
    /// At most `max` characters.
    MaxLength { max: u32 },
    /// No character more than `max` times in a row.
    MaxRepeating { max: u32 },
    /// A lower-case letter (a to z).
    Lowercase,
    /// An upper-case letter (A to Z).
    Uppercase,
    /// A digit.
    Number,
    /// A character that is neither a letter or digit of ASCII nor white space.
    Special,
}

impl From<rustket_core::profile::PolicyRule> for PasswordRule {
    fn from(r: rustket_core::profile::PolicyRule) -> Self {
        use rustket_core::profile::PolicyRule as R;
        let n = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        match r {
            R::MinLength(min) => Self::MinLength { min: n(min) },
            R::MaxLength(max) => Self::MaxLength { max: n(max) },
            R::MaxRepeating(max) => Self::MaxRepeating { max: n(max) },
            R::Lowercase => Self::Lowercase,
            R::Uppercase => Self::Uppercase,
            R::Number => Self::Number,
            R::Special => Self::Special,
        }
    }
}

impl From<&rustket_core::profile::PasswordPolicy> for PasswordPolicy {
    /// The rules of an enabled policy; none of a policy that is off.
    fn from(p: &rustket_core::profile::PasswordPolicy) -> Self {
        let rules = if p.enabled {
            p.rules.iter().copied().map(PasswordRule::from).collect()
        } else {
            Vec::new()
        };
        Self { rules }
    }
}

/// A new password checked for a form (`Account.check_password`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PasswordCheck {
    /// A policy is kept for this sign-in (`password_policy` read it): only
    /// then are the rules checked here and by `change_password`.
    pub policy_known: bool,
    /// The rules of the kept policy the password does not meet.
    pub unmet: Vec<PasswordRule>,
    /// The confirmation differs from the password.
    pub mismatch: bool,
    /// The password is empty.
    pub empty: bool,
    /// The password is longer than `change_password` sends (1024 bytes
    /// of UTF-8).
    pub too_long: bool,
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

    /// No value of the own profile or of its edits reaches a `Debug`
    /// output: lengths and states only.
    #[test]
    fn profile_debug_shows_no_values() {
        let field = |v: &str| ProfileField {
            value: v.into(),
            state: FieldState::Editable,
            max_chars: Some(120),
        };
        let p = OwnProfile {
            can_send: true,
            name: field("secret-name"),
            nickname: field("secret-nick"),
            bio: field("secret-bio"),
            username: Some("secret-user".into()),
            email: Some(OwnEmail {
                address: "secret@mail.example".into(),
                verified: true,
            }),
            avatar: AvatarRights {
                change: true,
                max_bytes: 10,
            },
            credentials: CredentialRights {
                email: FieldState::Locked,
                password: FieldState::Editable,
                factor: CredentialFactor::Password,
            },
            deletion: AccountDeletion {
                allowed: false,
                confirm: DeletionConfirm::Password,
            },
        };
        let edits = ProfileEdits {
            name: Some("secret-a".into()),
            nickname: Some("secret-b".into()),
            bio: None,
        };
        for shown in [format!("{p:?}"), format!("{p:#?}"), format!("{edits:?}")] {
            assert!(!shown.contains("secret"), "{shown}");
        }
        assert!(format!("{p:?}").contains("Locked"));
    }

    fn last_owner(details: serde_json::Value) -> DeletionOutcome {
        let e = rocketchat::Error::Api {
            status: 400,
            error: Some("[user-last-owner]".into()),
            error_type: Some("user-last-owner".into()),
            message: None,
            details: Some(details),
        };
        DeletionOutcome::last_owner(&e).unwrap()
    }

    /// The rooms of a last-owner answer: at most 20 names in each list, each
    /// a label, the rest counted by its own list, a nameless one too, so
    /// that rooms to be deleted never hide behind the others; details of
    /// another shape list nothing.
    #[test]
    fn last_owner_rooms_are_bounded() {
        let names = |p: &str, n: usize| (0..n).map(|i| format!("{p}{i}")).collect::<Vec<_>>();
        let rooms = |new_owner, more_new_owner, removed, more_removed| DeletionOutcome::LastOwner {
            new_owner,
            more_new_owner,
            removed,
            more_removed,
        };
        let r = last_owner(json!({
            "shouldChangeOwner": names("c", 25), "shouldBeRemoved": names("r", 2)
        }));
        assert_eq!(r, rooms(names("c", 20), 5, names("r", 2), 0));
        let r = last_owner(json!({
            "shouldChangeOwner": names("c", 20), "shouldBeRemoved": names("r", 300)
        }));
        assert_eq!(r, rooms(names("c", 20), 0, names("r", 20), 280));
        assert_eq!(
            last_owner(json!({"shouldChangeOwner": [], "shouldBeRemoved": [" "]})),
            rooms(Vec::new(), 0, Vec::new(), 1)
        );
        let r = last_owner(json!({
            "shouldChangeOwner": ["  \n ", 7, "x".repeat(1 << 20)],
            "shouldBeRemoved": ["a\u{202e}\nb"]
        }));
        assert!(!format!("{r:?}").contains("xx"));
        let DeletionOutcome::LastOwner { new_owner, .. } = &r else {
            panic!("{r:?}")
        };
        assert_eq!(new_owner[0].chars().count(), MAX_LABEL);
        assert_eq!(r, rooms(new_owner.clone(), 2, vec!["a b".to_owned()], 0));
        let nothing = rooms(Vec::new(), 0, Vec::new(), 0);
        assert_eq!(last_owner(json!("x")), nothing);
        assert_eq!(last_owner(json!({"shouldChangeOwner": "x"})), nothing);
    }
}
