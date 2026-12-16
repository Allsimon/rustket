//! What the composer suggests while the user types: the records of
//! `Room.suggest` and `apply_suggestion`, the UTF-16 border of their
//! offsets, and the bounds of what the suggestions are made from.
//!
//! The rules are the core's (`rustket_core::compose::suggest`, the
//! desktop's composer): the trigger at the cursor, the local matches, the
//! server's additions merged after them, the completion of the token. Here
//! the text is read only around the cursor (one pass to the cursor to turn
//! its UTF-16 offset into bytes, then the token), and every string a member
//! of a server can make long is bounded before the core's functions read it
//! and again where a record is built.
//!
//! The text, the query and the names of an answer are the user's: no
//! `Debug` here prints them.

use std::fmt;

use rocketchat::ServerUrl;
use rocketchat::models::{RoomSummary, RoomType, SlashCommand, UserSummary};
use rustket_core::compose::suggest::{self as core, Item, Trigger, TriggerKind};
use rustket_core::emoji::ResolvedEmoji;

use super::account::PresenceStatus;
use super::rich::MAX_URL_LEN;
use super::room_list::{AVATAR_PX, RoomKind};
use super::text::{MAX_ID_LEN, MAX_LABEL, MAX_LINE, label};

/// The longest token (`@name`, `:code`, `/command`, the trigger character
/// included) a suggestion is looked for, in characters.
pub(crate) const MAX_TOKEN_CHARS: usize = 256;

/// The most records of the server's answer to a query that are read.
pub(crate) const MAX_REMOTE: usize = 50;

/// The most commands of `commands.list` the account keeps.
pub(crate) const MAX_COMMANDS: usize = 500;

/// The longest i18n key of a command's text passed to a host, in bytes.
const MAX_TEXT_KEY: usize = 128;

/// The most permissions of one command that are kept.
const MAX_COMMAND_PERMISSIONS: usize = 32;

/// What a suggestion list completes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SuggestKind {
    /// `@`: people (the room's members first, then the server's), `@all`
    /// and `@here` where the user may use them.
    User,
    /// `#`: channels and private groups.
    Room,
    /// `:` and at least two characters: emoji, the server's own first.
    Emoji,
    /// `/` at the very start of the text: the slash commands the user may
    /// run in the room.
    Command,
}

/// The suggestions for the token at the cursor (`Room.suggest`).
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct Suggestions {
    pub kind: SuggestKind,
    /// The token to replace, `start..end`, in UTF-16 code units of the text
    /// passed (from its trigger character to the end of the word): pass
    /// them to `apply_suggestion` with the item tapped.
    pub start: u32,
    pub end: u32,
    /// At most 10, best first. May be empty (nothing matches, or not yet).
    pub items: Vec<Suggestion>,
    /// The server may add to this list: call `suggest` again with
    /// `ask_server` after the pause (`suggest_delay_ms`) when the text and
    /// the cursor did not change meanwhile.
    pub pending: bool,
}

/// The texts and names are the user's: only the kind and the counts.
impl fmt::Debug for Suggestions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Suggestions")
            .field("kind", &self.kind)
            .field("start", &self.start)
            .field("end", &self.end)
            .field("items", &self.items)
            .field("pending", &self.pending)
            .finish()
    }
}

/// One row of a suggestion list.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct Suggestion {
    /// What replaces the token (`@username`, `@all`, `#room`, `:code:`,
    /// `/command`): pass it to `apply_suggestion`. Never cut: an item whose
    /// replacement would be longer than 256 bytes is left out.
    pub insert: String,
    /// The row's first line, on one line, at most 300 characters: a
    /// person's name as the room list names people (the real name when the
    /// account shows real names and the person has one, else the user
    /// name), `@all`/`@here`, a room's name, an emoji's `:code:`, a
    /// command's `/command`, followed by its parameters' hint when the hint
    /// is text (`#channel`), not a key (then `hint_key`).
    pub title: String,
    /// The row's second line, if any: a person's `@username`; for an emoji
    /// found by another of its names that name (`:alias:`); a command's
    /// description when it is text, not a key (then `subtitle_key`; one
    /// line, at most 1,000 characters).
    pub subtitle: Option<String>,
    /// A command's parameters' hint when the server sends an i18n key
    /// (Rocket.Chat's own commands do: `your_message_optional`), at most
    /// 128 bytes (a longer one is left out); `None` for every other row.
    /// The host shows its translation of `room_composer.cmd.<key>` after
    /// the title when its strings have one (the generated mobile strings
    /// can take the desktop's), and nothing otherwise.
    pub hint_key: Option<String>,
    /// A command's description when the server sends an i18n key
    /// (`Slash_Gimme_Description`), at most 128 bytes; `None` for every
    /// other row. The host shows its translation of
    /// `room_composer.cmd.<key>` as the second line when its strings have
    /// one, and nothing otherwise.
    pub subtitle_key: Option<String>,
    pub icon: SuggestIcon,
}

