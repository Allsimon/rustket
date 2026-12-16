//! What the composer suggests while the user types: the trigger at the
//! cursor (`@` users and the account's mention groups, `#` rooms, `:` emoji,
//! `/` commands, `!` canned responses), the local matches (room members,
//! rooms of the workspace, emoji tables, the server's commands), the server's
//! answers merged after them, and the completion of the token. Offsets are
//! byte offsets into the text.

use std::time::Duration;

use rocketchat::models::{RoomSummary, RoomType, SlashCommand, UserStatus, UserSummary};

use super::{Edited, clamp};
use crate::Workspace;
use crate::emoji::ResolvedEmoji;
use crate::permissions;

/// Maximum entries in a list of suggestions.
pub const MAX_ITEMS: usize = 10;
/// Mention groups offered at most.
pub const MAX_GROUP_ITEMS: usize = 3;
/// Members named in a group's row.
pub const GROUP_PREVIEW: usize = 3;
/// Delay before a query goes to the server.
pub const QUERY_DELAY: Duration = Duration::from_millis(250);
/// Room members are refetched after this long (also after a failure).
pub const MEMBERS_TTL: Duration = Duration::from_secs(300);
/// Room members fetched for `@` completion.
pub const MEMBERS_COUNT: u64 = 100;
/// At most this many rooms keep cached members.
pub const MEMBERS_MAX_ROOMS: usize = 64;
/// `commands.list` is refetched after this long.
pub const COMMANDS_TTL: Duration = Duration::from_secs(600);
/// After a failed `commands.list`, wait this long before asking again.
pub const COMMANDS_RETRY: Duration = Duration::from_secs(15);

/// What an autocomplete popup completes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TriggerKind {
    User,
    Room,
    Emoji,
    Command,
    /// `!` canned responses (omnichannel rooms).
    Canned,
}

/// The token being completed: `text[start..end]` is the whole token (with
/// its trigger character), `query` the part after the trigger character.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trigger {
    pub kind: TriggerKind,
    pub start: usize,
    pub end: usize,
    pub query: String,
}

/// Minimum query length for `:` emoji completion (as the web client).
pub const EMOJI_MIN_QUERY: usize = 2;

/// The autocomplete trigger for a cursor at `cursor`: the word before the
/// cursor starting with `@`, `#`, `:` (≥ 2 characters, not yet closed) or a
/// `/` at the very start of the message.
pub fn trigger_at(text: &str, cursor: usize) -> Option<Trigger> {
    let cursor = clamp(text, cursor..cursor).start;
    let before = &text[..cursor];
    let start = before
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map_or(0, |(i, c)| i + c.len_utf8());
    let token = &before[start..];
    let mut chars = token.chars();
    let first = chars.next()?;
    let query: String = chars.collect();
    let kind = match first {
        '@' => TriggerKind::User,
        '#' => TriggerKind::Room,
        ':' if query.chars().count() >= EMOJI_MIN_QUERY
            && !query.contains(':')
            && query
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '+')) =>
        {
            TriggerKind::Emoji
        }
        '/' if start == 0 && !query.contains('/') => TriggerKind::Command,
        '!' => TriggerKind::Canned,
        _ => return None,
    };
    if kind == TriggerKind::User && query.contains('@') {
        return None;
    }
    // The token extends to the end of the word after the cursor.
    let rest = &text[cursor..];
    let end = cursor
        + rest
            .char_indices()
            .find(|(_, c)| c.is_whitespace())
            .map_or(rest.len(), |(i, _)| i);
    Some(Trigger {
        kind,
        start,
        end,
        query,
    })
}

