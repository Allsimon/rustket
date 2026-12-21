//! What a user may do about other people's content and what it changes
//! for them: which message is collapsed for its author (ignored in the
//! room, the blocked partner of a direct room), what a user's card offers
//! (block, report) and the rule a report's description follows. The
//! desktop's rules, shared with the mobile facade.

use rocketchat::models::Message;

use crate::permissions;
use crate::workspace::Workspace;

/// Why a message is collapsed for its author.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AuthorMark {
    /// The author is ignored in this room (`subscription.ignored`).
    Ignored,
    /// The author is the partner of a direct room the user blocked
    /// (`subscription.blocker`).
    Blocked,
}

/// Whether `m` comes from a user the current user ignores in room `rid`
/// (`subscription.ignored`); system messages are never hidden (web
/// `MessageListItem`).
pub fn is_ignored_author(ws: &Workspace, rid: &str, m: &Message) -> bool {
    !m.is_system()
        && ws
            .subscription(rid)
            .and_then(|s| s.ignored.as_ref())
            .is_some_and(|list| list.contains(&m.u.id))
}

/// Why `m` in room `rid` is collapsed for its author, if it is: an ignored
/// author first, then the blocked partner of a direct room (never the
/// user's own message). System messages never are.
pub fn author_mark(ws: &Workspace, rid: &str, m: &Message) -> Option<AuthorMark> {
    if m.is_system() {
        return None;
    }
    if is_ignored_author(ws, rid, m) {
        return Some(AuthorMark::Ignored);
    }
    if permissions::is_blocked_author(ws, rid, &m.u.id) {
        return Some(AuthorMark::Blocked);
    }
    None
}

/// Whether Block/Unblock is offered for `uid` (`username`) in `rid`, and if
/// so whether they are blocked now: the other member of a 1:1 direct room,
/// whose partner the caller names (`partner`, by user name).
pub fn block_offer(
    ws: &Workspace,
    rid: &str,
    uid: &str,
    username: &str,
    partner: Option<&str>,
) -> Option<bool> {
    (ws.user_id() != Some(uid) && permissions::can_block_in(ws, rid) && partner == Some(username))
        .then(|| permissions::blocked_by_me(ws, rid))
}

/// Whether "Report user" is offered for `uid`: anyone but oneself, when
/// signed in.
pub fn can_report(ws: &Workspace, uid: &str) -> bool {
    ws.user_id().is_some_and(|me| me != uid)
}

/// The description a report sends: `text` trimmed, `None` when nothing is
/// left (the server refuses a blank one).
pub fn report_description(text: &str) -> Option<&str> {
    Some(text.trim()).filter(|t| !t.is_empty())
}

/// The longest description, in characters (Unicode scalar values), a
/// client with a bound sends: a few paragraphs a moderator reads at once.
/// The server stores a description whole and sets no bound of its own.
pub const MAX_REPORT_CHARS: usize = 2000;