/// Only the kind of icon and the length of the replacement.
impl fmt::Debug for Suggestion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Suggestion")
            .field("insert_chars", &self.insert.chars().count())
            .field("icon", &self.icon)
            .finish_non_exhaustive()
    }
}

/// What a suggestion row shows at its start.
#[derive(Clone, PartialEq, Eq, uniffi::Enum)]
pub enum SuggestIcon {
    /// A person: their avatar (`Account.fetch_asset`) with their presence.
    User {
        avatar_url: String,
        status: PresenceStatus,
    },
    /// `@all` or `@here`: a group icon (the host's own hint text: "notify
    /// everyone in the room", "notify those online").
    Broad,
    /// A room: its kind's icon, or its avatar (`Account.fetch_asset`;
    /// empty when the room is not known by id).
    Room { kind: RoomKind, avatar_url: String },
    /// A Unicode emoji: show the glyph.
    Emoji { glyph: String },
    /// A custom emoji of the server: its picture (`Account.fetch_asset`,
    /// as the timeline's custom emoji).
    CustomEmoji { url: String },
    /// A slash command.
    Command,
}

/// The variant only: addresses carry names.
impl fmt::Debug for SuggestIcon {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::User { .. } => "User",
            Self::Broad => "Broad",
            Self::Room { .. } => "Room",
            Self::Emoji { .. } => "Emoji",
            Self::CustomEmoji { .. } => "CustomEmoji",
            Self::Command => "Command",
        })
    }
}

/// The text after a suggestion was applied (`apply_suggestion`).
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct TextEdit {
    pub text: String,
    /// Where the cursor goes, in UTF-16 code units: after the inserted
    /// item and the space that follows it.
    pub cursor: u32,
}

/// The text is the user's: only its length.
impl fmt::Debug for TextEdit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextEdit")
            .field("text_chars", &self.text.chars().count())
            .field("cursor", &self.cursor)
            .finish()
    }
}

/// Replaces `text`'s token `start..end` (UTF-16 code units, as
/// `Suggestions.start` and `end`) with `insert` (`Suggestion.insert`) and a
/// space, unless a space follows already, as the desktop's composer does;
/// the cursor goes after the space. Offsets inside a surrogate pair or past
/// the text are moved back to a character's start or to the end; `start`
/// after `end` are swapped. The host applies a tapped suggestion only
/// through this, never by its own rule.
#[uniffi::export]
pub fn apply_suggestion(text: String, start: u32, end: u32, insert: String) -> TextEdit {
    let (lo, hi) = (start.min(end), start.max(end));
    let [(a, a_units), (b, _)] = bytes_at(&text, [lo, hi]);
    let token = Trigger {
        kind: TriggerKind::User,
        start: a,
        end: b,
        query: String::new(),
    };
    let edited = rustket_core::compose::suggest::complete(&text, &token, &insert);
    let inserted = u32::try_from(insert.encode_utf16().count()).unwrap_or(u32::MAX);
    TextEdit {
        text: edited.text,
        cursor: a_units.saturating_add(inserted).saturating_add(1),
    }
}

/// How long a host waits after the last change of the text or the cursor
/// before it asks again with `ask_server` (the desktop's pause before it
/// asks the server), in milliseconds: 250.
#[uniffi::export]
pub fn suggest_delay_ms() -> u32 {
    u32::try_from(core::QUERY_DELAY.as_millis()).unwrap_or(u32::MAX)
}

/// The byte offsets of the UTF-16 positions `units` (in ascending order)
/// in `text`, each with the UTF-16 position it was moved to: back to the
/// start of the character it falls into (inside a surrogate pair), or to
/// the end of the text. One pass, up to the last position.
fn bytes_at<const N: usize>(text: &str, units: [u32; N]) -> [(usize, u32); N] {
    let mut out = [(text.len(), 0u32); N];
    let mut k = 0;
    let mut at = 0u32;
    for (i, c) in text.char_indices() {
        let next = at.saturating_add(c.len_utf16() as u32);
        while k < N && next > units[k] {
            out[k] = (i, at);
            k += 1;
        }
        if k == N {
            return out;
        }
        at = next;
    }
    for o in &mut out[k..] {
        *o = (text.len(), at);
    }
    out
}

