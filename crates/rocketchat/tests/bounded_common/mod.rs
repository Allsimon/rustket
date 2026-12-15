//! The one list of the gate's profiles, shared by the guard's test binaries
//! (`tests/bounded_fields.rs`, `tests/bounded_inflate.rs`).
//!
//! `bounded_fields` checks this list against every `pub static …: Profile` of
//! `src/bound/rules.rs` (guard 1c), so a profile added there and missed here
//! fails; every test that iterates [`profiles`] then sees it too. Each entry
//! carries the profile, its top table, its model type and the model's marks
//! type (as names, and as two functions that run the gate with them).
#![allow(clippy::unwrap_used, dead_code)]

use rocketchat::bound::{self, Bounded, GateError, Marks, Note, Profile, Refused, Rule, Table};
use rocketchat::e2e::DecryptedMessage;
use rocketchat::models::admin::{
    AdminRoom, AdminUser, ModerationReport, ReportUser, ReportedMessage, ReportedMessagesRow,
    UserInRole, UserReportsRow,
};
use rocketchat::models::{
    Contact, ContactChannel, DirectoryEntry, FileItem, Inquiry, JoinableCall, LivechatAgent,
    Message, ReadReceipt, Room, RoomParent, RoomRole, RoomSummary, Subscription, Team,
    TeamAutocompleteItem, TeamMember, User, UserSummary, VideoConfUser, VideoConference, Visitor,
};
use rocketchat::rest::RawUserWithoutKey;
use serde_json::Value;

/// What [`ProfileEntry::walk`] gives: the walked value, the marks as JSON,
/// the weight.
pub type Walked = (Value, Value, u32);

/// What [`ProfileEntry::check`] gives: the walk under the profile with its
/// model's marks type, and the marks compared with notes of the walk.
pub struct Checked {
    /// The walked value.
    pub value: Value,
    pub weight: u32,
    /// The walk's marks are empty.
    pub empty: bool,
    /// Per note asked about: the marks hold it (merging the marks of that one
    /// note into them changes nothing).
    pub held: Vec<bool>,
    /// Per note asked about: the marks type keeps it (its marks of that one
    /// note are not empty).
    pub kept: Vec<bool>,
    /// The marks (`Debug`), for failure messages.
    pub marks: String,
}

/// One profile of `src/bound/rules.rs`.
pub struct ProfileEntry {
    /// The name of its `static` (equal to `profile.name`, checked by guard 1c).
    pub name: &'static str,
    pub profile: &'static Profile,
    /// `profile.table`.
    pub table: &'static Table,
    /// The model the gate makes under this profile (`std::any::type_name`).
    pub model: &'static str,
    /// The model's [`Bounded::Marks`] type (`std::any::type_name`).
    pub marks: &'static str,
    /// [`bound::walk_ref`] with the marks type: the walked value, the marks as
    /// JSON (as the cache stores them; `{}`-like or `null` when empty), the weight.
    pub walk: fn(&Value) -> Result<Walked, Refused>,
    /// [`bound::from_value_weighed`] into the model: the gate's walk, then the
    /// model's `from_walked`. The weight on success. (`TeamMember` and
    /// `UserReportsRow` have a check before the walk in their `gate`, which
    /// this does not run.)
    pub gate: fn(Value) -> Result<u32, GateError>,
    /// [`bound::walk_ref`] with the marks type, its marks compared with the
    /// given notes (the inflation test, `tests/bounded_inflate.rs`).
    pub check: fn(&Value, &[Note]) -> Result<Checked, Refused>,
}

fn checked<M: Marks>(value: Value, w: bound::Walked<M>, notes: &[Note]) -> Checked {
    let one = |n: &Note| M::from_notes(std::slice::from_ref(n));
    Checked {
        value,
        weight: w.weight,
        empty: w.marks.is_empty(),
        held: notes
            .iter()
            .map(|n| {
                let mut m = w.marks.clone();
                m.merge(&one(n));
                m == w.marks
            })
            .collect(),
        kept: notes.iter().map(|n| !one(n).is_empty()).collect(),
        marks: format!("{:?}", w.marks),
    }
}