/// Replaces the trigger token with `replacement` plus a space (unless one
/// follows already); the cursor ends after the space.
pub fn complete(text: &str, trigger: &Trigger, replacement: &str) -> Edited {
    let range = clamp(text, trigger.start..trigger.end);
    let after = &text[range.end..];
    let space = if after.starts_with(' ') { "" } else { " " };
    let new = format!("{}{replacement}{space}{after}", &text[..range.start]);
    let cursor = range.start + replacement.len() + 1;
    Edited {
        text: new,
        selection: cursor..cursor,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    User {
        username: String,
        name: Option<String>,
        status: UserStatus,
    },
    /// `@all` / `@here`.
    Special(&'static str),
    Room {
        name: String,
        t: RoomType,
    },
    Emoji {
        key: String,
        matched: String,
        emoji: ResolvedEmoji,
    },
    Command {
        command: String,
        params: Option<String>,
        description: Option<String>,
    },
    /// An omnichannel canned response (`!shortcut`); replaced by its text.
    Canned {
        shortcut: String,
        text: String,
    },
    /// A mention group of the account (`@backend`), expanded when sent.
    Group {
        name: String,
        members: Vec<String>,
    },
    /// "Manage mention groups…" (`create`: "Create a mention group…"):
    /// opens the Settings, inserts nothing. Always the last entry.
    ManageGroups {
        create: bool,
    },
}

impl Item {
    /// Text that replaces the trigger token.
    pub fn replacement(&self) -> String {
        match self {
            Self::User { username, .. } => format!("@{username}"),
            Self::Special(s) => format!("@{s}"),
            Self::Room { name, .. } => format!("#{name}"),
            Self::Emoji { key, .. } => key.clone(),
            Self::Command { command, .. } => format!("/{command}"),
            Self::Canned { text, .. } => text.clone(),
            Self::Group { name, .. } => format!("@{name}"),
            Self::ManageGroups { .. } => String::new(),
        }
    }

    /// What two entries are compared by: one entry per identity in a list.
    pub fn identity(&self) -> String {
        match self {
            Self::ManageGroups { .. } => "\u{1}manage-groups".to_owned(),
            _ => self.replacement().to_lowercase(),
        }
    }
}

/// `local` followed by the `remote` entries not already listed, cut to
/// [`MAX_ITEMS`]; a trailing [`Item::ManageGroups`] of `local` stays last.
pub fn merge_items(local: Vec<Item>, remote: &[Item]) -> Vec<Item> {
    let mut items = local;
    let footer = items
        .last()
        .is_some_and(|i| matches!(i, Item::ManageGroups { .. }))
        .then(|| items.pop())
        .flatten();
    for r in remote {
        if !items.iter().any(|i| i.identity() == r.identity()) {
            items.push(r.clone());
        }
    }
    items.truncate(MAX_ITEMS - usize::from(footer.is_some()));
    items.extend(footer);
    items
}

/// Lowercase match rank of `query` in `hay`: 0 prefix, 1 word prefix,
/// 2 substring.
pub fn rank(hay: &str, query: &str) -> Option<u8> {
    if query.is_empty() {
        return Some(0);
    }
    let h = hay.to_lowercase();
    if h.starts_with(query) {
        Some(0)
    } else if h
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| w.starts_with(query))
    {
        Some(1)
    } else if h.contains(query) {
        Some(2)
    } else {
        None
    }
}

/// `@` candidates: `@all`/`@here` (when permitted), the account's mention
/// groups by name prefix (not one a member's username equals: the user
/// wins) and room members by username or name; the current user is left
/// out.
pub fn match_users(ws: &Workspace, rid: &str, members: &[UserSummary], query: &str) -> Vec<Item> {
    match_people(ws, rid, members, query, true)
}

/// [`match_users`], with the mention groups left out when `groups` is
/// false (a client that does not expand them): the list is cut to
/// [`MAX_ITEMS`] after, so it is not shorter because groups matched.
pub fn match_people(
    ws: &Workspace,
    rid: &str,
    members: &[UserSummary],
    query: &str,
    groups: bool,
) -> Vec<Item> {
    let q = query.to_lowercase();
    let mut out = Vec::new();
    for (special, allowed) in [
        ("all", permissions::can_mention_all(ws, rid)),
        ("here", permissions::can_mention_here(ws, rid)),
    ] {
        if allowed && special.starts_with(&q) {
            out.push(Item::Special(special));
        }
    }
    let matched = ws
        .mention_groups()
        .matching(&q)
        .filter(|g| {
            !members
                .iter()
                .any(|m| m.username.as_deref() == Some(g.name.as_str()))
        })
        .take(if groups { MAX_GROUP_ITEMS } else { 0 })
        .map(|g| Item::Group {
            name: g.name.clone(),
            members: g.members.clone(),
        });
    out.extend(matched);
    let me = ws.username();
    let mut ranked: Vec<(u8, usize, Item)> = members
        .iter()
        .enumerate()
        .filter_map(|(i, m)| {
            let username = m.username.as_deref()?;
            if Some(username) == me {
                return None;
            }
            let r = rank(username, &q)
                .into_iter()
                .chain(m.name.as_deref().and_then(|n| rank(n, &q)))
                .min()?;
            let status = ws
                .presence()
                .get(&m.id)
                .map(|p| p.status)
                .or(m.status)
                .unwrap_or_default();
            Some((
                r,
                i,
                Item::User {
                    username: username.to_owned(),
                    name: m.name.clone(),
                    status,
                },
            ))
        })
        .collect();
    ranked.sort_by_key(|(r, i, _)| (*r, *i));
    out.extend(ranked.into_iter().map(|(_, _, it)| it));
    out.truncate(MAX_ITEMS);
    out
}

/// The popup's last row for an `@` query: "Manage mention groups…" when a
/// group is listed, "Create a mention group…" for a bare `@` while the
/// account has none.
pub fn group_footer(ws: &Workspace, query: &str, items: &[Item]) -> Option<Item> {
    if items.iter().any(|i| matches!(i, Item::Group { .. })) {
        Some(Item::ManageGroups { create: false })
    } else if query.is_empty() && ws.mention_groups().is_empty() {
        Some(Item::ManageGroups { create: true })
    } else {
        None
    }
}

/// Server users (`users.autocomplete`) as items.
pub fn remote_users(ws: &Workspace, list: Vec<UserSummary>) -> Vec<Item> {
    let me = ws.username();
    list.into_iter()
        .filter_map(|u| {
            let username = u.username?;
            (Some(username.as_str()) != me).then_some(Item::User {
                username,
                name: u.name,
                status: u.status.unwrap_or_default(),
            })
        })
        .collect()
}

/// `#` candidates among the workspace's channels and private groups.
pub fn match_rooms(ws: &Workspace, query: &str) -> Vec<Item> {
    match_rooms_within(ws, query, usize::MAX)
}

/// [`match_rooms`] among the rooms whose name is at most `max_name` bytes:
/// a longer name is skipped before it is lower-cased or ranked, so it
/// takes none of the [`MAX_ITEMS`] places (a client that shows no longer
/// name).
pub fn match_rooms_within(ws: &Workspace, query: &str, max_name: usize) -> Vec<Item> {
    let q = query.to_lowercase();
    let mut ranked: Vec<(u8, String, RoomType)> = ws
        .rooms()
        .values()
        .filter(|e| matches!(e.room_type(), RoomType::Channel | RoomType::Private))
        .filter(|e| !e.is_discussion() && !e.is_service_room())
        .filter_map(|e| {
            let name = e.name();
            if name.is_empty() || name.len() > max_name {
                return None;
            }
            rank(name, &q).map(|r| (r, name.to_owned(), e.room_type()))
        })
        .collect();
    ranked.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    ranked
        .into_iter()
        .take(MAX_ITEMS)
        .map(|(_, name, t)| Item::Room { name, t })
        .collect()
}

/// Server rooms (`rooms.autocomplete.channelAndPrivate`) as items.
pub fn remote_rooms(list: Vec<RoomSummary>) -> Vec<Item> {
    list.into_iter()
        .filter_map(|r| {
            Some(Item::Room {
                name: r.name?,
                t: r.t,
            })
        })
        .collect()
}

/// `:` candidates from the emoji tables (custom emoji included).
pub fn match_emoji(ws: &Workspace, query: &str) -> Vec<Item> {
    ws.emoji()
        .search(query, MAX_ITEMS)
        .into_iter()
        .map(|m| Item::Emoji {
            key: m.key,
            matched: m.matched,
            emoji: m.emoji,
        })
        .collect()
}

/// `/` candidates by command prefix, limited to commands the user may run in
/// room `rid` (the web client's `hasAtLeastOnePermission(command.permission)`).
pub fn match_commands(
    ws: &Workspace,
    rid: &str,
    commands: &[SlashCommand],
    query: &str,
) -> Vec<Item> {
    let q = query.to_lowercase();
    let mut list: Vec<&SlashCommand> = commands
        .iter()
        .filter(|c| c.command.to_lowercase().starts_with(&q))
        .filter(|c| may_run(ws, rid, c))
        .collect();
    list.sort_by(|a, b| a.command.cmp(&b.command));
    list.into_iter()
        .take(MAX_ITEMS)
        .map(|c| Item::Command {
            command: c.command.clone(),
            params: c.params.clone().filter(|p| !p.is_empty()),
            description: c.description.clone().filter(|d| !d.is_empty()),
        })
        .collect()
}

/// Whether a command's parameters' hint or description, as the server
/// sends it, is an i18n key of the server (`Slash_Gimme_Description`,
/// `your_message_optional`) rather than text to show: one word with an
/// underscore or of letters and digits only, and not a hint such as
/// `#channel` or `@user`. A client shows its translation of a key, or
/// nothing.
pub fn is_command_text_key(s: &str) -> bool {
    let looks_like_key =
        !s.contains(' ') && (s.contains('_') || s.chars().all(char::is_alphanumeric));
    let is_hint = s.starts_with('#') || s.starts_with('@');
    looks_like_key && !is_hint
}

/// Whether the kind asks the server too.
pub fn wants_remote(kind: TriggerKind) -> bool {
    matches!(kind, TriggerKind::User | TriggerKind::Room)
}

/// Whether the user holds one of the command's permissions. Permissions not
/// loaded yet do not hide anything (the server checks again on run).
pub fn may_run(ws: &Workspace, rid: &str, c: &SlashCommand) -> bool {
    let perms: Vec<&str> = match &c.permission {
        Some(serde_json::Value::String(p)) => vec![p.as_str()],
        Some(serde_json::Value::Array(a)) => a.iter().filter_map(|v| v.as_str()).collect(),
        _ => Vec::new(),
    };
    perms.is_empty()
        || perms.iter().all(|p| ws.permission_roles(p).is_none())
        || permissions::has_any_permission(ws, &perms, Some(rid))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::Change;
    use crate::sync::InitialData;
    use rocketchat::models::{Permission, User};

    #[test]
    fn triggers() {
        let t = trigger_at("hello @al", 9).unwrap();
        assert_eq!(
            (t.kind, t.start, t.end, t.query.as_str()),
            (TriggerKind::User, 6, 9, "al")
        );
        let t = trigger_at("@", 1).unwrap();
        assert_eq!((t.kind, t.query.as_str()), (TriggerKind::User, ""));
        assert_eq!(trigger_at("#gen", 4).unwrap().kind, TriggerKind::Room);
        assert_eq!(trigger_at("x :sm", 5).unwrap().kind, TriggerKind::Emoji);
        assert!(trigger_at("x :s", 4).is_none(), "emoji needs 2 chars");
        assert!(trigger_at(":smile: ", 8).is_none());
        assert!(trigger_at(":smile:", 7).is_none(), "closed emoji");
        assert!(trigger_at("12:30", 5).is_none());
        assert_eq!(trigger_at("/gi", 3).unwrap().kind, TriggerKind::Command);
        assert!(
            trigger_at("a /gi", 5).is_none(),
            "commands only at the start"
        );
        assert!(trigger_at("mail me@host", 12).is_none());
        assert!(trigger_at("hello ", 6).is_none());
        // Cursor in the middle of a word: the token extends to its end.
        let t = trigger_at("@alice rest", 3).unwrap();
        assert_eq!((t.end, t.query.as_str()), (6, "al"));
        // Multi-byte text before the trigger.
        let t = trigger_at("привет @бо", "привет @бо".len()).unwrap();
        assert_eq!(t.query, "бо");
    }

    #[test]
    fn completion_replaces_token() {
        let t = trigger_at("hi @al", 6).unwrap();
        let e = complete("hi @al", &t, "@alice");
        assert_eq!(e.text, "hi @alice ");
        assert_eq!(e.selection, 10..10);
        let t = trigger_at("hi @al there", 5).unwrap();
        let e = complete("hi @al there", &t, "@alice");
        assert_eq!(e.text, "hi @alice there");
        assert_eq!(e.selection, 10..10);
        let t = trigger_at(":thu", 4).unwrap();
        assert_eq!(complete(":thu", &t, ":thumbsup:").text, ":thumbsup: ");
    }

    fn member(id: &str, username: &str, name: &str) -> UserSummary {
        UserSummary {
            id: id.into(),
            username: Some(username.into()),
            name: Some(name.into()),
            ..Default::default()
        }
    }

    fn ws_with(roles: &[&str]) -> Workspace {
        let mut ws = Workspace::new();
        ws.apply_initial(InitialData {
            me: User {
                id: "me".into(),
                username: Some("me".into()),
                roles: Some(roles.iter().map(|r| (*r).to_owned()).collect()),
                ..Default::default()
            },
            ..Default::default()
        });
        for p in [
            permissions::ids::MENTION_ALL,
            permissions::ids::MENTION_HERE,
        ] {
            ws.apply_permission(
                Change::Updated,
                Permission {
                    id: p.into(),
                    roles: vec!["admin".into()],
                    updated_at: None,
                },
            );
        }
        ws
    }

    #[test]
    fn users_rank_prefix_then_word_then_substring() {
        let ws = ws_with(&["user"]);
        let members = vec![
            member("1", "zed", "Bob Alpha"),
            member("2", "alice", "Alice A"),
            member("3", "malina", "M"),
            member("4", "me", "Me"),
        ];
        let items = match_users(&ws, "r", &members, "al");
        let names: Vec<String> = items.iter().map(Item::replacement).collect();
        assert_eq!(names, ["@alice", "@zed", "@malina"]);
        // Empty query lists everyone except me, no @all without permission.
        let all = match_users(&ws, "r", &members, "");
        assert_eq!(all.len(), 3);
    }

    #[test]
    fn all_and_here_need_permissions() {
        let ws = ws_with(&["admin"]);
        let items = match_users(&ws, "r", &[], "");
        assert_eq!(items, [Item::Special("all"), Item::Special("here")]);
        let items = match_users(&ws, "r", &[], "he");
        assert_eq!(items, [Item::Special("here")]);
        let ws = ws_with(&["user"]);
        assert!(match_users(&ws, "r", &[], "a").is_empty());
    }

    fn with_groups(ws: &mut Workspace, groups: &[(&str, &[&str])]) {
        use crate::mention_groups::{MentionGroupBlob, MentionGroupEdit};
        let mut b = MentionGroupBlob::default();
        for (i, (name, members)) in groups.iter().enumerate() {
            let e = MentionGroupEdit::Upsert {
                id: format!("g{i}"),
                name: (*name).into(),
                members: members.iter().map(|m| (*m).to_owned()).collect(),
            };
            b.edit(&MentionGroupBlob::default(), &e, 1, "dev").unwrap();
        }
        ws.set_mention_group_overlay(b);
    }

    #[test]
    fn groups_come_after_all_and_before_members() {
        let mut ws = ws_with(&["admin"]);
        with_groups(
            &mut ws,
            &[("alpha", &["bob"]), ("allies", &["carol"]), ("zed", &["x"])],
        );
        let members = vec![member("1", "albert", "Al"), member("2", "zed", "Zed")];
        let items = match_users(&ws, "r", &members, "al");
        let names: Vec<String> = items.iter().map(Item::replacement).collect();
        assert_eq!(names, ["@all", "@allies", "@alpha", "@albert"]);
        assert_eq!(
            group_footer(&ws, "al", &items),
            Some(Item::ManageGroups { create: false })
        );
        // A member with the group's name: the user wins.
        let items = match_users(&ws, "r", &members, "ze");
        assert!(!items.iter().any(|i| matches!(i, Item::Group { .. })));
        assert_eq!(group_footer(&ws, "ze", &items), None);
        // No groups: a bare `@` offers to create one.
        let ws = ws_with(&["user"]);
        assert_eq!(
            group_footer(&ws, "", &[]),
            Some(Item::ManageGroups { create: true })
        );
        assert_eq!(group_footer(&ws, "a", &[]), None);
    }

    /// Without groups the people fill the list: groups are left out before
    /// the cut, not after it.
    #[test]
    fn people_without_groups_fill_the_list() {
        let mut ws = ws_with(&["user"]);
        with_groups(
            &mut ws,
            &[("aa", &["bob"]), ("ab", &["carol"]), ("ac", &["x"])],
        );
        let members: Vec<UserSummary> = (0..12)
            .map(|i| member(&format!("{i}"), &format!("a{i:02}"), ""))
            .collect();
        let with = match_users(&ws, "r", &members, "a");
        assert_eq!(
            with.iter()
                .filter(|i| matches!(i, Item::Group { .. }))
                .count(),
            3
        );
        assert_eq!(with.len(), MAX_ITEMS);
        let people = match_people(&ws, "r", &members, "a", false);
        let names: Vec<String> = people.iter().map(Item::replacement).collect();
        assert_eq!(
            names,
            [
                "@a00", "@a01", "@a02", "@a03", "@a04", "@a05", "@a06", "@a07", "@a08", "@a09"
            ]
        );
        assert_eq!(match_people(&ws, "r", &members, "a", true), with);
    }

    #[test]
    fn commands_by_prefix() {
        let cmds = vec![
            SlashCommand {
                command: "leave".into(),
                ..Default::default()
            },
            SlashCommand {
                command: "lennyface".into(),
                description: Some("Slash_LennyFace_Description".into()),
                ..Default::default()
            },
            SlashCommand {
                command: "invite".into(),
                ..Default::default()
            },
        ];
        let ws = Workspace::new();
        let items = match_commands(&ws, "r", &cmds, "le");
        let names: Vec<String> = items.iter().map(Item::replacement).collect();
        assert_eq!(names, ["/leave", "/lennyface"]);
    }

    /// A room whose name is longer than the caller shows is skipped before
    /// the cut: it takes none of the ten places. `match_rooms` (the
    /// desktop) reads every name.
    #[test]
    fn rooms_within_a_name_length() {
        use crate::test_util::{me, room, sub};
        let long = "a".repeat(300);
        let mut names: Vec<String> = (0..10).map(|i| format!("b{i}")).collect();
        names.push(long.clone());
        let mut ws = Workspace::new();
        ws.apply_initial(InitialData {
            me: me("me", "me"),
            subscriptions: names
                .iter()
                .map(|n| sub(&format!("r-{n}"), n, RoomType::Channel))
                .collect(),
            rooms: names
                .iter()
                .map(|n| room(&format!("r-{n}"), n, RoomType::Channel))
                .collect(),
            ..Default::default()
        });
        let shown = |items: Vec<Item>| -> Vec<String> {
            items
                .iter()
                .map(|i| match i {
                    Item::Room { name, .. } => name.clone(),
                    _ => String::new(),
                })
                .collect()
        };
        let all = shown(match_rooms(&ws, ""));
        assert_eq!(all.len(), MAX_ITEMS);
        assert_eq!(all[0], long);
        let within = shown(match_rooms_within(&ws, "", 255));
        assert_eq!(within, names[..10]);
        assert!(match_rooms_within(&ws, "aaa", 255).is_empty());
        assert_eq!(shown(match_rooms(&ws, "aaa")), [long]);
    }

    #[test]
    fn command_texts_that_are_keys() {
        for key in [
            "Slash_Shrug_Description",
            "your_message_optional",
            "Some_Unknown_Key",
            "Invite",
        ] {
            assert!(is_command_text_key(key), "{key}");
        }
        for text in ["#channel", "@username", "Invite a user", "#channel_name"] {
            assert!(!is_command_text_key(text), "{text}");
        }
    }

    #[test]
    fn emoji_items() {
        let ws = Workspace::new();
        let items = match_emoji(&ws, "thumbsu");
        assert!(matches!(&items[0], Item::Emoji { key, .. } if key == ":thumbsup:"));
    }

    fn user(username: &str) -> Item {
        Item::User {
            username: username.to_owned(),
            name: None,
            status: UserStatus::Online,
        }
    }

    #[test]
    fn merge_drops_duplicates_cuts_and_keeps_the_footer_last() {
        let local = vec![Item::Special("all"), user("Ann")];
        let remote = [user("ann"), user("bob"), Item::Special("all")];
        let names: Vec<String> = merge_items(local, &remote)
            .iter()
            .map(Item::replacement)
            .collect();
        assert_eq!(names, ["@all", "@Ann", "@bob"]);
        let remote: Vec<Item> = (0..20).map(|i| user(&format!("u{i}"))).collect();
        let merged = merge_items(
            vec![user("a1"), Item::ManageGroups { create: false }],
            &remote,
        );
        assert_eq!(merged.len(), MAX_ITEMS);
        assert_eq!(merged[0].replacement(), "@a1");
        assert!(matches!(merged.last(), Some(Item::ManageGroups { .. })));
        assert_eq!(merge_items(Vec::new(), &remote).len(), MAX_ITEMS);
    }
}