/// What `Room.suggest` asks the account for: the token at the cursor. No
/// `Debug`: the query is the user's.
pub(crate) struct Asked {
    pub(crate) kind: TriggerKind,
    /// The token after its trigger character; at most
    /// [`MAX_TOKEN_CHARS`] characters.
    pub(crate) query: String,
    /// The token in UTF-16 code units of the text.
    pub(crate) start: u32,
    pub(crate) end: u32,
}

/// The token of a trigger at UTF-16 position `cursor` of `text`, as the
/// desktop finds it (`trigger_at`); `None` for no trigger, a canned
/// response's `!`, a text over the bound of what may be sent (1 MiB of
/// UTF-8) and a token longer than [`MAX_TOKEN_CHARS`] characters. Reads the
/// text to the cursor once, then only the token around it.
pub(crate) fn locate(text: &str, cursor: u32) -> Option<Asked> {
    if rustket_core::compose::too_many_bytes(text) {
        return None;
    }
    let [(at, at_units)] = bytes_at(text, [cursor]);
    let mut chars = 0usize;
    let (mut start, mut back) = (0, 0u32);
    for (i, c) in text[..at].char_indices().rev() {
        if c.is_whitespace() {
            start = i + c.len_utf8();
            break;
        }
        chars += 1;
        back += c.len_utf16() as u32;
        if chars > MAX_TOKEN_CHARS {
            return None;
        }
    }
    let (mut end, mut ahead) = (text.len(), 0u32);
    for (i, c) in text[at..].char_indices() {
        if c.is_whitespace() {
            end = at + i;
            break;
        }
        chars += 1;
        ahead += c.len_utf16() as u32;
        if chars > MAX_TOKEN_CHARS {
            return None;
        }
    }
    // The token alone holds no white space: the rule finds the same token
    // in it as in the whole text, but for `/`, which only the text's very
    // start may hold.
    let t = core::trigger_at(&text[start..end], at - start)?;
    match t.kind {
        TriggerKind::Canned => return None,
        TriggerKind::Command if start != 0 => return None,
        _ => {}
    }
    Some(Asked {
        kind: t.kind,
        query: t.query,
        start: at_units - back,
        end: at_units + ahead,
    })
}

/// The kind of a trigger the facade completes.
pub(crate) fn kind_of(k: TriggerKind) -> Option<SuggestKind> {
    match k {
        TriggerKind::User => Some(SuggestKind::User),
        TriggerKind::Room => Some(SuggestKind::Room),
        TriggerKind::Emoji => Some(SuggestKind::Emoji),
        TriggerKind::Command => Some(SuggestKind::Command),
        TriggerKind::Canned => None,
    }
}

// --- what the suggestions are made from ------------------------------------------

/// A member or a user of the server's answer as the account keeps it: the
/// id and the user name (each at most [`MAX_ID_LEN`] bytes, else the
/// record is left out), the name as a label of at most [`MAX_LABEL`]
/// characters and the presence; nothing else.
pub(crate) fn kept_user(u: &UserSummary) -> Option<UserSummary> {
    let username = u.username.as_deref().filter(|n| !n.is_empty())?;
    if u.id.len() > MAX_ID_LEN || username.len() > MAX_ID_LEN {
        return None;
    }
    Some(UserSummary {
        id: u.id.clone(),
        username: Some(username.to_owned()),
        name: u
            .name
            .as_deref()
            .map(|n| label(n, MAX_LABEL))
            .filter(|n| !n.is_empty()),
        status: u.status,
        ..UserSummary::default()
    })
}

/// The users of a list as kept ([`kept_user`]), at most `max`.
pub(crate) fn kept_users(list: &[UserSummary], max: usize) -> Vec<UserSummary> {
    list.iter().filter_map(kept_user).take(max).collect()
}

/// A room of the server's answer as kept: its id and name (each at most
/// [`MAX_ID_LEN`] bytes, else it is left out) and its type.
pub(crate) fn kept_rooms(list: &[RoomSummary]) -> Vec<RoomSummary> {
    list.iter()
        .filter(|r| r.id.len() <= MAX_ID_LEN)
        .filter(|r| {
            r.name
                .as_deref()
                .is_some_and(|n| !n.is_empty() && n.len() <= MAX_ID_LEN)
        })
        .take(MAX_REMOTE)
        .map(|r| RoomSummary {
            id: r.id.clone(),
            t: r.t,
            name: r.name.clone(),
            ..RoomSummary::default()
        })
        .collect()
}