macro_rules! profiles {
    ($($p:ident => $model:ty),+ $(,)?) => {
        vec![$(ProfileEntry {
            name: stringify!($p),
            profile: &bound::$p,
            table: bound::$p.table,
            model: std::any::type_name::<$model>(),
            marks: std::any::type_name::<<$model as Bounded>::Marks>(),
            walk: |v| {
                bound::walk_ref::<<$model as Bounded>::Marks>(v, &bound::$p).map(|(out, w)| {
                    (out, serde_json::to_value(&w.marks).unwrap(), w.weight)
                })
            },
            gate: |v| bound::from_value_weighed::<$model>(v, &bound::$p).map(|(_, w)| w),
            check: |v, notes| {
                bound::walk_ref::<<$model as Bounded>::Marks>(v, &bound::$p)
                    .map(|(out, w)| checked(out, w, notes))
            },
        }),+]
    };
}

/// Every profile, each once, in the order of `rules.rs`.
pub fn profiles() -> &'static [ProfileEntry] {
    static LIST: std::sync::OnceLock<Vec<ProfileEntry>> = std::sync::OnceLock::new();
    LIST.get_or_init(|| {
        profiles!(
            MESSAGE => Message,
            OUTBOX => Message,
            PLAINTEXT => DecryptedMessage,
            LAST_MESSAGE => Message,
            ROOM => Room,
            SUBSCRIPTION => Subscription,
            USER => User,
            INQUIRY => Inquiry,
            USER_SUMMARY => UserSummary,
            VIDEO_CONF_USER => VideoConfUser,
            ADMIN_USER => AdminUser,
            ADMIN_ROOM => AdminRoom,
            TEAM_MEMBER => TeamMember,
            ROOM_SUMMARY => RoomSummary,
            ROOM_PARENT => RoomParent,
            TEAM_AUTOCOMPLETE => TeamAutocompleteItem,
            DIRECTORY_ENTRY => DirectoryEntry,
            FILE_ITEM => FileItem,
            USER_IN_ROLE => UserInRole,
            VIDEO_CONFERENCE => VideoConference,
            READ_RECEIPT => ReadReceipt,
            ROOM_ROLE => RoomRole,
            JOINABLE_CALL => JoinableCall,
            VISITOR => Visitor,
            CONTACT_CHANNEL => ContactChannel,
            CONTACT => Contact,
            LIVECHAT_AGENT => LivechatAgent,
            TEAM => Team,
            RAW_USER_WITHOUT_KEY => RawUserWithoutKey,
            REPORT_USER => ReportUser,
            REPORTED_MESSAGES_ROW => ReportedMessagesRow,
            USER_REPORTS_ROW => UserReportsRow,
            REPORTED_MESSAGE => ReportedMessage,
            MODERATION_REPORT => ModerationReport,
        )
    })
}

/// The last segment of a type name (`rocketchat::models::Message` → `Message`).
pub fn short(type_name: &str) -> &str {
    type_name.rsplit("::").next().unwrap_or(type_name)
}

/// Every table any profile reaches ([`Profile::tables`]), each once, in the
/// order of [`profiles`].
pub fn reached_tables() -> Vec<&'static Table> {
    let mut out: Vec<&'static Table> = Vec::new();
    for p in profiles() {
        for t in p.profile.tables() {
            if !out.iter().any(|o| std::ptr::eq(*o, t)) {
                out.push(t);
            }
        }
    }
    out
}

/// The table a rule leads into, if any: `Object`, `List` of objects,
/// `Attachments`, `Reactions`, or a nested `Record`'s top table.
pub fn table_of(r: &Rule) -> Option<&'static Table> {
    match r.class {
        bound::Class::Object(t) | bound::Class::Attachments(t) | bound::Class::Reactions(t) => {
            Some(t)
        }
        bound::Class::Record(p) => Some(p.table),
        bound::Class::List(l) => match l.elem {
            bound::Elem::Object(t) => Some(t),
            bound::Elem::Str(..) => None,
        },
        _ => None,
    }
}

/// The first path (fewest steps, then rule order) of rules from `p`'s top
/// table to `t`: empty for the top table itself, `None` when `p` does not
/// reach `t`. Each rule's [`table_of`] is the next table.
pub fn path_to(p: &Profile, t: &Table) -> Option<Vec<&'static Rule>> {
    let mut seen: Vec<(&'static Table, Vec<&'static Rule>)> = vec![(p.table, Vec::new())];
    let mut i = 0;
    while i < seen.len() {
        let (at, path) = (seen[i].0, seen[i].1.clone());
        if std::ptr::eq(at, t) {
            return Some(path);
        }
        for r in at.rules {
            if let Some(next) = table_of(r)
                && !seen.iter().any(|(s, _)| std::ptr::eq(*s, next))
            {
                let mut longer = path.clone();
                longer.push(r);
                seen.push((next, longer));
            }
        }
        i += 1;
    }
    None
}