/// Whether `description` has at most [`MAX_REPORT_CHARS`] characters; reads
/// at most that many and one more.
pub fn report_fits(description: &str) -> bool {
    description.len() <= MAX_REPORT_CHARS || description.chars().nth(MAX_REPORT_CHARS).is_none()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::workspace::Change;
    use rocketchat::models::{Room, RoomType, Subscription, UserRef};

    fn user(id: &str) -> UserRef {
        UserRef {
            id: id.into(),
            username: Some(id.into()),
            name: None,
        }
    }

    fn sub(rid: &str, t: RoomType, name: &str) -> Subscription {
        Subscription {
            id: format!("s-{rid}"),
            rid: rid.into(),
            name: name.into(),
            t,
            u: user("me"),
            ..Default::default()
        }
    }

    fn base() -> Workspace {
        let mut ws = Workspace::new();
        ws.apply_me(
            serde_json::from_value(serde_json::json!({"_id": "me", "username": "me"})).unwrap(),
        );
        ws.apply_subscription(Change::Inserted, sub("r", RoomType::Channel, "general"));
        ws.apply_subscription(Change::Inserted, sub("d", RoomType::Direct, "bob"));
        ws
    }

    fn msg(rid: &str, author: &str, t: Option<&str>) -> Message {
        Message {
            id: "m".into(),
            rid: rid.into(),
            t: t.map(str::to_owned),
            u: user(author),
            ..Default::default()
        }
    }

    fn set_sub(ws: &mut Workspace, rid: &str, f: impl FnOnce(&mut Subscription)) {
        let mut s = ws.subscription(rid).unwrap().clone();
        f(&mut s);
        ws.apply_subscription(Change::Updated, s);
    }

    #[test]
    fn ignored_authors_of_a_room() {
        let mut ws = base();
        set_sub(&mut ws, "r", |s| s.ignored = Some(vec!["troll".into()]));
        assert!(is_ignored_author(&ws, "r", &msg("r", "troll", None)));
        assert!(!is_ignored_author(&ws, "r", &msg("r", "bob", None)));
        // System messages stay (e.g. "troll joined").
        assert!(!is_ignored_author(&ws, "r", &msg("r", "troll", Some("uj"))));
        assert!(!is_ignored_author(&ws, "d", &msg("d", "troll", None)));
        assert!(!is_ignored_author(&ws, "nowhere", &msg("r", "troll", None)));
    }

    #[test]
    fn author_marks() {
        let mut ws = base();
        // Neither.
        assert_eq!(author_mark(&ws, "d", &msg("d", "bob", None)), None);
        assert_eq!(author_mark(&ws, "r", &msg("r", "bob", None)), None);
        // Ignored, in its room only.
        set_sub(&mut ws, "r", |s| s.ignored = Some(vec!["bob".into()]));
        assert_eq!(
            author_mark(&ws, "r", &msg("r", "bob", None)),
            Some(AuthorMark::Ignored)
        );
        assert_eq!(author_mark(&ws, "d", &msg("d", "bob", None)), None);
        // A system message never.
        assert_eq!(author_mark(&ws, "r", &msg("r", "bob", Some("uj"))), None);
        // The blocked partner; the user's own messages stay.
        set_sub(&mut ws, "d", |s| s.blocker = Some(true));
        assert_eq!(
            author_mark(&ws, "d", &msg("d", "bob", None)),
            Some(AuthorMark::Blocked)
        );
        assert_eq!(author_mark(&ws, "d", &msg("d", "me", None)), None);
        assert_eq!(author_mark(&ws, "d", &msg("d", "bob", Some("au"))), None);
        // Both: ignored first.
        set_sub(&mut ws, "d", |s| s.ignored = Some(vec!["bob".into()]));
        assert_eq!(
            author_mark(&ws, "d", &msg("d", "bob", None)),
            Some(AuthorMark::Ignored)
        );
        // Blocked by the partner: nothing hidden.
        set_sub(&mut ws, "d", |s| {
            s.ignored = None;
            s.blocker = None;
            s.blocked = Some(true);
        });
        assert_eq!(author_mark(&ws, "d", &msg("d", "bob", None)), None);
        // An own message the user ignores themselves in stays hidden: the
        // list is the server's.
        set_sub(&mut ws, "r", |s| s.ignored = Some(vec!["me".into()]));
        assert_eq!(
            author_mark(&ws, "r", &msg("r", "me", None)),
            Some(AuthorMark::Ignored)
        );
    }

    #[test]
    fn a_direct_room_of_three() {
        let mut ws = base();
        ws.apply_subscription(Change::Inserted, sub("g", RoomType::Direct, "bob, carol"));
        ws.apply_room(
            Change::Inserted,
            Room {
                id: "g".into(),
                t: RoomType::Direct,
                uids: Some(vec!["me".into(), "bob".into(), "carol".into()]),
                ..Default::default()
            },
        );
        assert!(!permissions::can_block_in(&ws, "g"));
        assert_eq!(block_offer(&ws, "g", "bob", "bob", Some("bob")), None);
        // Nothing is blocked there; a stray flag hides as in a 1:1 room.
        assert_eq!(author_mark(&ws, "g", &msg("g", "bob", None)), None);
        set_sub(&mut ws, "g", |s| s.blocker = Some(true));
        assert_eq!(
            author_mark(&ws, "g", &msg("g", "carol", None)),
            Some(AuthorMark::Blocked)
        );
        // Ignoring works in any room.
        set_sub(&mut ws, "g", |s| {
            s.blocker = None;
            s.ignored = Some(vec!["carol".into()]);
        });
        assert_eq!(
            author_mark(&ws, "g", &msg("g", "carol", None)),
            Some(AuthorMark::Ignored)
        );
    }

    #[test]
    fn block_is_offered_for_the_dm_partner_only() {
        let mut ws = base();
        assert_eq!(
            block_offer(&ws, "d", "u-bob", "bob", Some("bob")),
            Some(false)
        );
        assert_eq!(
            block_offer(&ws, "d", "me", "me", Some("me")),
            None,
            "never oneself"
        );
        assert_eq!(block_offer(&ws, "d", "u-x", "someone", Some("bob")), None);
        assert_eq!(block_offer(&ws, "d", "u-bob", "bob", None), None);
        set_sub(&mut ws, "d", |s| s.blocker = Some(true));
        assert_eq!(
            block_offer(&ws, "d", "u-bob", "bob", Some("bob")),
            Some(true)
        );
        // Channels: report, no block.
        assert_eq!(block_offer(&ws, "r", "u-bob", "bob", Some("bob")), None);
        assert!(can_report(&ws, "u-bob"));
        assert!(!can_report(&ws, "me"));
        assert!(!can_report(&Workspace::new(), "u-bob"), "signed out");
    }

    #[test]
    fn descriptions() {
        assert_eq!(report_description("  spam \n"), Some("spam"));
        assert_eq!(report_description(" \t\n "), None);
        assert_eq!(report_description(""), None);
        let at = "é".repeat(MAX_REPORT_CHARS);
        assert!(report_fits(&at));
        assert!(!report_fits(&format!("{at}x")));
        assert!(report_fits(&"x".repeat(MAX_REPORT_CHARS)));
        assert!(!report_fits(&"x".repeat(MAX_REPORT_CHARS + 1)));
    }
}