/// A command of `commands.list` as kept: its name (at most
/// [`MAX_ID_LEN`] bytes, else it is left out), its parameters' hint and
/// description as labels, its permissions (a name, or at most
/// [`MAX_COMMAND_PERMISSIONS`] names, each at most [`MAX_ID_LEN`] bytes;
/// a command with more, longer ones or a list with something else in it is
/// left out: the rule that hides it cannot be read) and whether it is an
/// app's (`app_id` empty: the id is not kept).
pub(crate) fn kept_command(c: &SlashCommand) -> Option<SlashCommand> {
    if c.command.is_empty() || c.command.len() > MAX_ID_LEN {
        return None;
    }
    let short = |s: &str| s.len() <= MAX_ID_LEN;
    let permission = match &c.permission {
        Some(p) if p.is_string() => {
            if !p.as_str().is_some_and(short) {
                return None;
            }
            c.permission.clone()
        }
        Some(p) => match p.as_array() {
            Some(a) => {
                let names = a.iter().all(|v| v.as_str().is_some_and(short));
                if a.len() > MAX_COMMAND_PERMISSIONS || !names {
                    return None;
                }
                c.permission.clone()
            }
            // Neither a name nor names: the core's rule reads none.
            None => None,
        },
        None => None,
    };
    let text = |s: &Option<String>| {
        s.as_deref()
            .map(|s| label(s, MAX_LINE))
            .filter(|s| !s.is_empty())
    };
    Some(SlashCommand {
        command: c.command.clone(),
        params: text(&c.params),
        description: text(&c.description),
        permission,
        app_id: c.app_id.as_ref().map(|_| String::new()),
        ..SlashCommand::default()
    })
}

/// The commands of a list as kept ([`kept_command`]), at most
/// [`MAX_COMMANDS`].
pub(crate) fn kept_commands(list: &[SlashCommand]) -> Vec<SlashCommand> {
    list.iter()
        .filter_map(kept_command)
        .take(MAX_COMMANDS)
        .collect()
}

// --- records ------------------------------------------------------------------------

/// What a record is built with.
pub(crate) struct Cx<'a> {
    pub(crate) url: &'a ServerUrl,
    /// The account names people by their real names.
    pub(crate) real_names: bool,
    /// The ids of the rooms the items name, where known.
    pub(crate) rids: &'a dyn Fn(&str) -> Option<String>,
}

/// Whether the facade shows `item`: no mention group (the facade does not
/// expand one when it sends) and no canned response; a replacement of at
/// most [`MAX_ID_LEN`] bytes after its trigger character; a custom emoji
/// whose address is not too long.
pub(crate) fn shown(item: &Item, url: &ServerUrl) -> bool {
    match item {
        Item::User { username, .. } => !username.is_empty() && username.len() <= MAX_ID_LEN,
        Item::Special(_) => true,
        Item::Room { name, .. } => !name.is_empty() && name.len() <= MAX_ID_LEN,
        Item::Emoji { key, emoji, .. } => {
            key.len() <= MAX_ID_LEN
                && match emoji {
                    ResolvedEmoji::Unicode(_) => true,
                    custom => custom
                        .custom_url(url)
                        .is_some_and(|u| u.len() <= MAX_URL_LEN),
                }
        }
        Item::Command { command, .. } => !command.is_empty() && command.len() <= MAX_ID_LEN,
        Item::Canned { .. } | Item::Group { .. } | Item::ManageGroups { .. } => false,
    }
}

/// The row of `item` (one [`shown`] passed).
pub(crate) fn record(item: &Item, cx: &Cx<'_>) -> Option<Suggestion> {
    let insert = item.replacement();
    Some(match item {
        Item::User {
            username,
            name,
            status,
        } => Suggestion {
            title: cx
                .real_names
                .then(|| name.as_deref().map(|n| label(n, MAX_LABEL)))
                .flatten()
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| label(username, MAX_LABEL)),
            subtitle: Some(insert.clone()),
            hint_key: None,
            subtitle_key: None,
            icon: SuggestIcon::User {
                avatar_url: cx.url.avatar_user(username, Some(AVATAR_PX)),
                status: (*status).into(),
            },
            insert,
        },
        Item::Special(_) => Suggestion {
            title: insert.clone(),
            subtitle: None,
            hint_key: None,
            subtitle_key: None,
            icon: SuggestIcon::Broad,
            insert,
        },
        Item::Room { name, t } => Suggestion {
            title: label(name, MAX_LABEL),
            subtitle: None,
            hint_key: None,
            subtitle_key: None,
            icon: SuggestIcon::Room {
                kind: if *t == RoomType::Private {
                    RoomKind::Private
                } else {
                    RoomKind::Channel
                },
                avatar_url: (cx.rids)(name)
                    .filter(|rid| rid.len() <= MAX_ID_LEN)
                    .map(|rid| cx.url.avatar_room(&rid, Some(AVATAR_PX)))
                    .unwrap_or_default(),
            },
            insert,
        },
        Item::Emoji {
            key,
            matched,
            emoji,
        } => Suggestion {
            title: label(key, MAX_LABEL),
            subtitle: (key.trim_matches(':') != matched.as_str())
                .then(|| label(&format!(":{matched}:"), MAX_LABEL)),
            hint_key: None,
            subtitle_key: None,
            icon: match emoji {
                ResolvedEmoji::Unicode(u) => SuggestIcon::Emoji {
                    glyph: (*u).to_owned(),
                },
                custom => SuggestIcon::CustomEmoji {
                    url: custom.custom_url(cx.url)?,
                },
            },
            insert,
        },
        Item::Command {
            params,
            description,
            ..
        } => {
            let (hint, hint_key) = command_text(params.as_deref());
            let (subtitle, subtitle_key) = command_text(description.as_deref());
            Suggestion {
                title: label(
                    &match hint {
                        Some(p) => format!("{insert} {p}"),
                        None => insert.clone(),
                    },
                    MAX_LABEL,
                ),
                subtitle: subtitle.map(|d| label(d, MAX_LINE)),
                hint_key,
                subtitle_key,
                icon: SuggestIcon::Command,
                insert,
            }
        }
        Item::Canned { .. } | Item::Group { .. } | Item::ManageGroups { .. } => return None,
    })
}

/// A command's text as the server sends it: text to show, or an i18n key
/// (the core's rule, the desktop's) of at most [`MAX_TEXT_KEY`] bytes.
fn command_text(s: Option<&str>) -> (Option<&str>, Option<String>) {
    match s {
        Some(s) if core::is_command_text_key(s) => {
            (None, (s.len() <= MAX_TEXT_KEY).then(|| s.to_owned()))
        }
        other => (other, None),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn at(text: &str, cursor: u32) -> Option<(TriggerKind, String, u32, u32)> {
        locate(text, cursor).map(|a| (a.kind, a.query, a.start, a.end))
    }

    #[test]
    fn offsets_cross_in_utf16_units() {
        // 😀 is two units, "Привет" six, the space one: `@bo` starts at 9.
        let text = "😀Привет @bob x";
        assert_eq!(at(text, 12), Some((TriggerKind::User, "bo".into(), 9, 13)));
        // Inside the surrogate pair: moved back to its start, no token.
        assert_eq!(at("😀", 1), None);
        assert_eq!(
            at(":smile😀x", 7),
            Some((TriggerKind::Emoji, "smile".into(), 0, 9))
        );
        // Past the end: the end.
        assert_eq!(
            at("#gen", 99),
            Some((TriggerKind::Room, "gen".into(), 0, 4))
        );
    }

    #[test]
    fn tokens_and_bounds() {
        assert_eq!(
            at("/le", 3),
            Some((TriggerKind::Command, "le".into(), 0, 3))
        );
        assert_eq!(at("x /le", 5), None);
        assert_eq!(at("!hi", 3), None);
        assert_eq!(at("plain", 3), None);
        let long = format!("@{}", "a".repeat(MAX_TOKEN_CHARS - 1));
        assert!(at(&long, 3).is_some());
        let longer = format!("@{}", "a".repeat(MAX_TOKEN_CHARS));
        assert_eq!(at(&longer, 3), None);
        assert_eq!(at(&format!("{longer} @b"), 100), None);
        let huge = format!("@b {}", " ".repeat(rocketchat::bound::MAX_TEXT));
        assert_eq!(at(&huge, 2), None);
    }

    #[test]
    fn applying_adds_a_space_and_counts_units() {
        let e = apply_suggestion("😀 @bo".into(), 3, 6, "@bob".into());
        assert_eq!(e.text, "😀 @bob ");
        assert_eq!(e.cursor, 8);
        let e = apply_suggestion("Привет @bo мир".into(), 11, 7, "@bob".into());
        assert_eq!(e.text, "Привет @bob мир");
        assert_eq!(e.cursor, 12);
        // Inside a pair and past the end: moved back, and to the end.
        let e = apply_suggestion("😀:sm".into(), 1, 99, ":smile:".into());
        assert_eq!(e.text, ":smile: ");
        assert_eq!(e.cursor, 8);
    }

    /// A command's texts: an i18n key goes to `hint_key`/`subtitle_key`
    /// (at most 128 bytes, else left out), text to the title and the
    /// subtitle; a `#channel`-style hint is text, as on the desktop.
    #[test]
    fn command_texts_say_whether_they_are_keys() {
        let url = ServerUrl::parse("https://chat.example.com").unwrap();
        let none = |_: &str| None;
        let cx = Cx {
            url: &url,
            real_names: false,
            rids: &none,
        };
        let row = |params: Option<&str>, description: Option<&str>| {
            let item = Item::Command {
                command: "gimme".into(),
                params: params.map(str::to_owned),
                description: description.map(str::to_owned),
            };
            record(&item, &cx).unwrap()
        };
        let keys = row(
            Some("your_message_optional"),
            Some("Slash_Gimme_Description"),
        );
        assert_eq!(keys.title, "/gimme");
        assert_eq!(keys.subtitle, None);
        assert_eq!(keys.hint_key.as_deref(), Some("your_message_optional"));
        assert_eq!(
            keys.subtitle_key.as_deref(),
            Some("Slash_Gimme_Description")
        );
        let prose = row(Some("<message> [more]"), Some("Sends a gift"));
        assert_eq!(prose.title, "/gimme <message> [more]");
        assert_eq!(prose.subtitle.as_deref(), Some("Sends a gift"));
        assert_eq!((&prose.hint_key, &prose.subtitle_key), (&None, &None));
        let channel = row(Some("#channel"), None);
        assert_eq!(channel.title, "/gimme #channel");
        assert_eq!((channel.subtitle, channel.hint_key), (None, None));
        let at_bound = "k_".repeat(64);
        let over = format!("{at_bound}x");
        let long = row(Some(&over), Some(&at_bound));
        assert_eq!(long.title, "/gimme");
        assert_eq!(long.hint_key, None);
        assert_eq!(long.subtitle_key.as_deref(), Some(at_bound.as_str()));
        assert_eq!(long.subtitle, None);
        let printed = format!("{keys:?} {prose:?}");
        for text in ["your_message", "Slash_", "message", "gift"] {
            assert!(!printed.contains(text), "{printed}");
        }
        // Every other row has no key.
        let user = Item::User {
            username: "your_message_optional".into(),
            name: None,
            status: Default::default(),
        };
        let r = record(&user, &cx).unwrap();
        assert_eq!((r.hint_key, r.subtitle_key), (None, None));
    }

    /// What is kept of a server's answer is bounded per record and in
    /// count.
    #[test]
    fn kept_records_are_bounded() {
        let huge = "x".repeat(1 << 20);
        let u = UserSummary {
            id: "u1".into(),
            username: Some("bob".into()),
            name: Some(huge.clone()),
            ..UserSummary::default()
        };
        let k = kept_user(&u).unwrap();
        assert!(k.name.unwrap().chars().count() <= MAX_LABEL);
        let c = SlashCommand {
            command: "c".into(),
            params: Some(huge.clone()),
            description: Some(huge),
            ..SlashCommand::default()
        };
        let k = kept_command(&c).unwrap();
        assert!(k.params.unwrap().chars().count() <= MAX_LINE);
        assert!(k.description.unwrap().chars().count() <= MAX_LINE);
        let rooms: Vec<RoomSummary> = (0..10_000)
            .map(|i| RoomSummary {
                id: format!("r{i}"),
                name: Some(format!("n{i}")),
                ..RoomSummary::default()
            })
            .collect();
        assert_eq!(kept_rooms(&rooms).len(), MAX_REMOTE);
        let users: Vec<UserSummary> = (0..10_000)
            .map(|i| UserSummary {
                id: format!("u{i}"),
                username: Some(format!("n{i}")),
                ..UserSummary::default()
            })
            .collect();
        assert_eq!(kept_users(&users, MAX_REMOTE).len(), MAX_REMOTE);
        let commands: Vec<SlashCommand> = (0..10_000)
            .map(|i| SlashCommand {
                command: format!("c{i}"),
                ..SlashCommand::default()
            })
            .collect();
        assert_eq!(kept_commands(&commands).len(), MAX_COMMANDS);
    }
}
