//! The guard, part B (design §3.12, guards 4 and 5): every rule of every
//! table a profile reaches is inflated past its bound and given every
//! foreign shape, and each profile's ceiling is computed from the tables,
//! pinned, and reached by a record built for weight.
//!
//! Generated, not listed: the sites come from [`bounded_common::profiles`]
//! (kept complete by guard 1c) through [`bound::Profile::tables`], one site
//! per rule of each reached table, placed at the first path from the
//! profile's top table ([`bounded_common::path_to`]). What a rule may do is
//! read from its class, `over`, mark and list rule through exhaustive
//! `match`es: a new [`Class`], [`Over`], [`Short`], [`Keep`], [`Elem`],
//! [`Mark`], [`Flag`] or [`Total`] does not compile until this file knows
//! it. A rule that cannot be inflated says why by its class; a combination
//! the walk does not honour fails by name (a cut class whose `over` is not
//! `Cut`, `Over::Cut` on an exact class, a cut class in an `Any` slot).
//!
//! - Guard 4 (a): every string, raw value and date at its bound (unchanged;
//!   a raw value or date also within `n` bytes of JSON text) and one unit
//!   past it (the rule's `over`; a cut keeps exactly the input's first
//!   units), every list entry string too; (b) every list at `max + 1` tiny
//!   entries (at most `max` kept, the right end, the total); (c) every `md`
//!   node-dense to `MAX_MD_NODES` and one past, every attachment list at 129
//!   entries and 5 levels; (d) every slot given each JSON shape that is not
//!   its class's own (`null`, a boolean, a number, a string, the heaviest
//!   256-byte array, an object): removed, a surrogate, the record refused,
//!   or kept, as the design's class table says, carried up the containers,
//!   and what is kept within its rule's most weight ([`value_max`]). A site
//!   under a rule its table omits must lose its container. In every case the
//!   record is refused only by a `Refuse` rule, the model never gives
//!   `Invalid` outside [`INVALID_BY_DESIGN`] (mode d: where a foreign shape
//!   sits in an optional or required slot, as before the gate), the marks
//!   hold the notes the rule promises (and none where nothing was cut; a
//!   note the marks type cannot keep is listed in [`UNKEPT_MARKS`]), the
//!   weight lies between the bytes of the strings kept and every value at
//!   `VALUE_COST` with its key and string bytes ([`generic_weight`]: this
//!   test's own measure), and within its budget plus [`slack`] plus the
//!   parts apart from the budget ([`over_budget`]).
//! - Guard 5a: the most weight the walk can keep per profile ([`ceiling`]),
//!   a nested record as its encloser counts it ([`extra_max`]), pinned in
//!   [`CEILINGS`]; orders 1 and 2 fit the budget (W1) except the profiles
//!   of [`W1_OVER`].
//! - Guard 5b: one record per profile built for weight ([`heavy_record`]):
//!   not refused, not invalid, its must-keep parts whole, its weight at most
//!   the pinned ceiling and at least nine tenths of it (else listed in
//!   [`LOOSE`]). A ceiling that misses what a record keeps fails here. The
//!   same record with its Head and Tail lists doubled ([`overfilled`]) must
//!   be trimmed back within its ceiling and budget.
//!
//! What the walk keeps beyond the rule (found by this guard and the reader
//! of part B; pinned by the cases named, left as they are: each costs
//! accounting, not held memory, since the walked copy is dropped after
//! `from_walked` and every collection charges the weight the walk measured;
//! changing any of them changes the gate and is the owner's decision):
//!
//! - A date slot keeps any JSON value of up to `MAX_FIXED` bytes of
//!   `json_size` (`walk.rs` `fits` takes every shape for `Fixed(Date)`, and
//!   `field`'s `Fixed` branch checks only the size): up to 21,762
//!   ([`raw_max`]). A lenient slot's model then reads none, an optional one
//!   rejects the record as it did before the gate. Mode d, [`KEPT_FOREIGN`].
//! - A number or boolean in an `Any` slot keeps any JSON of up to
//!   `MAX_FIXED` bytes the same way (`fits` returns `true` for every `Any`
//!   slot): TEAM `type`, VIDEO_CONFERENCE `status`, up to 21,762; their
//!   models read `Unknown`. Mode d, [`KEPT_FOREIGN`]; TEAM's ceiling.
//! - `null` is kept in every slot, also at a key its table omits (`field`
//!   returns `null` before it reads `omit`): one value and its key; at an
//!   omitted Head or Tail key past the budget by that base ([`slack`]); in
//!   an identifier entry it counts nothing to the entry's own cost (a light
//!   mention with its three omitted keys `null` weighs 1,560 to an encloser
//!   for 48). Mode d, every ceiling with an omitted rule.
//! - A key its table omits keeps the surrogate of a wrong type in an
//!   optional or required slot, not only `null` (`field` tests `fits`
//!   before it reads `omit`): a room's `lastMessage` keeps `"avatar": false`
//!   for `"avatar": 1`. One value and its key, as the `null` above; the
//!   model rejects it as it did before the gate. Mode d,
//!   `an_omitted_key_keeps_the_surrogate_of_a_wrong_type`.
//! - A raw value's and a date's bound counts the bytes held (`json_size`),
//!   not JSON text: a string of characters JSON escapes (control
//!   characters, `"`, `\`) is kept at its bound and serializes to up to six
//!   times as much. Weight and memory count the bytes held. Mode a,
//!   `… of control characters` ([`json_escaped`]).
//! - A reaction's `names` without `usernames` is kept as it came (`walk.rs`
//!   `reaction`, its first branch): no LABEL cut, no MAX_REACTION_USERS cap;
//!   weighed as identifier entries within the message's order-3 share.
//!   Mode a, `… names without usernames …`.
//! - A nested `Record` is weighed by its encloser with `weight` (`field`
//!   drops the nested walk's weight), every value at `VALUE_COST` where the
//!   nested profile counted identifier entries at `ID_ENTRY_COST`: a
//!   report's message and a room's last message up to their own ceiling
//!   plus [`extra_max`], several times their own weight (guard 5a prints
//!   both). Guard 5a, 5b.
//! - Lists and labels at a must-keep order (`Short::Keep` at orders 1 and 2)
//!   weigh what their field bounds allow, whatever the budget: [`W1_OVER`].
//! - The attachment list keeps `[]` when even its base does not fit
//!   (`budget`, `Short::Attachments`): over the budget by that base
//!   ([`slack`]).
//!
//! What this file cannot see: [`kept_parts`] splits a record's weight into
//! the parts the budget governs and those apart from it through
//! [`part_weight`], a copy of `walk.rs` `field_weight` (private); a class
//! the walk weighs another way than the copy (special-cased there, not
//! here, or the reverse) moves that split unseen. The total is checked
//! without the copy (the bounds above, and 5b's pinned ceilings).
//!
//! What this file does not pin: a single rule's bound (a label's length, a
//! list's count, a raw value's bytes) when the record's budget absorbs it.
//! Guard 4 reads every bound from the table, so a changed bound is tested at
//! its new value; guard 5 pins only each record's ceiling, which does not
//! move while the budget already caps what the record can keep (doubling
//! MESSAGE `alias`'s bound, or REPLIES' count from 20,000 to 25,000, passes).
//! The visible decision is then the table's own diff in `bound/rules.rs`.
//!
//! One record is held at a time per test; the cases run in a loop, not in
//! parallel.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod bounded_common;

use std::collections::BTreeMap;

use bounded_common::{Checked, ProfileEntry, path_to, profiles, table_of};
use rocketchat::bound::{
    self, Class, Elem, Fixed, Flag, GateError, ID_ENTRY_COST, Keep, ListRule, MAX_FIXED,
    MAX_VALUE_DEPTH, Mark, Note, Over, PREVIEW_META_KEYS, Profile, Rule, Short, Slot, Table, Total,
    VALUE_COST,
};
use rocketchat::models::md::{MAX_MD_NODES, MAX_MD_TEXT_BYTES};
use serde_json::{Map, Value, json};

// The walk's structural limits are private to `bound::walk`; they are
// pinned here (a change there fails the cases that read them).
/// `walk::MAX_ATTACHMENT_DEPTH`.
const MAX_ATTACHMENT_DEPTH: usize = 4;
/// `walk::MAX_ATTACHMENTS_PER_LEVEL`.
const MAX_ATTACHMENTS_PER_LEVEL: usize = 128;
/// `walk::MAX_REACTION_KEYS`.
const MAX_REACTION_KEYS: usize = 256;
/// `walk::MAX_META_ENTRIES`.
const MAX_META_ENTRIES: usize = 32;
/// `walk::MAX_FIELD_VALUE`.
const MAX_FIELD_VALUE: usize = 16 * 1024;
/// `walk::MAX_ATTACHMENTS`.
const MAX_ATTACHMENTS: usize = 512;
/// The key every path's reaction is placed under.
const REACTION_KEY: &str = "r";
const ELLIPSIS: char = '…';

// ===== Sites =====

/// A rule of a table some profile reaches, placed at the first path.
struct Site {
    entry: &'static ProfileEntry,
    /// The rules from the profile's top table to `table`.
    path: Vec<&'static Rule>,
    table: &'static Table,
    rule: &'static Rule,
}

impl Site {
    fn name(&self) -> String {
        let mut s = format!("{}:", self.entry.name);
        for h in &self.path {
            s.push_str(h.key);
            s.push('.');
        }
        format!(
            "{s}{} ({}.{})",
            self.rule.key, self.table.name, self.rule.key
        )
    }

    /// Inside a `reactions` value (walked by the reaction walk, not its table).
    fn in_reaction(&self) -> bool {
        self.path
            .last()
            .is_some_and(|h| matches!(h.class, Class::Reactions(_)))
    }

    /// The attachment level of the site's table within the record it is
    /// walked in (0 outside attachments).
    fn attachment_level(&self) -> usize {
        self.path[self.record_from()..]
            .iter()
            .filter(|h| matches!(h.class, Class::Attachments(_)))
            .count()
    }

    /// Where the hops of the innermost walked record start.
    fn record_from(&self) -> usize {
        self.path
            .iter()
            .rposition(|h| matches!(h.class, Class::Record(_)))
            .map_or(0, |i| i + 1)
    }

    /// Walked in the entry's own profile (not in a nested record).
    fn at_top_record(&self) -> bool {
        self.record_from() == 0
    }

    /// Inside a top-level attachment of the record the walk notes cuts for
    /// (`Mark::AttachmentCut` needs a top-level index, outside a nested record).
    /// The first hop whose rule the table omits: the walk removes it, so
    /// nothing under it is ever kept.
    fn omitted_hop(&self) -> Option<usize> {
        self.path.iter().position(|h| h.omit)
    }

    fn under_top_attachment(&self) -> bool {
        self.attachment_level() > 0
    }
}

fn sites() -> Vec<Site> {
    let mut out = Vec::new();
    for entry in profiles() {
        for table in entry.profile.tables() {
            let path = path_to(entry.profile, table)
                .unwrap_or_else(|| panic!("{} lists {} but no path", entry.name, table.name));
            for rule in table.rules {
                out.push(Site {
                    entry,
                    path: path.clone(),
                    table,
                    rule,
                });
            }
        }
    }
    out
}

// ===== Building a record =====

/// The keys a table's object is seeded with: every `Refuse` key set to
/// `"id"` (the identifiers that place a record; elsewhere harmless).
fn seed(t: &Table) -> Map<String, Value> {
    t.rules
        .iter()
        .filter(|r| r.over == Over::Refuse)
        .map(|r| (r.key.to_owned(), json!("id")))
        .collect()
}

/// The value a hop holds around the object of its table.
fn hop_value(hop: &Rule, inner: Value) -> Value {
    match hop.class {
        Class::Object(_) | Class::Record(_) => inner,
        Class::List(_) | Class::Attachments(_) => json!([inner]),
        Class::Reactions(_) => json!({ REACTION_KEY: inner }),
        _ => panic!("{} leads into no table", hop.key),
    }
}

/// The record with `fields` set on the object at the end of `path`.
fn place(site: &Site, fields: Map<String, Value>) -> Value {
    let mut tables: Vec<&Table> = vec![site.entry.table];
    tables.extend(site.path.iter().map(|h| table_of(h).unwrap()));
    let mut v = seed(tables[tables.len() - 1]);
    v.extend(fields);
    let mut v = Value::Object(v);
    for i in (0..site.path.len()).rev() {
        let hop = site.path[i];
        let mut parent = seed(tables[i]);
        parent.insert(hop.key.to_owned(), hop_value(hop, v));
        v = Value::Object(parent);
    }
    v
}

/// The object at the end of `path` in a walked record, or where it was lost.
fn at_path<'a>(out: &'a Value, path: &[&Rule]) -> Result<&'a Value, String> {
    let mut v = out;
    for (i, hop) in path.iter().enumerate() {
        let x = v
            .get(hop.key)
            .ok_or_else(|| format!("container `{}` (hop {i}) is gone", hop.key))?;
        v = match hop.class {
            Class::Object(_) | Class::Record(_) => x,
            Class::List(_) | Class::Attachments(_) => x
                .get(0)
                .ok_or_else(|| format!("entry of `{}` (hop {i}) is gone", hop.key))?,
            Class::Reactions(_) => x
                .get(REACTION_KEY)
                .ok_or_else(|| format!("reaction of `{}` (hop {i}) is gone", hop.key))?,
            _ => return Err(format!("`{}` leads into no table", hop.key)),
        };
    }
    Ok(v)
}

/// `notes` as the record's walk holds them: wrapped once per nested record
/// among the first `level` hops (innermost first).
fn wrap(path: &[&Rule], level: usize, mut notes: Vec<Note>) -> Vec<Note> {
    for hop in path[..level].iter().rev() {
        if matches!(hop.class, Class::Record(_)) && !notes.is_empty() {
            notes = vec![Note::LastMessage(notes)];
        }
    }
    notes
}

// ===== Strings =====

/// How a class measures its bound.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Unit {
    Bytes,
    Chars,
}

fn unit(c: Class) -> Unit {
    match c {
        Class::Label => Unit::Chars,
        _ => Unit::Bytes,
    }
}

/// A string of exactly `n` units, ASCII or made of two-byte characters
/// (bytes: `n - 1` ASCII and one `é`, so a byte cut at `n - 1` falls inside
/// it; chars: `é` only).
fn string(n: usize, u: Unit, wide: bool) -> String {
    match (u, wide) {
        (_, false) => "x".repeat(n),
        (Unit::Chars, true) => "é".repeat(n),
        (Unit::Bytes, true) if n >= 2 => format!("{}é", "x".repeat(n - 2)),
        (Unit::Bytes, true) => "x".repeat(n),
    }
}

/// The first `n` units of `s`; bytes down to a character boundary.
fn prefix(s: &str, n: usize, u: Unit) -> &str {
    match u {
        Unit::Chars => s.char_indices().nth(n).map_or(s, |(i, _)| &s[..i]),
        Unit::Bytes => {
            let mut at = n.min(s.len());
            while !s.is_char_boundary(at) {
                at -= 1;
            }
            &s[..at]
        }
    }
}

fn len_in(s: &str, u: Unit) -> usize {
    match u {
        Unit::Bytes => s.len(),
        Unit::Chars => s.chars().count(),
    }
}

/// Whether a class is a string class, and how it treats a value past its
/// bound: `Some(true)` cut, `Some(false)` exact.
fn string_kind(c: Class) -> Option<bool> {
    match c {
        Class::Id
        | Class::Username
        | Class::KeyId
        | Class::Token
        | Class::Url
        | Class::NameList
        | Class::Key
        | Class::Blob => Some(false),
        Class::Label | Class::LabelBytes | Class::Prose | Class::Text => Some(true),
        Class::Md
        | Class::MdPreview
        | Class::Value
        | Class::Exempt
        | Class::Fixed(_)
        | Class::Object(_)
        | Class::List(_)
        | Class::Reactions(_)
        | Class::Attachments(_)
        | Class::UrlMeta
        | Class::FieldValue
        | Class::Record(_) => None,
    }
}

/// The promise of a raw value or a date kept at its bound, without the
/// gate's own measure: its JSON text is at most `n` bytes. True of the
/// padded inputs it checks (plain ASCII), not of every value: `json_size`
/// counts the bytes held, not escapes ([`json_escaped`]).
fn json_at_most(key: &'static str, n: usize) -> Option<ExtraCheck> {
    Some(Box::new(move |o: &Value| match o.get(key) {
        Some(v) if serde_json::to_string(v).unwrap().len() > n => Err(format!(
            "kept {} bytes of JSON text; the rule keeps at most {n}",
            serde_json::to_string(v).unwrap().len()
        )),
        _ => Ok(()),
    }))
}

/// The other side of [`json_at_most`]: a raw value at its bound whose
/// string is all control characters ([`escaped_value`]) is kept and weighs
/// at most [`raw_max`] of its bound, but its JSON text is longer than `n`:
/// each byte `json_size` counts once is as long in text as serde_json
/// escapes it, the factor derived here, not pasted.
fn json_escaped(key: &'static str, n: usize) -> Option<ExtraCheck> {
    Some(Box::new(move |o: &Value| {
        let Some(v) = o.get(key) else {
            return Err("the escaped value is gone".into());
        };
        let text = |x: &Value| serde_json::to_string(x).unwrap().len();
        let size = |x: &Value| bound::json_size(x, usize::MAX, MAX_VALUE_DEPTH).unwrap();
        // What one control character adds to the gate's measure and to text.
        let (one, none) = (json!("\u{1}"), json!(""));
        let (held, written) = (size(&one) - size(&none), text(&one) - text(&none));
        let bytes = v["k"].as_str().map_or(0, str::len);
        let mut empty = v.clone();
        empty["k"] = none;
        let want = text(&empty) + bytes * written / held;
        if written <= held || size(v) != n || text(v) != want || text(v) <= n {
            return Err(format!(
                "{bytes} control characters at json_size {}: {} bytes of JSON text, expected {want} ({written} per byte held, over {n})",
                size(v),
                text(v)
            ));
        }
        if bound::value_weight(v) > raw_max(n) {
            return Err(format!(
                "the escaped value weighs {}, over its rule's most {}",
                bound::value_weight(v),
                raw_max(n)
            ));
        }
        Ok(())
    }))
}

/// [`sized_value`] with its string made of control characters.
fn escaped_value(n: usize) -> Value {
    let mut v = sized_value(n);
    let len = v["k"].as_str().unwrap().len();
    v["k"] = json!("\u{1}".repeat(len));
    v
}

/// A raw value whose `json_size` (the gate's measure) is exactly `n`.
fn sized_value(n: usize) -> Value {
    let v = padded(json!({ "k": "" }), "k", n, MAX_VALUE_DEPTH);
    assert_eq!(
        bound::json_size(&v, usize::MAX, MAX_VALUE_DEPTH),
        Some(n),
        "the sized value's measure"
    );
    v
}

/// A date the model reads, of exactly `n` bytes of `json_size`.
fn sized_date(n: usize) -> Value {
    let v = padded(json!({ "$date": 1, "pad": "" }), "pad", n, 4);
    assert_eq!(
        bound::json_size(&v, usize::MAX, 4),
        Some(n),
        "the sized date"
    );
    v
}

/// `v` with its string under `key` grown to make its `json_size` `n`.
fn padded(mut v: Value, key: &str, n: usize, depth: usize) -> Value {
    let empty = bound::json_size(&v, usize::MAX, depth).unwrap();
    v[key] = json!("x".repeat(n.saturating_sub(empty)));
    v
}

/// A raw value `depth` levels deep.
fn deep(depth: usize) -> Value {
    let mut v = json!(1);
    for _ in 1..depth {
        v = json!({ "d": v });
    }
    v
}

// ===== Expectations =====

/// What the walk must leave at the site.
#[derive(Debug)]
enum Leaf {
    /// The input value, unchanged.
    Same,
    Absent,
    Is(Value),
    /// A string cut from the input: exactly the input's first `keep` units
    /// (bytes: down to a character boundary) and `…` when `tail`, at most
    /// `max` units.
    Cut {
        max: usize,
        keep: usize,
        u: Unit,
        tail: bool,
    },
    /// The object holding the key is dropped (checked at the last hop).
    EntryGone,
    /// The object holding the key is gone from its container key (a refused
    /// nested record).
    RecordGone,
    /// Checked by the case's own check.
    Extra,
    /// The container of this hop is removed (an omitted rule).
    OmittedAt(usize),
    /// In the object `level` hops down, `key` holds `want` (absent: `None`);
    /// what is kept weighs no more than its rule's [`value_max`].
    At {
        level: usize,
        key: &'static str,
        want: Option<Value>,
    },
}

struct Expect {
    refused: bool,
    leaf: Leaf,
    /// Notes at the leaf's level (wrapped by the walk's nested records).
    notes: Vec<Note>,
    /// Notes at the parent's level (a dropped entry notes its container).
    parent_notes: Vec<Note>,
    /// Something of a known field was cut or dropped (`Profile::pruned`).
    changed: bool,
}

impl Expect {
    fn same() -> Self {
        Self {
            refused: false,
            leaf: Leaf::Same,
            notes: Vec::new(),
            parent_notes: Vec::new(),
            changed: false,
        }
    }

    fn leaf(leaf: Leaf, notes: Vec<Note>) -> Self {
        Self {
            refused: false,
            leaf,
            notes,
            parent_notes: Vec::new(),
            changed: true,
        }
    }
}

/// The notes of a rule's mark for a value of `len` bytes.
fn mark_notes(site: &Site, mark: Option<Mark>, len: usize) -> Vec<Note> {
    match mark {
        None => Vec::new(),
        Some(Mark::TextCut) => vec![Note::TextCut(len as u64)],
        Some(Mark::AttachmentCut) if site.under_top_attachment() => vec![Note::AttachmentCut(0)],
        Some(Mark::AttachmentCut) => Vec::new(),
        Some(Mark::Flag(f)) => vec![Note::Flag(flag(f))],
    }
}

/// Every flag, by the record field the marks types keep it in. A new flag
/// does not compile until it is placed here.
fn flag(f: Flag) -> Flag {
    let _field: &str = match f {
        Flag::PartHidden => "partHidden",
        Flag::PayloadPruned => "payloadPruned",
        Flag::EncryptedTooLarge => "encryptedTooLarge / contentDropped",
        Flag::FnameCut => "fnameCut",
        Flag::TopicCut => "topicCut",
        Flag::AnnouncementCut => "announcementCut",
        Flag::DescriptionCut => "descriptionCut",
        Flag::NameOver => "nameOver",
        Flag::E2eKeyIdOver => "e2eKeyIdOver",
        Flag::CustomFieldsDropped => "customFieldsDropped",
        Flag::LivechatDataDropped => "livechatDataDropped",
        Flag::TagsCut => "tagsCut",
        Flag::TunreadCut => "tunreadCut",
        Flag::OldKeysCut => "oldKeysCut",
        Flag::NameCut => "nameCut",
        Flag::NicknameCut => "nicknameCut",
        Flag::UsernameOver => "usernameOver",
        Flag::StatusTextCut => "statusTextCut",
        Flag::BioCut => "bioCut",
        Flag::ReasonCut => "reasonCut",
        Flag::RolesCut => "rolesCut",
        Flag::EmailDropped => "emailDropped",
        Flag::MdDropped => "mdDropped",
        Flag::MentionsCut => "mentionsCut",
    };
    f
}

/// Every total, likewise.
fn total(t: Total) -> Total {
    let _field: &str = match t {
        Total::Replies => "repliesTotal",
        Total::Starred => "starredTotal",
        Total::Muted => "mutedTotal",
        Total::Unmuted => "unmutedTotal",
        Total::Rooms => "roomsTotal",
    };
    t
}

/// What dropping the object holding a key does at its container (the last
/// hop): a list notes its total and mark.
fn entry_gone_notes(site: &Site, entry: &Value) -> Vec<Note> {
    let Some(hop) = site.path.last() else {
        return Vec::new();
    };
    match hop.class {
        Class::Object(_) => mark_notes(site, hop.mark, 0),
        Class::List(l) => list_drop_notes(l, std::slice::from_ref(entry), 1),
        // A dropped attachment or nested record notes nothing; nothing else
        // leads into a table.
        _ => Vec::new(),
    }
}

/// The notes of a list that lost entries: its total (of `valid` entries)
/// and its mark when a dropped entry is shown.
fn list_drop_notes(l: &ListRule, dropped: &[Value], valid: usize) -> Vec<Note> {
    let mut notes = Vec::new();
    if let Some(t) = l.total {
        notes.push(Note::Total(total(t), valid as u32));
    }
    if let Some(f) = l.mark
        && l.shown.is_none_or(|s| dropped.iter().any(s))
    {
        notes.push(Note::Flag(flag(f)));
    }
    notes
}

/// A combination the walk does not honour as the rule states it.
#[derive(Debug)]
struct Unhonoured(String);

/// The expectation for a string class past its bound.
fn over_string(site: &Site, input: &Value) -> Result<Expect, Unhonoured> {
    let len = input.as_str().map_or(0, str::len);
    let r = site.rule;
    let cut = string_kind(r.class).unwrap();
    if cut {
        if r.slot == Slot::Any {
            return Err(Unhonoured(format!(
                "a cut class ({:?}) in an Any slot: the walk keeps a value of another type whole",
                r.class
            )));
        }
        if r.over != Over::Cut {
            return Err(Unhonoured(format!(
                "over {:?} on a cut class ({:?}): the walk cuts LABEL, PROSE and TEXT whatever `over` says",
                r.over, r.class
            )));
        }
        let tail = !matches!(r.class, Class::Text);
        // LABEL: one character for the '…'; LABEL_BYTES and PROSE: its three
        // bytes; TEXT: nothing appended.
        let keep = match r.class {
            Class::Label => r.bound - 1,
            Class::Text => r.bound,
            _ => r.bound - ELLIPSIS.len_utf8(),
        };
        return Ok(Expect::leaf(
            Leaf::Cut {
                max: r.bound,
                keep,
                u: unit(r.class),
                tail,
            },
            mark_notes(site, r.mark, len),
        ));
    }
    let notes = mark_notes(site, r.mark, len);
    Ok(match r.over {
        Over::Refuse => refuse_expect(site),
        Over::Remove => Expect::leaf(Leaf::Absent, notes),
        Over::Empty => Expect::leaf(Leaf::Is(json!("")), notes),
        Over::DropEntry => drop_entry_expect(site, input),
        Over::CutChars(n) => Expect::leaf(
            Leaf::Cut {
                max: n + 1,
                keep: n,
                u: Unit::Chars,
                tail: true,
            },
            notes,
        ),
        Over::Cut => {
            return Err(Unhonoured(format!(
                "over Cut on an exact class ({:?}): the walk removes the value",
                r.class
            )));
        }
    })
}

fn refuse_expect(site: &Site) -> Expect {
    match site.path.last() {
        None => Expect {
            refused: true,
            ..Expect::same()
        },
        Some(h) if matches!(h.class, Class::Record(_)) => Expect::leaf(Leaf::RecordGone, vec![]),
        // In a nested table an identifier that places nothing is removed.
        Some(_) => Expect::leaf(Leaf::Absent, mark_notes(site, site.rule.mark, 0)),
    }
}

/// `input` at the site makes its object be dropped; the container sees that
/// object (a list's `shown` reads it).
fn drop_entry_expect(site: &Site, input: &Value) -> Expect {
    let mut entry = seed(site.table);
    entry.insert(site.rule.key.to_owned(), input.clone());
    let mut e = Expect::leaf(Leaf::EntryGone, Vec::new());
    e.parent_notes = entry_gone_notes(site, &Value::Object(entry));
    e
}

// ===== Cases =====

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Mode {
    /// Strings and values at their bound and past it.
    Bound,
    /// Lists one entry past their count.
    Count,
    /// `md` density and attachment nesting.
    Shape,
    /// Every JSON shape that is not the rule's own.
    Foreign,
}

struct Case {
    mode: Mode,
    what: String,
    record: Value,
    /// The value placed at the site's key (for `Leaf::Same` and cuts).
    input: Value,
    expect: Expect,
    /// A sibling the rule drops when it cuts (`msg` drops `md`).
    sibling: Option<&'static str>,
    /// Extra checks on the walked object at the site.
    extra: Option<ExtraCheck>,
    /// The model may reject the record (a foreign shape in an optional or
    /// required slot, as it did before the gate).
    may_invalid: bool,
}

/// A case's own check of the walked object at its site.
type ExtraCheck = Box<dyn Fn(&Value) -> Result<(), String>>;

/// Why a rule makes no case in a mode.
#[derive(Debug)]
enum NoCase {
    /// Its class has a fixed JSON size (a boolean or a number).
    FixedSize,
    /// A container: its table's rules are sites of their own.
    Container,
    /// Shaped in another mode.
    OtherMode,
}

/// The one case of a site under an omitted rule: whatever it holds, the
/// container is removed.
fn case_omitted(site: &Site, hop: usize, mode: Mode) -> Option<Case> {
    let r = site.rule;
    let input = match r.class {
        Class::Fixed(_) => json!(1),
        _ => json!("x"),
    };
    Some(Case {
        mode,
        what: format!("under omitted `{}`", site.path[hop].key),
        record: place(site, Map::from_iter([(r.key.to_owned(), input.clone())])),
        input,
        expect: Expect {
            leaf: Leaf::OmittedAt(hop),
            ..Expect::same()
        },
        sibling: None,
        may_invalid: false,
        extra: None,
    })
}

fn cases_bound(site: &Site) -> Result<Result<Vec<Case>, NoCase>, Unhonoured> {
    let r = site.rule;
    if let Some(hop) = site.omitted_hop() {
        return Ok(Ok(case_omitted(site, hop, Mode::Bound)
            .into_iter()
            .collect()));
    }
    if site.in_reaction() {
        return Ok(Ok(reaction_entry_cases(site)));
    }
    let one = |what: String, input: Value, expect: Expect| -> Case {
        let mut fields = Map::new();
        fields.insert(r.key.to_owned(), input.clone());
        let sibling = r.drops;
        if let Some(d) = sibling {
            fields.insert(d.to_owned(), json!([]));
        }
        Case {
            mode: Mode::Bound,
            what,
            record: place(site, fields),
            input,
            expect,
            sibling,
            may_invalid: false,
            extra: None,
        }
    };
    let omit = |e: Expect| -> Expect {
        if r.omit && !e.refused && !matches!(e.leaf, Leaf::RecordGone) {
            Expect {
                leaf: Leaf::Absent,
                notes: Vec::new(),
                parent_notes: Vec::new(),
                changed: false,
                refused: false,
            }
        } else {
            e
        }
    };
    let mut out = Vec::new();
    match r.class {
        Class::Id
        | Class::Username
        | Class::KeyId
        | Class::Token
        | Class::Url
        | Class::NameList
        | Class::Key
        | Class::Blob
        | Class::Label
        | Class::LabelBytes
        | Class::Prose
        | Class::Text => {
            let u = unit(r.class);
            let cut = string_kind(r.class) == Some(true);
            let wides: &[bool] = if cut { &[false, true] } else { &[false] };
            for &wide in wides {
                let s = string(r.bound, u, wide);
                out.push(one(
                    format!("at {} {u:?}", r.bound),
                    json!(s),
                    omit(Expect::same()),
                ));
                let s = string(r.bound + 1, u, wide);
                let e = over_string(site, &json!(s))?;
                out.push(one(
                    format!(
                        "at {} {u:?}{}",
                        r.bound + 1,
                        if wide { " (wide)" } else { "" }
                    ),
                    json!(s),
                    omit(e),
                ));
            }
            if cut {
                for (what, s, kept) in straddles(r.class, r.bound) {
                    let mut e = over_string(site, &json!(s))?;
                    e.leaf = Leaf::Is(json!(kept));
                    out.push(one(
                        format!("at {} {u:?} ({what})", r.bound + 1),
                        json!(s),
                        omit(e),
                    ));
                }
            }
        }
        Class::Value => {
            if r.over != Over::Remove {
                return Err(Unhonoured(format!(
                    "over {:?} on a VALUE: the walk removes a raw value past its bound",
                    r.over
                )));
            }
            let mut at = one(
                format!("json_size {}", r.bound),
                sized_value(r.bound),
                omit(Expect::same()),
            );
            at.extra = json_at_most(r.key, r.bound);
            out.push(at);
            let mut esc = one(
                format!("json_size {} of control characters", r.bound),
                escaped_value(r.bound),
                omit(Expect::same()),
            );
            if !r.omit {
                esc.extra = json_escaped(r.key, r.bound);
            }
            out.push(esc);
            out.push(one(
                format!("json_size {}", r.bound + 1),
                sized_value(r.bound + 1),
                omit(Expect::leaf(Leaf::Absent, mark_notes(site, r.mark, 0))),
            ));
        }
        Class::Exempt => {
            out.push(one(
                format!("depth {MAX_VALUE_DEPTH}"),
                deep(MAX_VALUE_DEPTH),
                omit(Expect::same()),
            ));
            out.push(one(
                format!("depth {}", MAX_VALUE_DEPTH + 1),
                deep(MAX_VALUE_DEPTH + 1),
                omit(Expect::leaf(Leaf::Absent, Vec::new())),
            ));
        }
        Class::Fixed(Fixed::Date) => {
            let mut at = one(
                format!("json_size {MAX_FIXED}"),
                sized_date(MAX_FIXED),
                omit(Expect::same()),
            );
            at.extra = json_at_most(r.key, MAX_FIXED);
            out.push(at);
            let past = match r.slot {
                Slot::Req => Leaf::Is(json!(false)),
                Slot::Lenient | Slot::Opt | Slot::Any => Leaf::Absent,
            };
            out.push(one(
                format!("json_size {}", MAX_FIXED + 1),
                sized_date(MAX_FIXED + 1),
                omit(Expect::leaf(past, Vec::new())),
            ));
        }
        Class::Fixed(Fixed::Bool | Fixed::UInt | Fixed::U32 | Fixed::Int | Fixed::Float) => {
            return Ok(Err(NoCase::FixedSize));
        }
        Class::List(l) => match l.elem {
            Elem::Str(c, b) => {
                let u = unit(c);
                let s = string(b, u, false);
                out.push(one(
                    format!("entry at {b}"),
                    json!([s]),
                    omit(Expect::same()),
                ));
                let s = json!(string(b + 1, u, false));
                let e = Expect::leaf(
                    Leaf::Is(json!([])),
                    list_drop_notes(l, std::slice::from_ref(&s), 1),
                );
                out.push(one(format!("entry at {}", b + 1), json!([s]), omit(e)));
            }
            Elem::Object(_) => return Ok(Err(NoCase::Container)),
        },
        Class::Object(_) | Class::Attachments(_) | Class::Record(_) => {
            return Ok(Err(NoCase::Container));
        }
        Class::Md | Class::MdPreview => return Ok(Err(NoCase::OtherMode)),
        Class::Reactions(_) => {
            let v = json!({"usernames": ["u"]});
            let key = |n: usize| json!({ "x".repeat(n): v.clone() });
            out.push(one("key at 255".into(), key(255), omit(Expect::same())));
            out.push(one(
                "key at 256".into(),
                key(256),
                omit(Expect::leaf(
                    Leaf::Is(json!({})),
                    vec![Note::MoreReactions(1)],
                )),
            ));
        }
        Class::UrlMeta => {
            let preview = PREVIEW_META_KEYS[0];
            let max = bound::MAX_URL;
            for (k, mark) in [(preview, true), ("other", false)] {
                let at_bound = json!({ k: "x".repeat(max) });
                out.push(one(format!("{k} at {max}"), at_bound, omit(Expect::same())));
                let notes = if mark {
                    vec![Note::Flag(Flag::PartHidden)]
                } else {
                    vec![]
                };
                out.push(one(
                    format!("{k} at {}", max + 1),
                    json!({ k: "x".repeat(max + 1) }),
                    omit(Expect::leaf(Leaf::Is(json!({})), notes)),
                ));
            }
            out.push(one(
                "key at 256".into(),
                json!({ "k".repeat(256): "x" }),
                omit(Expect::leaf(Leaf::Is(json!({})), vec![])),
            ));
        }
        Class::FieldValue => {
            out.push(one(
                format!("at {MAX_FIELD_VALUE}"),
                json!("x".repeat(MAX_FIELD_VALUE)),
                omit(Expect::same()),
            ));
            out.push(one(
                format!("at {}", MAX_FIELD_VALUE + 1),
                json!(string(MAX_FIELD_VALUE + 1, Unit::Bytes, true)),
                omit(Expect::leaf(
                    Leaf::Cut {
                        max: MAX_FIELD_VALUE,
                        keep: MAX_FIELD_VALUE - ELLIPSIS.len_utf8(),
                        u: Unit::Bytes,
                        tail: true,
                    },
                    vec![],
                )),
            ));
            for (what, s, kept) in byte_straddles(MAX_FIELD_VALUE, MAX_FIELD_VALUE - 3, "…") {
                out.push(one(
                    format!("at {} ({what})", MAX_FIELD_VALUE + 1),
                    json!(s),
                    omit(Expect::leaf(Leaf::Is(json!(kept)), vec![])),
                ));
            }
        }
    }
    Ok(Ok(out))
}

/// Inputs one unit past a cut class's bound with a multi-byte character on
/// either side of the cut, and exactly what the cut keeps: LABEL keeps
/// `bound - 1` characters (a four-byte one last kept, or first dropped);
/// the byte classes see [`byte_straddles`].
fn straddles(c: Class, bound: usize) -> Vec<(&'static str, String, String)> {
    match c {
        Class::Label => {
            let x = |n: usize| "x".repeat(n);
            vec![
                (
                    "a four-byte char last kept",
                    format!("{}😀{}", x(bound - 2), x(2)),
                    format!("{}😀…", x(bound - 2)),
                ),
                (
                    "a four-byte char first cut",
                    format!("{}😀{}", x(bound - 1), x(1)),
                    format!("{}…", x(bound - 1)),
                ),
            ]
        }
        Class::Text => byte_straddles(bound, bound, ""),
        _ => byte_straddles(bound, bound - ELLIPSIS.len_utf8(), "…"),
    }
}

/// `bound + 1` bytes with an `é` that ends at the byte cut `at` (kept whole:
/// `at` bytes) or crosses it (dropped: `at - 1` bytes), and what is kept,
/// `tail` appended.
fn byte_straddles(bound: usize, at: usize, tail: &str) -> Vec<(&'static str, String, String)> {
    let x = |n: usize| "x".repeat(n);
    vec![
        (
            "é ends at the cut",
            format!("{}é{}", x(at - 2), x(bound + 1 - at)),
            format!("{}é{tail}", x(at - 2)),
        ),
        (
            "é across the cut",
            format!("{}é{}", x(at - 1), x(bound - at)),
            format!("{}{tail}", x(at - 1)),
        ),
    ]
}

/// A site inside a reaction value: its `usernames` and `names` are walked
/// by the reaction walk (an over-long username is dropped with `names` at
/// its index and the reaction's original count noted; a name is cut as a
/// LABEL).
fn reaction_entry_cases(site: &Site) -> Vec<Case> {
    let r = site.rule;
    let users_max = bound::MAX_USERNAME;
    let mk = |what: String, fields: Value, expect: Expect, input: Value| Case {
        mode: Mode::Bound,
        what,
        record: place(site, fields.as_object().unwrap().clone()),
        input,
        expect,
        sibling: None,
        may_invalid: false,
        extra: None,
    };
    let mut out = match r.key {
        "usernames" => vec![
            mk(
                format!("username at {users_max}"),
                json!({"usernames": ["u".repeat(users_max)]}),
                Expect::same(),
                json!(["u".repeat(users_max)]),
            ),
            mk(
                format!("username at {}", users_max + 1),
                json!({"usernames": ["u".repeat(users_max + 1)], "names": ["n"]}),
                Expect::leaf(
                    Leaf::Is(json!([])),
                    vec![Note::ReactionTotal(REACTION_KEY.into(), 1)],
                ),
                json!(["u".repeat(users_max + 1)]),
            ),
        ],
        "names" => vec![
            mk(
                format!("name at {}", bound::MAX_LABEL),
                json!({"usernames": ["u"], "names": [string(bound::MAX_LABEL, Unit::Chars, true)]}),
                Expect::same(),
                json!([string(bound::MAX_LABEL, Unit::Chars, true)]),
            ),
            mk(
                format!("name at {}", bound::MAX_LABEL + 1),
                json!({"usernames": ["u"], "names": [string(bound::MAX_LABEL + 1, Unit::Chars, true)]}),
                Expect::leaf(
                    Leaf::Is(json!([format!(
                        "{}{ELLIPSIS}",
                        string(bound::MAX_LABEL - 1, Unit::Chars, true)
                    )])),
                    vec![],
                ),
                json!([string(bound::MAX_LABEL + 1, Unit::Chars, true)]),
            ),
        ],
        other => panic!(
            "{}: a reaction key the reaction walk does not read: {other}",
            site.name()
        ),
    };
    if r.key == "names" {
        // Kept beyond the rule: `names` without `usernames` is kept as it
        // came, past MAX_REACTION_USERS entries and past a LABEL each; the
        // budget weighs it as identifier entries inside the share.
        let mut names = vec![json!("n"); reaction_users_max()];
        names.push(json!(string(bound::MAX_LABEL + 1, Unit::Chars, true)));
        let names = json!(names);
        out.push(mk(
            format!(
                "{} names without usernames, one of {} chars",
                reaction_users_max() + 1,
                bound::MAX_LABEL + 1
            ),
            json!({ "names": names }),
            Expect::same(),
            names,
        ));
    }
    out
}

/// A tiny entry `i` of a list (distinguishable, within every class bound).
fn tiny_entry(e: &Elem, keep: Keep, i: usize) -> Value {
    match e {
        Elem::Str(..) => json!(format!("{i}")),
        Elem::Object(t) => {
            let mut o = seed(t);
            if let Some(r) = marker_rule(t) {
                o.insert(r.key.to_owned(), json!(format!("{i}")));
            }
            if let Keep::Newest(k) = keep {
                o.insert(k.to_owned(), json!({ "$date": i }));
            }
            Value::Object(o)
        }
    }
}

/// The string rule an object entry is told apart by: the first exact or cut
/// string rule that is not `Refuse`, not omitted.
fn marker_rule(t: &Table) -> Option<&'static Rule> {
    t.rules
        .iter()
        .find(|r| string_kind(r.class).is_some() && r.over != Over::Refuse && !r.omit)
}

/// The weight of one tiny entry as the budget counts it.
fn entry_weight(l: &ListRule, v: &Value) -> u64 {
    if l.id_cost {
        let bytes: usize = match v {
            Value::String(s) => s.len(),
            Value::Object(o) => o.values().filter_map(Value::as_str).map(str::len).sum(),
            _ => 0,
        };
        (bytes + ID_ENTRY_COST) as u64
    } else {
        bound::value_weight(v)
    }
}

/// The room a top-level budgeted list of a minimal record has.
fn list_room(site: &Site) -> Option<u64> {
    if !site.path.is_empty() {
        return None;
    }
    let p = site.entry.profile;
    let r = site.rule;
    match r.short {
        Short::Head | Short::Tail | Short::Fit(_) | Short::Drop(_) => {}
        Short::Keep | Short::Capped(_) | Short::Attachments => return None,
    }
    let remaining = (p.budget - VALUE_COST) as u64 - seed_weight(p.table);
    let share = p
        .shares
        .iter()
        .find(|(o, _)| *o == r.order)
        .map_or(remaining, |(_, s)| (*s as u64).min(remaining));
    Some(share)
}

/// The weight of a table's seed (its `Refuse` keys at `"id"`).
fn seed_weight(t: &Table) -> u64 {
    seed(t)
        .iter()
        .map(|(k, v)| k.len() as u64 + bound::value_weight(v))
        .sum()
}

fn cases_count(site: &Site) -> Option<Case> {
    let r = site.rule;
    if r.omit || site.omitted_hop().is_some() {
        return None;
    }
    if site.in_reaction() {
        if r.key != "usernames" {
            return None;
        }
        let max = reaction_users_max();
        let users: Vec<Value> = (0..=max).map(|i| json!(format!("{i}"))).collect();
        let last = users[max].clone();
        return Some(Case {
            mode: Mode::Count,
            what: format!("{} usernames", max + 1),
            record: place(site, Map::from_iter([("usernames".into(), json!(users))])),
            input: Value::Null,
            expect: Expect::leaf(
                Leaf::Extra,
                vec![Note::ReactionTotal(REACTION_KEY.into(), (max + 1) as u32)],
            ),
            sibling: None,
            may_invalid: false,
            extra: Some(Box::new(move |o: &Value| {
                let a = o["usernames"].as_array().ok_or("no usernames")?;
                if a.len() != max || a.last() != Some(&last) {
                    return Err(format!("kept {} usernames, last {:?}", a.len(), a.last()));
                }
                Ok(())
            })),
        });
    }
    match r.class {
        Class::List(l) => {
            let n = l.max + 1;
            let entries: Vec<Value> = (0..n).map(|i| tiny_entry(&l.elem, l.keep, i)).collect();
            let fits = list_room(site).is_none_or(|room| {
                let w: u64 = entries[..l.max].iter().map(|e| entry_weight(l, e)).sum();
                (r.key.len() + VALUE_COST) as u64 + w <= room
            });
            let marked = l.shown.is_none_or(|s| s(&entries[0]) || s(&entries[n - 1]));
            let mut notes = Vec::new();
            if let Some(t) = l.total {
                notes.push(Note::Total(total(t), n as u32));
            }
            if let (Some(f), true) = (l.mark, marked) {
                notes.push(Note::Flag(flag(f)));
            }
            let (first, last) = (entries[0].clone(), entries[n - 1].clone());
            let key = r.key;
            let max = l.max;
            let keep = l.keep;
            // A nested site (`list_room` is `None`): the case expects every
            // entry up to `max` kept, whatever the nested record's share.
            let nested = !site.path.is_empty();
            let told = matches!(l.elem, Elem::Str(..))
                || matches!(l.elem, Elem::Object(t) if marker_rule(t).is_some())
                || matches!(keep, Keep::Newest(_));
            Some(Case {
                mode: Mode::Count,
                what: format!(
                    "{n} entries ({:?}{})",
                    keep,
                    if fits { "" } else { ", budget" }
                ),
                record: place(site, Map::from_iter([(key.into(), json!(entries))])),
                input: Value::Null,
                expect: Expect::leaf(Leaf::Extra, notes),
                sibling: None,
                may_invalid: false,
                extra: Some(Box::new(move |o: &Value| {
                    let a = o[key].as_array().ok_or("the list is gone")?;
                    if a.len() > max {
                        return Err(format!(
                            "kept {} of {n} (max {max}): more than the rule's count",
                            a.len()
                        ));
                    }
                    if fits && a.len() < max && nested {
                        return Err(format!(
                            "kept {} of {n} (max {max}) inside a nested record: this case expects \
                             every entry up to the count kept at a nested site, and the count no \
                             longer fits what the nested record's budget leaves this list. If no \
                             table changed, the walk cuts the list short (a defect). If the \
                             count or a share was changed in bound/rules.rs on purpose, the \
                             change reaches past the budget: lower the count to what fits, or \
                             keep it and accept it like a moved ceiling (pin CEILINGS again as \
                             guard 5a prints, update the figures docs/protocol.md quotes) and \
                             make this case compute the nested room as it does at a profile's \
                             top (`list_room`)",
                            a.len()
                        ));
                    }
                    if fits && a.len() != max {
                        return Err(format!(
                            "kept {} of {n} (max {max}): the entries fit the share, so the walk \
                             cut the list short",
                            a.len()
                        ));
                    }
                    if !told || a.is_empty() {
                        return Ok(());
                    }
                    let end_ok = match keep {
                        Keep::Head => a[0] == first,
                        Keep::Tail => a[a.len() - 1] == last,
                        Keep::Newest(_) => a[0] == last,
                    };
                    if !end_ok {
                        return Err(format!("the wrong end kept ({keep:?})"));
                    }
                    Ok(())
                })),
            })
        }
        Class::Reactions(_) => {
            let n = MAX_REACTION_KEYS + 1;
            let m: Map<String, Value> = (0..n)
                .map(|i| (format!("k{i:03}"), json!({"usernames": ["u"]})))
                .collect();
            Some(Case {
                mode: Mode::Count,
                what: format!("{n} reaction keys"),
                record: place(site, Map::from_iter([(r.key.into(), Value::Object(m))])),
                input: Value::Null,
                expect: Expect::leaf(Leaf::Extra, vec![Note::MoreReactions(1)]),
                sibling: None,
                may_invalid: false,
                extra: Some(Box::new(move |o: &Value| {
                    let k = o["reactions"].as_object().ok_or("reactions gone")?;
                    if k.len() != MAX_REACTION_KEYS || !k.contains_key("k000") {
                        return Err(format!("kept {} keys", k.len()));
                    }
                    Ok(())
                })),
            })
        }
        Class::UrlMeta => {
            let n = MAX_META_ENTRIES + 1;
            let m: Map<String, Value> = (0..n).map(|i| (format!("m{i:02}"), json!("v"))).collect();
            let key = r.key;
            Some(Case {
                mode: Mode::Count,
                what: format!("{n} meta entries"),
                record: place(site, Map::from_iter([(key.into(), Value::Object(m))])),
                input: Value::Null,
                expect: Expect::leaf(Leaf::Extra, vec![]),
                sibling: None,
                may_invalid: false,
                extra: Some(Box::new(move |o: &Value| {
                    let k = o[key].as_object().ok_or("meta gone")?;
                    if k.len() != MAX_META_ENTRIES {
                        return Err(format!("kept {} entries", k.len()));
                    }
                    Ok(())
                })),
            })
        }
        _ => None,
    }
}

fn reaction_users_max() -> usize {
    match bound::REACTION.rule("usernames").map(|r| r.class) {
        Some(Class::List(l)) => l.max,
        other => panic!("REACTION.usernames is not a list: {other:?}"),
    }
}

/// An `md` tree of exactly `n` JSON values (a paragraph of plain texts,
/// padded with keys the model ignores).
fn md_of(n: usize) -> Value {
    let k = (n - 4) / 3;
    let pad = (n - 4) % 3;
    let texts: Vec<Value> = (0..k)
        .map(|_| json!({"type": "PLAIN_TEXT", "value": "a"}))
        .collect();
    let mut para = json!({"type": "PARAGRAPH", "value": texts});
    for i in 0..pad {
        para[format!("p{i}")] = json!(0);
    }
    let v = json!([para]);
    assert_eq!(count_values(&v), n);
    v
}

fn count_values(v: &Value) -> usize {
    1 + match v {
        Value::Array(a) => a.iter().map(count_values).sum(),
        Value::Object(o) => o.values().map(count_values).sum(),
        _ => 0,
    }
}

/// Attachments `levels` deep, `wide` entries at the top level.
fn attachments(levels: usize, wide: usize) -> Value {
    let mut v = json!([]);
    for _ in 0..levels {
        v = json!([{ "title": "t", "attachments": v }]);
    }
    if let Some(a) = v.as_array_mut()
        && let Some(first) = a.first().cloned()
    {
        while a.len() < wide {
            let mut e = first.clone();
            e["title"] = json!(format!("{}", a.len()));
            a.push(e);
        }
    }
    v
}

/// The levels of an attachment list (an empty or absent list has none).
fn depth_of(v: &Value) -> usize {
    match v.as_array() {
        Some(a) if !a.is_empty() => {
            1 + a
                .iter()
                .map(|x| depth_of(&x["attachments"]))
                .max()
                .unwrap_or(0)
        }
        _ => 0,
    }
}

fn cases_shape(site: &Site) -> Vec<Case> {
    let r = site.rule;
    if r.omit || site.in_reaction() || site.omitted_hop().is_some() {
        return Vec::new();
    }
    let mk = |what: String, input: Value, expect: Expect, extra: Option<ExtraCheck>| Case {
        mode: Mode::Shape,
        what,
        record: place(site, Map::from_iter([(r.key.to_owned(), input.clone())])),
        input,
        expect,
        sibling: None,
        may_invalid: false,
        extra,
    };
    match r.class {
        Class::Md => vec![
            mk(
                format!("{MAX_MD_NODES} md values"),
                md_of(MAX_MD_NODES),
                Expect::same(),
                None,
            ),
            mk(
                format!("{} md values", MAX_MD_NODES + 1),
                md_of(MAX_MD_NODES + 1),
                Expect::leaf(Leaf::Absent, mark_notes(site, r.mark, 0)),
                None,
            ),
            mk(
                format!("{} md text bytes", MAX_MD_TEXT_BYTES + 1),
                json!([{"type": "PARAGRAPH", "value": [{"type": "PLAIN_TEXT", "value": "a".repeat(MAX_MD_TEXT_BYTES)}]}]),
                Expect::leaf(Leaf::Absent, mark_notes(site, r.mark, 0)),
                None,
            ),
        ],
        Class::MdPreview => {
            let key = r.key;
            let chars = r.bound;
            vec![
                mk(
                    format!("{MAX_MD_NODES} md values (preview)"),
                    md_of(MAX_MD_NODES),
                    Expect {
                        leaf: Leaf::Extra,
                        ..Expect::same()
                    },
                    Some(Box::new(move |o: &Value| {
                        let t = o[key][0]["value"][0]["value"]
                            .as_str()
                            .ok_or("no preview")?;
                        if t.chars().count() > chars {
                            return Err(format!("preview of {} chars", t.chars().count()));
                        }
                        Ok(())
                    })),
                ),
                mk(
                    format!("{} md values (preview)", MAX_MD_NODES + 1),
                    md_of(MAX_MD_NODES + 1),
                    Expect::leaf(Leaf::Absent, vec![]),
                    None,
                ),
            ]
        }
        Class::Attachments(_) => {
            let level = site.attachment_level() + 1;
            let top = level == 1;
            let key = r.key;
            let below = MAX_ATTACHMENT_DEPTH + 1 - level;
            let keep_below = MAX_ATTACHMENT_DEPTH - level;
            let wide = MAX_ATTACHMENTS_PER_LEVEL + 1;
            let more = if top {
                vec![Note::MoreAttachments(1)]
            } else {
                vec![]
            };
            vec![
                mk(
                    format!("{wide} at level {level}"),
                    attachments(1, wide),
                    Expect::leaf(Leaf::Extra, more),
                    Some(Box::new(move |o: &Value| {
                        let n = o[key].as_array().map_or(0, Vec::len);
                        if n != MAX_ATTACHMENTS_PER_LEVEL {
                            return Err(format!("kept {n} attachments"));
                        }
                        Ok(())
                    })),
                ),
                mk(
                    format!("{} levels below level {level}", below + 1),
                    attachments(below + 1, 1),
                    Expect::leaf(Leaf::Extra, vec![]),
                    Some(Box::new(move |o: &Value| {
                        let d = depth_of(&o[key]);
                        if d != keep_below + 1 {
                            return Err(format!("kept {d} levels, expected {}", keep_below + 1));
                        }
                        Ok(())
                    })),
                ),
            ]
        }
        _ => Vec::new(),
    }
}

// ===== Foreign shapes (mode d) =====

/// The JSON shapes a slot may be given: `null`, a boolean, a number, a
/// string, the heaviest array of 256 bytes ([`heaviest_raw`]), an object.
fn shapes() -> Vec<(&'static str, Value)> {
    vec![
        ("null", Value::Null),
        ("bool", json!(true)),
        ("number", json!(1)),
        ("string", json!("s")),
        ("array", heaviest_raw(MAX_FIXED)),
        ("object", json!({"k": "s"})),
    ]
}

/// Whether `shape` is a type the rule's class takes (the design's class
/// table, §3.4): a date reads a string, a number or an object.
fn own_shape(c: Class, shape: &str) -> bool {
    match c {
        Class::Id
        | Class::Username
        | Class::KeyId
        | Class::Token
        | Class::Url
        | Class::NameList
        | Class::Key
        | Class::Blob
        | Class::Label
        | Class::LabelBytes
        | Class::Prose
        | Class::Text => shape == "string",
        Class::Fixed(Fixed::Bool) => shape == "bool",
        Class::Fixed(Fixed::UInt | Fixed::U32 | Fixed::Int | Fixed::Float) => shape == "number",
        Class::Fixed(Fixed::Date) => matches!(shape, "string" | "number" | "object"),
        Class::FieldValue => matches!(shape, "string" | "number" | "bool"),
        Class::Md | Class::MdPreview | Class::Attachments(_) | Class::List(_) => shape == "array",
        Class::Object(_) | Class::Record(_) | Class::Reactions(_) | Class::UrlMeta => {
            shape == "object"
        }
        Class::Value | Class::Exempt => true,
    }
}

/// Whether the model takes `v` in slot `r` (the design's class table; a
/// lenient container drops what its model would skip).
fn fits_design(v: &Value, r: &Rule) -> bool {
    if r.slot == Slot::Any {
        return true;
    }
    match r.class {
        Class::Id
        | Class::Username
        | Class::KeyId
        | Class::Token
        | Class::Url
        | Class::NameList
        | Class::Key
        | Class::Blob
        | Class::Label
        | Class::LabelBytes
        | Class::Prose
        | Class::Text => v.is_string(),
        Class::Md | Class::MdPreview | Class::Attachments(_) => v.is_array(),
        Class::Value | Class::Exempt | Class::FieldValue | Class::Fixed(Fixed::Date) => true,
        Class::Fixed(Fixed::Bool) => v.is_boolean(),
        Class::Fixed(Fixed::UInt) => v.is_u64(),
        Class::Fixed(Fixed::U32) => v.as_u64().is_some_and(|n| n <= u64::from(u32::MAX)),
        Class::Fixed(Fixed::Int) => v.is_i64(),
        Class::Fixed(Fixed::Float) => v.is_number(),
        Class::Record(_) | Class::Reactions(_) | Class::UrlMeta => v.is_object(),
        Class::Object(t) => object_takes(v, t),
        Class::List(l) => v.as_array().is_some_and(|a| {
            r.slot == Slot::Lenient
                || a.iter().all(|x| match l.elem {
                    Elem::Str(..) => x.is_string(),
                    Elem::Object(t) => object_takes(x, t),
                })
        }),
    }
}

/// Whether the model of `t` takes the object `v` (its optional and required
/// fields).
fn object_takes(v: &Value, t: &Table) -> bool {
    v.as_object().is_some_and(|o| {
        t.rules
            .iter()
            .filter(|r| matches!(r.slot, Slot::Opt | Slot::Req))
            .all(|r| match o.get(r.key) {
                None => true,
                Some(Value::Null) => r.slot == Slot::Opt,
                Some(x) => fits_design(x, r),
            })
    })
}

/// The design's surrogate: a value of a type the slot's model rejects, as
/// it rejects the input (`null` stays `null`).
fn surrogate_of(r: &Rule, v: &Value) -> Value {
    match (v, r.class) {
        (Value::Null, _) => Value::Null,
        (_, Class::Fixed(Fixed::Bool)) => json!(""),
        _ => json!(false),
    }
}

/// What a slot keeps of `v`: `(kept, the object holding it stays valid,
/// something of a known field was lost, the model may reject the record)`.
type Fate = (Option<Value>, bool, bool, bool);

fn field_fate(r: &Rule, v: &Value) -> Result<Fate, Unhonoured> {
    // The walk keeps `null` for every rule, an omitted one too.
    if v.is_null() {
        return Ok((
            Some(Value::Null),
            r.slot != Slot::Req,
            false,
            r.slot == Slot::Req,
        ));
    }
    if !fits_design(v, r) {
        return Ok(match r.slot {
            Slot::Lenient => (None, true, false, false),
            Slot::Opt | Slot::Req => (Some(surrogate_of(r, v)), false, false, true),
            Slot::Any => unreachable!("an Any slot takes every shape"),
        });
    }
    if r.omit {
        return Ok((None, true, false, false));
    }
    let kept = |x: Value| Ok((Some(x), true, false, false));
    match r.class {
        // Its type kept, not its content (`exact`).
        Class::Id
        | Class::Username
        | Class::KeyId
        | Class::Token
        | Class::Url
        | Class::NameList
        | Class::Key
        | Class::Blob => kept(surrogate_of(r, v)),
        Class::Label | Class::LabelBytes | Class::Prose | Class::Text => Err(Unhonoured(format!(
            "a cut class ({:?}) in an Any slot: the walk keeps a value of another type whole",
            r.class
        ))),
        Class::Fixed(f) => {
            if bound::json_size(v, MAX_FIXED, 4).is_none() {
                return Ok(match r.slot {
                    Slot::Req => (Some(surrogate_of(r, v)), true, true, true),
                    Slot::Lenient | Slot::Opt | Slot::Any => (None, true, true, false),
                });
            }
            // Kept beyond the rule: a date slot keeps any JSON of up to
            // MAX_FIXED bytes, and so does a number in an `Any` slot.
            let unreadable = f == Fixed::Date
                && matches!(r.slot, Slot::Opt | Slot::Req)
                && serde_json::from_value::<rocketchat::RcDate>(v.clone()).is_err();
            Ok((Some(v.clone()), true, false, unreadable))
        }
        Class::FieldValue => Ok((None, true, true, false)),
        // A container of another type in an `Any` slot: walked as empty.
        Class::Object(_) | Class::Reactions(_) | Class::UrlMeta => kept(json!({})),
        Class::List(_) | Class::Attachments(_) => kept(json!([])),
        Class::Record(_) => kept(Value::Null),
        Class::Md | Class::MdPreview | Class::Value | Class::Exempt => Err(Unhonoured(format!(
            "{:?} in an Any slot: no design for another type there",
            r.class
        ))),
    }
}

/// What the walk must do with `v` at the site, by the design: the rule's
/// own fate, then a container that no longer takes the object holding it
/// (an optional or required field given another type) dropping the entry,
/// removing the key or taking a surrogate itself, up to the record.
struct Foreign {
    refused: bool,
    leaf: Leaf,
    lost: bool,
    may_invalid: bool,
}

fn foreign_expect(site: &Site, v: &Value) -> Result<Foreign, Unhonoured> {
    let path = &site.path;
    let n = path.len();
    let r = site.rule;
    let record_top = site.record_from() == n;
    let at = |level: usize, key: &'static str, want: Option<Value>| Leaf::At { level, key, want };
    if r.over == Over::Refuse && record_top {
        let refused = match v {
            Value::Null => r.slot == Slot::Req,
            Value::String(s) => s.len() > r.bound,
            _ => true,
        };
        if refused {
            return Ok(Foreign {
                refused: n == 0,
                leaf: if n == 0 {
                    Leaf::Same
                } else {
                    at(n - 1, path[n - 1].key, None)
                },
                lost: n > 0,
                may_invalid: false,
            });
        }
    }
    if site.in_reaction() {
        // The reaction walk: `usernames` an array of strings, `names` `null`
        // or one; anything else drops the reaction.
        let h = path[n - 1];
        let leaf = if r.key == "names" && v.is_null() {
            at(n, r.key, Some(Value::Null))
        } else {
            at(n - 1, h.key, (!h.omit).then(|| json!({})))
        };
        return Ok(Foreign {
            refused: false,
            leaf: omitted_above(path, leaf),
            lost: false,
            may_invalid: false,
        });
    }
    let (mut want, mut valid, lost, mut may_invalid) = field_fate(r, v)?;
    let (mut level, mut key) = (n, r.key);
    let mut i = n;
    while !valid && i > 0 {
        i -= 1;
        let h = path[i];
        match h.class {
            // The nested record keeps the surrogate; its model may reject it.
            Class::Record(_) => {
                may_invalid = true;
                valid = true;
            }
            // An entry that does not fit is skipped. A container that drops
            // the surrogate this way leaves nothing the model could reject.
            Class::Attachments(_) => {
                (level, key, want, valid) = (i, h.key, (!h.omit).then(|| json!([])), true);
                may_invalid = false;
            }
            Class::List(_) | Class::Object(_) => match h.slot {
                Slot::Any => {
                    valid = true;
                    if matches!(h.class, Class::List(_)) {
                        (level, key, want) = (i, h.key, (!h.omit).then(|| json!([])));
                        may_invalid = false;
                    }
                }
                Slot::Lenient if matches!(h.class, Class::List(_)) => {
                    (level, key, want, valid) = (i, h.key, (!h.omit).then(|| json!([])), true);
                    may_invalid = false;
                }
                Slot::Lenient => {
                    (level, key, want, valid) = (i, h.key, None, true);
                    may_invalid = false;
                }
                Slot::Opt | Slot::Req => {
                    (level, key, want) = (i, h.key, Some(json!(false)));
                    may_invalid = true;
                }
            },
            _ => unreachable!("{} leads into no table", h.key),
        }
    }
    if !valid {
        may_invalid = true;
    }
    Ok(Foreign {
        refused: false,
        leaf: omitted_above(path, at(level, key, want)),
        lost,
        may_invalid,
    })
}

/// A leaf under an omitted hop: that container is removed.
fn omitted_above(path: &[&'static Rule], leaf: Leaf) -> Leaf {
    let Leaf::At { level, .. } = leaf else {
        return leaf;
    };
    match path[..level].iter().position(|h| h.omit) {
        Some(j) => Leaf::At {
            level: j,
            key: path[j].key,
            want: None,
        },
        None => leaf,
    }
}

/// Classes that have no foreign shape (every JSON value is their own).
const NO_FOREIGN: &[&str] = &["Exempt", "Value"];

/// Foreign shapes a slot keeps whole (beyond `null`): `class slot` and the
/// most weight seen. See "kept beyond the rule" in the module doc.
const KEPT_FOREIGN: &[(&str, u64)] = &[
    ("Date Lenient", 21_762),
    ("Date Opt", 21_762),
    ("UInt Any", 21_762),
];

fn cases_foreign(
    site: &Site,
    kept: &mut BTreeMap<String, u64>,
) -> Result<Result<Vec<Case>, String>, Unhonoured> {
    let r = site.rule;
    if matches!(r.class, Class::Value | Class::Exempt) {
        return Ok(Err(format!("{:?}", r.class)));
    }
    let mut out = Vec::new();
    for (shape, v) in shapes() {
        if own_shape(r.class, shape) {
            continue;
        }
        let f = foreign_expect(site, &v)?;
        if let Leaf::At { want: Some(w), .. } = &f.leaf
            && *w == v
            && !v.is_null()
            && let Class::Fixed(x) = r.class
        {
            let e = kept.entry(format!("{x:?} {:?}", r.slot)).or_default();
            *e = (*e).max(bound::value_weight(&v));
        }
        out.push(Case {
            mode: Mode::Foreign,
            what: format!("a {shape}"),
            record: place(site, Map::from_iter([(r.key.to_owned(), v.clone())])),
            input: v,
            expect: Expect {
                refused: f.refused,
                leaf: f.leaf,
                notes: Vec::new(),
                parent_notes: Vec::new(),
                changed: f.lost,
            },
            sibling: None,
            may_invalid: f.may_invalid,
            extra: None,
        });
    }
    Ok(Ok(out))
}

// ===== Running a case =====

/// The parts of a walked record the budget does not decide, by their
/// weight in it: `(inside, apart)`. A `Keep` part before the last budgeted
/// part present (by order) takes from the budget the later parts share
/// (`inside`); a `Keep` part at or after it, and a `Capped` part, weigh on
/// top of the budget (`apart`: "apart from the budget" in `rules.rs`, the
/// nested light last message, the own user's settings, the light `md`;
/// `Short::Capped`: a record passes its budget "by every `Keep` part at
/// whatever order … and by its capped parts at their caps").
fn kept_parts(p: &Profile, out: &Value) -> (u64, u64) {
    let rules = || p.table.rules.iter().filter(|r| out.get(r.key).is_some());
    let last = rules()
        .filter(|r| !matches!(r.short, Short::Keep | Short::Capped(_)))
        .map(|r| r.order)
        .max()
        .unwrap_or(0);
    let (mut inside, mut apart) = (0u64, 0u64);
    for r in rules() {
        let w = part_weight(r, &out[r.key]);
        match r.short {
            Short::Keep if r.order < last => inside += w,
            Short::Keep | Short::Capped(_) => apart += w,
            Short::Head | Short::Tail | Short::Attachments | Short::Drop(_) | Short::Fit(_) => {}
        }
    }
    (inside, apart)
}

/// SLACK: how much a record may weigh past its budget besides its parts
/// kept apart from it: the bases of the Head, Tail and attachment lists
/// (`walk.rs`, `trim`: "each such rule can pass the budget by its base";
/// the commit-7 decision, `b7-plan.md` §2.12, for Head and Tail; the
/// attachment list's `[]` found by this guard). An omitted Head or Tail
/// rule counts too: the `null` the walk keeps at its key weighs its base.
fn slack(p: &Profile) -> u64 {
    p.table
        .rules
        .iter()
        .filter(|r| matches!(r.short, Short::Head | Short::Tail | Short::Attachments))
        .map(|r| (r.key.len() + VALUE_COST) as u64)
        .sum()
}

/// The weight of a top-level part as the budget counts it (`walk.rs`,
/// `field_weight`): identifier lists at their entry cost, reactions by
/// their usernames, anything else at `VALUE_COST` per value.
fn part_weight(r: &Rule, v: &Value) -> u64 {
    let v_cost = VALUE_COST as u64;
    let id = |x: &Value| -> u64 {
        let bytes: usize = match x {
            Value::String(s) => s.len(),
            Value::Object(o) => o.values().filter_map(Value::as_str).map(str::len).sum(),
            _ => 0,
        };
        (bytes + ID_ENTRY_COST) as u64
    };
    let inner = match (r.class, v) {
        (Class::List(l), Value::Array(a)) if l.id_cost => v_cost + a.iter().map(id).sum::<u64>(),
        (Class::Reactions(_), Value::Object(o)) => {
            v_cost
                + o.iter()
                    .map(|(k, x)| {
                        let mut w = k.len() as u64 + v_cost;
                        if let Some(o) = x.as_object() {
                            for (k, list) in o {
                                w += k.len() as u64 + v_cost;
                                if let Some(a) = list.as_array() {
                                    w += a.iter().map(id).sum::<u64>();
                                }
                            }
                        }
                        w
                    })
                    .sum::<u64>()
        }
        _ => bound::value_weight(v),
    };
    r.key.len() as u64 + inner
}

/// A case's failures (empty: passed).
fn run_case(
    site: &Site,
    case: &Case,
    invalid: &mut Vec<String>,
    unkept: &mut Vec<String>,
) -> Vec<String> {
    let mut fails = Vec::new();
    let e = &case.expect;
    let level = site.path.len();
    let mut notes = wrap(&site.path, level, e.notes.clone());
    notes.extend(wrap(
        &site.path,
        level.saturating_sub(1),
        e.parent_notes.clone(),
    ));
    let p = site.entry.profile;
    if e.changed
        && let Some(f) = p.pruned
        && site.at_top_record()
    {
        notes.push(Note::Flag(f));
    }
    let checked = (site.entry.check)(&case.record, &notes);
    let gate = (site.entry.gate)(case.record.clone());
    match (&checked, e.refused) {
        (Err(_), true) => {
            if !matches!(gate, Err(GateError::Refused(_))) {
                fails.push("the walk refused, the gate did not".into());
            }
            return fails;
        }
        (Err(r), false) => {
            fails.push(format!("refused ({r}), the rule does not refuse"));
            return fails;
        }
        (Ok(_), true) => {
            fails.push("kept; the rule says refuse".into());
            return fails;
        }
        (Ok(_), false) => {}
    }
    let c: &Checked = checked.as_ref().unwrap();
    match gate {
        Ok(_) => {}
        Err(GateError::Refused(r)) => fails.push(format!("the gate refused ({r})")),
        Err(GateError::Invalid(_)) if case.may_invalid => {}
        Err(GateError::Invalid(_)) => invalid.push(format!("{} {}", site.name(), case.what)),
    }
    check_leaf(site, case, &c.value, &mut fails);
    if let Some(x) = &case.extra
        && let Ok(o) = at_path(&c.value, &site.path)
        && let Err(m) = x(o)
    {
        fails.push(m);
    }
    for (i, n) in notes.iter().enumerate() {
        if !c.kept[i] {
            // The marks type keeps no such note: listed in UNKEPT_MARKS
            // unless the marks type is `()`.
            let line = format!(
                "{} {}.{} {n:?}",
                site.entry.name, site.table.name, site.rule.key
            );
            if site.entry.marks != "()" && !unkept.contains(&line) {
                unkept.push(line);
            }
            continue;
        }
        if !c.held[i] {
            fails.push(format!("mark {n:?} not set (marks {})", c.marks));
        }
    }
    if notes.is_empty() && matches!(e.leaf, Leaf::Same | Leaf::At { .. }) && !c.empty {
        fails.push(format!("marks set at the bound: {}", c.marks));
    }
    if let Some(m) = over_budget(p, c) {
        fails.push(m);
    }
    fails
}

fn check_leaf(site: &Site, case: &Case, out: &Value, fails: &mut Vec<String>) {
    let key = site.rule.key;
    let e = &case.expect;
    if let Leaf::At { level, key, want } = &e.leaf {
        match at_path(out, &site.path[..*level]) {
            Ok(o) if o.get(*key) == want.as_ref() => {
                let r = site.path.get(*level).copied().unwrap_or(site.rule);
                if let (Some(w), Some(m)) = (want, value_max(r))
                    && bound::value_weight(w) > m.generic
                {
                    fails.push(format!(
                        "`{key}` keeps {} of weight, over its rule's most {}",
                        bound::value_weight(w),
                        m.generic
                    ));
                }
            }
            Ok(o) => fails.push(format!(
                "`{key}` at hop {level}: {} instead of {}",
                o.get(*key).map_or("absent".into(), short),
                want.as_ref().map_or("absent".into(), short)
            )),
            Err(m) => fails.push(m),
        }
        return;
    }
    if let Leaf::OmittedAt(hop) = e.leaf {
        match at_path(out, &site.path[..hop]) {
            Ok(p) if p.get(site.path[hop].key).is_none() => {}
            Ok(p) => fails.push(format!(
                "omitted `{}` kept: {}",
                site.path[hop].key,
                short(&p[site.path[hop].key])
            )),
            Err(m) => fails.push(m),
        }
        return;
    }
    if matches!(e.leaf, Leaf::EntryGone | Leaf::RecordGone) {
        let parent = match site.path.split_last() {
            None => {
                if !matches!(e.leaf, Leaf::EntryGone) || out != &json!({}) {
                    fails.push(format!("the record should be empty: {}", short(out)));
                }
                return;
            }
            Some((hop, rest)) => match at_path(out, rest) {
                Ok(p) => (hop, p),
                Err(m) => {
                    fails.push(m);
                    return;
                }
            },
        };
        let (hop, p) = parent;
        let ok = match (hop.class, &e.leaf) {
            (Class::Record(_), Leaf::RecordGone) => p.get(hop.key).is_none(),
            (Class::Record(_), _) => p.get(hop.key) == Some(&json!({})),
            (Class::Object(_), _) => p.get(hop.key).is_none(),
            (Class::List(_) | Class::Attachments(_), _) => p.get(hop.key) == Some(&json!([])),
            _ => false,
        };
        if !ok {
            fails.push(format!(
                "the entry should be gone from `{}`: {}",
                hop.key,
                short(&p[hop.key])
            ));
        }
        return;
    }
    let obj = match at_path(out, &site.path) {
        Ok(o) => o,
        Err(m) => {
            fails.push(m);
            return;
        }
    };
    let got = obj.get(key);
    match &e.leaf {
        Leaf::Same => {
            if got != Some(&case.input) {
                fails.push(format!(
                    "changed at the bound: {}",
                    got.map_or("absent".into(), short)
                ));
            }
        }
        Leaf::Absent => {
            if let Some(g) = got {
                fails.push(format!("kept: {}", short(g)));
            }
        }
        Leaf::Is(v) => {
            if got != Some(v) {
                fails.push(format!(
                    "{} instead of {}",
                    got.map_or("absent".into(), short),
                    short(v)
                ));
            }
        }
        Leaf::Cut { max, keep, u, tail } => {
            let Some(s) = got.and_then(Value::as_str) else {
                fails.push(format!(
                    "not a cut string: {}",
                    got.map_or("absent".into(), short)
                ));
                return;
            };
            let input = case.input.as_str().unwrap_or_default();
            let n = len_in(s, *u);
            let mut want = prefix(input, *keep, *u).to_owned();
            if *tail {
                want.push(ELLIPSIS);
            }
            if n > *max {
                fails.push(format!(
                    "kept {n} {u:?}; the rule says cut to {max}{}",
                    if *tail { " with '…'" } else { "" }
                ));
            } else if s != want {
                fails.push(format!(
                    "cut to {n} {u:?}: {}; the rule's cut keeps {} {u:?}{}",
                    short(&json!(s)),
                    len_in(&want, *u),
                    if *tail { " with '…'" } else { "" }
                ));
            }
        }
        Leaf::EntryGone | Leaf::RecordGone | Leaf::Extra | Leaf::OmittedAt(_) => {}
        Leaf::At { .. } => unreachable!(),
    }
    if let Some(d) = case.sibling {
        let cut = !matches!(e.leaf, Leaf::Same);
        if cut == obj.get(d).is_some() {
            fails.push(format!(
                "sibling `{d}` {} (the rule drops it when it cuts)",
                if cut { "kept" } else { "dropped" }
            ));
        }
    }
}

fn short(v: &Value) -> String {
    let s = v.to_string();
    if s.len() > 80 {
        let mut at = 80;
        while !s.is_char_boundary(at) {
            at -= 1;
        }
        format!("{}… ({} bytes)", &s[..at], s.len())
    } else {
        s
    }
}

/// The weight check: the budget (or the parts inside it that it cannot
/// cut, when they weigh more), plus [`slack`], plus the parts apart from it
/// ([`kept_parts`]).
fn over_budget(p: &Profile, c: &Checked) -> Option<String> {
    let (inside, a) = kept_parts(p, &c.value);
    let budget = (p.budget as u64).max(VALUE_COST as u64 + inside);
    let max = budget + slack(p) + a;
    // The measure, by this test's own definition: never more than every
    // value at VALUE_COST with its key and string bytes, never less than the
    // bytes of the strings kept.
    let w = u64::from(c.weight);
    if w > generic_weight(&c.value) || w < string_bytes(&c.value) {
        return Some(format!(
            "weight {w} outside [{}, {}] (string bytes, every value at VALUE_COST)",
            string_bytes(&c.value),
            generic_weight(&c.value)
        ));
    }
    (u64::from(c.weight) > max).then(|| {
        format!(
            "weight {} over budget {budget} + slack {} + parts apart {a}",
            c.weight,
            slack(p)
        )
    })
}

/// Kept beyond the rule: an omitted key keeps the surrogate of a wrong
/// type (see the module doc), the case the reader of part B named.
#[test]
fn an_omitted_key_keeps_the_surrogate_of_a_wrong_type() {
    let room = profiles().iter().find(|e| e.name == "ROOM").unwrap();
    let avatar = bound::LAST_MESSAGE.table.rule("avatar").unwrap();
    assert!(avatar.omit && avatar.slot == Slot::Opt && matches!(avatar.class, Class::Url));
    let walked = |avatar: Value| {
        let rec = json!({"_id": "r", "t": "c", "lastMessage": {"_id": "m", "rid": "r", "msg": "x", "avatar": avatar}});
        let (out, ..) = (room.walk)(&rec).unwrap();
        out["lastMessage"].clone()
    };
    // Its own type: removed, as the table says.
    assert_eq!(walked(json!("https://a.example/x.png")).get("avatar"), None);
    // Another type: the surrogate stays.
    assert_eq!(walked(json!(1)).get("avatar"), Some(&json!(false)));
}

// ===== Guard 4 =====

/// Cases whose model gives `Invalid`, by design: a date over its bound in a
/// required slot becomes a surrogate the model rejects (design, corrections
/// of commit 3, "§3.4 class table (FIXED)").
const INVALID_BY_DESIGN: &[&str] = &[];

/// `(profile, TABLE.key, note)` whose mark the profile's marks type does not
/// keep, beyond the profiles whose marks type is `()` (a record none of
/// whose cuts a consumer reads).
const UNKEPT_MARKS: &[&str] = &[];

fn inflate(modes: &[Mode]) {
    let all = sites();
    let mut counts: BTreeMap<Mode, usize> = BTreeMap::new();
    let mut nocase: BTreeMap<String, usize> = BTreeMap::new();
    let mut unhonoured = Vec::new();
    let mut fails = Vec::new();
    let mut invalid = Vec::new();
    let mut unkept = Vec::new();
    let mut tables = std::collections::BTreeSet::new();
    let mut no_foreign = std::collections::BTreeSet::new();
    let mut kept_foreign: BTreeMap<String, u64> = BTreeMap::new();
    let (mut omitted, mut reaction) = (0, 0);
    for site in &all {
        tables.insert(site.table.name);
        omitted += usize::from(site.omitted_hop().is_some());
        reaction += usize::from(site.in_reaction());
        let mut cases = Vec::new();
        if modes.contains(&Mode::Bound) {
            match cases_bound(site) {
                Err(Unhonoured(m)) => unhonoured.push(format!("{}: {m}", site.name())),
                Ok(Err(why)) => *nocase.entry(format!("{why:?}")).or_default() += 1,
                Ok(Ok(c)) => cases.extend(c),
            }
        }
        if modes.contains(&Mode::Count) {
            cases.extend(cases_count(site));
        }
        if modes.contains(&Mode::Shape) {
            cases.extend(cases_shape(site));
        }
        if modes.contains(&Mode::Foreign) {
            match cases_foreign(site, &mut kept_foreign) {
                Err(Unhonoured(m)) => unhonoured.push(format!("{}: {m}", site.name())),
                Ok(Err(why)) => {
                    no_foreign.insert(why);
                }
                Ok(Ok(c)) => cases.extend(c),
            }
        }
        for case in cases {
            *counts.entry(case.mode).or_default() += 1;
            let f = run_case(site, &case, &mut invalid, &mut unkept);
            if !f.is_empty() {
                fails.push(format!(
                    "{} {:?} {}: {}",
                    site.name(),
                    case.mode,
                    case.what,
                    f.join("; ")
                ));
            }
        }
    }
    println!(
        "guard 4 {modes:?}: {} profiles, {} tables, {} sites (rules at their first path; {omitted} under an omitted rule, {reaction} in a reaction), cases {counts:?}, no case {nocase:?}",
        profiles().len(),
        tables.len(),
        all.len()
    );
    let mut problems = Vec::new();
    if !unhonoured.is_empty() {
        problems.push(format!(
            "rules the walk does not honour as stated:\n  {}",
            unhonoured.join("\n  ")
        ));
    }
    if !fails.is_empty() {
        problems.push(format!(
            "{} cases failed:\n  {}",
            fails.len(),
            fails.join("\n  ")
        ));
    }
    invalid.sort();
    let want: Vec<String> = if modes.contains(&Mode::Bound) {
        INVALID_BY_DESIGN.iter().map(|s| (*s).to_owned()).collect()
    } else {
        Vec::new()
    };
    if invalid != want {
        problems.push(format!(
            "the model gave Invalid (a cut must never make a record unreadable) for:\n  {}\nlisted by design:\n  {}",
            invalid.join("\n  "),
            want.join("\n  ")
        ));
    }
    if modes.contains(&Mode::Foreign) {
        let want: Vec<String> = NO_FOREIGN.iter().map(|s| (*s).to_owned()).collect();
        let got: Vec<String> = no_foreign.into_iter().collect();
        if got != want {
            problems.push(format!(
                "classes without a foreign shape {got:?}, listed in NO_FOREIGN {want:?}"
            ));
        }
        let want: Vec<(String, u64)> = KEPT_FOREIGN
            .iter()
            .map(|(k, w)| ((*k).to_owned(), *w))
            .collect();
        let got: Vec<(String, u64)> = kept_foreign.into_iter().collect();
        println!("guard 4 foreign shapes kept whole: {got:?}");
        if got != want {
            problems.push(format!(
                "foreign shapes kept whole (by class and slot, the most weight) {got:?}, listed in KEPT_FOREIGN {want:?}: a slot that keeps another type whole is a decision; list it, and in the module doc's \"kept beyond the rule\""
            ));
        }
    }
    if modes.contains(&Mode::Bound) {
        unkept.sort();
        let want: Vec<String> = UNKEPT_MARKS.iter().map(|s| (*s).to_owned()).collect();
        if unkept != want {
            problems.push(format!(
                "marks the profile's marks type does not keep:\n  {}\nlisted:\n  {}",
                unkept.join("\n  "),
                want.join("\n  ")
            ));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n\n"));
}

#[test]
fn guard_4a_every_string_and_value_at_and_past_its_bound() {
    inflate(&[Mode::Bound]);
}

#[test]
fn guard_4b_every_list_past_its_count() {
    inflate(&[Mode::Count]);
}

#[test]
fn guard_4c_md_density_and_attachment_nesting() {
    inflate(&[Mode::Shape]);
}

#[test]
fn guard_4d_every_slot_given_a_foreign_shape() {
    inflate(&[Mode::Foreign]);
}

// ===== Guard 5 =====

/// The most weight of a part: as its profile's budget counts it (`own`,
/// identifier lists at their entry cost) and as an enclosing record counts
/// it (`generic`, every value at `VALUE_COST`).
#[derive(Clone, Copy, Debug)]
struct Max {
    own: u64,
    generic: u64,
}

impl Max {
    fn both(n: u64) -> Self {
        Self { own: n, generic: n }
    }
}

/// The most bytes of a string kept under a rule of an exact or cut class.
fn string_max(class: Class, b: usize, over: Over) -> u64 {
    let kept = match class {
        Class::Label => 4 * b as u64,
        _ => b as u64,
    };
    match over {
        Over::CutChars(n) => kept.max(4 * n as u64 + 3),
        Over::Refuse | Over::Remove | Over::Empty | Over::DropEntry | Over::Cut => kept,
    }
}

/// The most weight of a raw value of at most `limit` (at least 2) bytes of
/// `json_size`, the gate's measure: the root costs at least 2 (`""`, `[]`,
/// `{}`), every other value at least 3 (the same and its separator in an
/// array; in an object its key, quotes and colon, at least 6), each byte
/// of a string or key 1 and weighs 1; a value weighs `VALUE_COST`. So the
/// most is `k = (limit - 2) / 3` values besides the root, the bytes left in
/// a string ([`heaviest_raw`] builds it; the test
/// `raw_max_is_the_heaviest_value_of_its_size` measures it).
fn raw_max(limit: usize) -> u64 {
    let rest = limit as u64 - 2;
    let k = rest / 3;
    VALUE_COST as u64 * (1 + k) + (rest - 3 * k)
}

/// The value [`raw_max`] counts: `(limit - 2) / 3` strings in an array, all
/// empty but the first, which holds the bytes left (`limit` at least 5).
fn heaviest_raw(limit: usize) -> Value {
    let k = (limit - 2) / 3;
    let mut a = vec![json!(""); k];
    a[0] = json!("x".repeat(limit - 2 - 3 * k));
    Value::Array(a)
}

#[test]
fn raw_max_is_the_heaviest_value_of_its_size() {
    for limit in [5, 6, 7, MAX_FIXED, MAX_FIXED + 1, 4096, 64 * 1024] {
        let v = heaviest_raw(limit);
        assert_eq!(bound::json_size(&v, limit, 4), Some(limit), "{limit}");
        // Without the gate's measure: the text is no longer than that.
        assert!(serde_json::to_string(&v).unwrap().len() <= limit, "{limit}");
        assert_eq!(generic_weight(&v), raw_max(limit), "{limit}");
        assert_eq!(bound::value_weight(&v), raw_max(limit), "{limit}");
        // One more value is past the limit.
        let mut more = v.clone();
        more.as_array_mut().unwrap().push(json!(""));
        assert_eq!(bound::json_size(&more, limit, 4), None, "{limit}");
    }
    // The 256-byte value a date or a number in an `Any` slot keeps.
    assert_eq!(raw_max(MAX_FIXED), 21_762);
}

/// The most weight of the value of `r` (without its key), `None` when
/// unbounded.
fn value_max(r: &Rule) -> Option<Max> {
    let v = VALUE_COST as u64;
    // An omitted key keeps `null` (the walk keeps `null` for every rule
    // before it reads `omit`) or the surrogate of a wrong type in an
    // optional or required slot: one value.
    if r.omit {
        return Some(Max::both(v));
    }
    Some(match r.class {
        Class::Id
        | Class::Username
        | Class::KeyId
        | Class::Token
        | Class::Url
        | Class::NameList
        | Class::Key
        | Class::Blob
        | Class::Label
        | Class::LabelBytes
        | Class::Prose
        | Class::Text => Max::both(v + string_max(r.class, r.bound, r.over)),
        Class::Md => Max::both(MAX_MD_NODES as u64 * v + MAX_MD_TEXT_BYTES as u64),
        Class::MdPreview => {
            // [{"type": "PARAGRAPH", "value": [{"type": "PLAIN_TEXT", "value": text}]}]
            Max::both(7 * v + 2 * ("type".len() + "value".len()) as u64 + 19 + 4 * r.bound as u64)
        }
        Class::Value => Max::both(raw_max(r.bound)),
        Class::Exempt => return None,
        // A date slot keeps any JSON of up to MAX_FIXED bytes (`fits` takes
        // every shape for a date), and so does a number or a boolean in an
        // `Any` slot (kept beyond the rule).
        Class::Fixed(Fixed::Date) => Max::both(raw_max(MAX_FIXED)),
        Class::Fixed(_) if r.slot == Slot::Any => Max::both(raw_max(MAX_FIXED)),
        Class::Fixed(Fixed::Bool | Fixed::UInt | Fixed::U32 | Fixed::Int | Fixed::Float) => {
            Max::both(v)
        }
        Class::Object(t) => Max::both(object_max(t)?),
        Class::List(l) => list_max(l, l.max as u64)?,
        // A reaction's `names` without `usernames` is kept as it came
        // (`walk.rs` `reaction`, kept beyond the rule): no count or length
        // bounds it. Every `reactions` rule today is Tail, held to its share
        // by `trim`; a `Keep` one would be a part without a bound in 5a.
        Class::Reactions(_) => return None,
        Class::Attachments(t) => {
            // Every attachment of the record, each with its own fields and
            // an attachment list.
            let one = object_max_without(t, r.key)? + r.key.len() as u64 + v;
            Max::both(v + MAX_ATTACHMENTS as u64 * one)
        }
        Class::UrlMeta => Max::both(
            v + MAX_META_ENTRIES as u64 * (bound::MAX_ID as u64 + v + bound::MAX_URL as u64),
        ),
        Class::FieldValue => Max::both(v + MAX_FIELD_VALUE as u64),
        Class::Record(p) => {
            let c = ceiling(p);
            if !c.unbounded.is_empty() || c.generic == u64::MAX {
                return None;
            }
            Max::both(c.generic)
        }
    })
}

/// The most weight of part `r` with its key.
fn max_weight(r: &Rule) -> Option<Max> {
    let m = value_max(r)?;
    let k = r.key.len() as u64;
    Some(Max {
        own: m.own + k,
        generic: m.generic + k,
    })
}

fn object_max(t: &Table) -> Option<u64> {
    object_max_without(t, "")
}

fn object_max_without(t: &Table, skip: &str) -> Option<u64> {
    let mut w = VALUE_COST as u64;
    for r in t.rules.iter().filter(|r| r.key != skip) {
        w += max_weight(r)?.generic;
    }
    Some(w)
}

/// The most string bytes of an entry (what an identifier list counts).
fn entry_bytes(e: &Elem) -> u64 {
    match e {
        Elem::Str(c, b) => string_max(*c, *b, Over::Remove),
        Elem::Object(t) => t
            .rules
            .iter()
            .filter(|r| !r.omit && string_kind(r.class).is_some())
            .map(|r| string_max(r.class, r.bound, r.over))
            .sum(),
    }
}

/// The most weight of a list of at most `n` entries.
fn list_max(l: &ListRule, n: u64) -> Option<Max> {
    let v = VALUE_COST as u64;
    let gen_entry = match l.elem {
        Elem::Str(c, b) => v + string_max(c, b, Over::Remove),
        Elem::Object(t) => object_max(t)?,
    };
    let own_entry = if l.id_cost {
        entry_bytes(&l.elem) + ID_ENTRY_COST as u64
    } else {
        gen_entry
    };
    Some(Max {
        own: v + n * own_entry,
        generic: v + n * gen_entry,
    })
}

/// What one entry of an identifier list adds, at most, to an enclosing
/// record's count beyond its own cost here: `ID_ENTRY_COST` plus the bytes
/// of its string values here (`walk.rs` `id_entry_weight`), `VALUE_COST` per
/// value plus every key and string byte there. The bytes count in both, so
/// the most is with every key present: a string field (or its surrogate)
/// adds its key and one value, any other field its key and its most weight
/// (counted nothing here), an omitted key its `null`. `None`: unbounded.
fn entry_extra(e: &Elem) -> Option<u64> {
    let v = VALUE_COST as u64;
    let generic = match e {
        Elem::Str(..) => v,
        Elem::Object(t) => {
            let mut w = v;
            for r in t.rules {
                w += r.key.len() as u64;
                w += if r.omit || string_kind(r.class).is_some() {
                    v
                } else {
                    value_max(r)?.generic
                };
            }
            w
        }
    };
    Some(generic - ID_ENTRY_COST as u64)
}

/// The most an enclosing record counts for a record of `p` beyond its own
/// weight (`walk.rs` weighs a nested `Record` with `weight`, every value at
/// `VALUE_COST`, where the nested profile counted its identifier entries at
/// `ID_ENTRY_COST`). Only identifier entries differ (reaction usernames and
/// names among them), each by at most [`entry_extra`] for one unit of 48 of
/// its own cost. Each entry of a part the budget governs takes 48 of its
/// order's share (an order without a share: of the budget) and of the
/// budget, so the most is a fractional knapsack over unit-cost entries:
/// those that add most first, each list up to its count, a reaction without
/// a count (names without usernames are kept whole: kept beyond the rule).
/// Entries of a `Keep` or `Capped` list add theirs at their count.
fn extra_max(p: &Profile) -> Option<u64> {
    let e = ID_ENTRY_COST as u64;
    let mut fixed = 0u64;
    let mut items: Vec<(u64, u64, Option<u8>)> = Vec::new();
    for r in p.table.rules.iter().filter(|r| !r.omit) {
        let (extra, count) = match r.class {
            Class::List(l) if l.id_cost => (entry_extra(&l.elem)?, l.max as u64),
            Class::Reactions(_) => (VALUE_COST as u64 - e, u64::MAX),
            _ => continue,
        };
        match r.short {
            Short::Keep | Short::Capped(_) => {
                fixed = fixed.checked_add(count.checked_mul(extra)?)?;
            }
            // Only Head and Tail are held to their order's share (`trim`);
            // `Drop`, `Fit` and the attachments take from what remains.
            Short::Head | Short::Tail => {
                let share = p.shares.iter().any(|(o, _)| *o == r.order);
                items.push((extra, count, share.then_some(r.order)));
            }
            Short::Drop(_) | Short::Fit(_) | Short::Attachments => items.push((extra, count, None)),
        }
    }
    items.sort_by_key(|(x, ..)| std::cmp::Reverse(*x));
    let mut all = (p.budget - VALUE_COST) as u64 / e;
    let mut shares: BTreeMap<u8, u64> = p.shares.iter().map(|(o, s)| (*o, *s as u64 / e)).collect();
    let mut total = fixed;
    for (extra, count, order) in items {
        let mut n = count.min(all);
        if let Some(o) = order {
            let left = shares.get_mut(&o).unwrap();
            n = n.min(*left);
            *left -= n;
        }
        all -= n;
        total += n * extra;
    }
    Some(total)
}

/// What [`ceiling`] finds for a profile.
#[derive(Debug, Default, Clone)]
struct Ceiling {
    /// As the profile weighs a record (its `weight`).
    own: u64,
    /// As an enclosing record weighs it: `own` plus [`extra_max`]
    /// (`u64::MAX` when that is unbounded).
    generic: u64,
    /// Parts kept apart from the budget with no bound on their weight.
    unbounded: Vec<String>,
    /// The parts that add to it, by `TABLE.key`.
    parts: Vec<(String, u64)>,
}

/// The most weight the walk can keep under `p`: the budget pass of
/// `walk.rs` run on parts at their most weight, in the table's order
/// (`Keep` always, `Capped` up to its cap apart from the budget, `Head` and
/// `Tail` within their share and at least their base, `Drop`, `Fit` and the
/// attachments within what remains; the attachments at least their base;
/// an omitted rule at one value, the `null` the walk keeps there).
fn ceiling(p: &Profile) -> Ceiling {
    let v = VALUE_COST as u64;
    let mut c = Ceiling {
        own: v,
        ..Ceiling::default()
    };
    let mut remaining = (p.budget - VALUE_COST) as u64;
    let mut orders: Vec<u8> = p.table.rules.iter().map(|r| r.order).collect();
    orders.sort_unstable();
    orders.dedup();
    for order in orders {
        let mut room = p
            .shares
            .iter()
            .find(|(o, _)| *o == order)
            .map_or(remaining, |(_, s)| (*s as u64).min(remaining));
        for r in p.table.rules.iter().filter(|r| r.order == order) {
            let name = format!("{}.{}", p.table.name, r.key);
            let m = max_weight(r);
            let base = (r.key.len() + VALUE_COST) as u64;
            let own = match (r.short, m) {
                (Short::Keep, None) => {
                    c.unbounded.push(name.clone());
                    0
                }
                (Short::Keep, Some(m)) => {
                    remaining = remaining.saturating_sub(m.own);
                    m.own
                }
                (Short::Head | Short::Tail, m) => {
                    let own = m.map_or(u64::MAX, |m| m.own).min(room.max(base));
                    room = room.saturating_sub(own);
                    remaining = remaining.saturating_sub(own);
                    own
                }
                (Short::Capped(cap), m) => m.map_or(cap, |m| m.own.min(cap)),
                (Short::Drop(_) | Short::Fit(_), m) => {
                    let own = m.map_or(u64::MAX, |m| m.own).min(remaining);
                    remaining -= own;
                    own
                }
                (Short::Attachments, m) => {
                    let own = m.map_or(u64::MAX, |m| m.own).min(remaining.max(base));
                    remaining = remaining.saturating_sub(own);
                    own
                }
            };
            c.own += own;
            c.parts.push((name, own));
        }
    }
    c.generic = extra_max(p).map_or(u64::MAX, |x| c.own.saturating_add(x));
    c
}

/// The pinned ceiling of each profile (`profile`, most weight, unbounded
/// parts): the most a walked record of it can weigh. No collection or cap
/// is sized from these (each charges the weight the walk measured); the
/// figures in `docs/protocol.md` and the design's budget table quote them.
const CEILINGS: &[(&str, u64, &[&str])] = &[
    ("MESSAGE", 9441547, &[]),
    ("OUTBOX", 26218763, &[]),
    ("PLAINTEXT", 8388608, &[]),
    ("LAST_MESSAGE", 529486, &[]),
    ("ROOM", 7453064, &[]),
    ("SUBSCRIPTION", 4718855, &[]),
    ("USER", 143378, &["USER.settings"]),
    ("INQUIRY", 2339929, &[]),
    ("USER_SUMMARY", 81862, &[]),
    ("VIDEO_CONF_USER", 112641, &[]),
    ("ADMIN_USER", 8519680, &[]),
    ("ADMIN_ROOM", 5242880, &[]),
    ("TEAM_MEMBER", 61020, &[]),
    ("ROOM_SUMMARY", 20953, &[]),
    ("ROOM_PARENT", 19902, &[]),
    ("TEAM_AUTOCOMPLETE", 20425, &[]),
    ("DIRECTORY_ENTRY", 66219, &[]),
    ("FILE_ITEM", 131072, &[]),
    ("USER_IN_ROLE", 32768, &[]),
    ("VIDEO_CONFERENCE", 3915536, &[]),
    ("READ_RECEIPT", 26841, &[]),
    ("ROOM_ROLE", 35971, &[]),
    ("JOINABLE_CALL", 68827, &[]),
    ("VISITOR", 138965, &[]),
    ("CONTACT_CHANNEL", 38070, &[]),
    ("CONTACT", 655360, &[]),
    ("LIVECHAT_AGENT", 307058, &[]),
    ("TEAM", 85998, &[]),
    ("RAW_USER_WITHOUT_KEY", 34329, &[]),
    ("REPORT_USER", 41390, &[]),
    ("REPORTED_MESSAGES_ROW", 477267, &[]),
    ("USER_REPORTS_ROW", 63683, &[]),
    ("REPORTED_MESSAGE", 33991264, &[]),
    ("MODERATION_REPORT", 34140132, &[]),
];

/// Where else a ceiling is quoted, to be updated with [`CEILINGS`]: the only
/// figures outside this table (doc comments point to it without a number).
const FIGURES: &str = "; update the figures docs/protocol.md quotes (\"Record gates\": a room, a subscription, a user, an inquiry, a message), the only place outside CEILINGS that quotes a ceiling";

/// Profiles whose order 1 and 2 can weigh more than their budget (W1): the
/// budget then governs nothing of them and a record can weigh up to its
/// ceiling. Found by this guard (the small profiles of commits 6b and 6d
/// keep every field at order 1; a date of up to 256 bytes of JSON weighs up
/// to 21,762, a list of 64 tokens about 16.5 KB); listed so that a new one
/// fails.
const W1_OVER: &[&str] = &[
    "USER",
    "USER_SUMMARY",
    "VIDEO_CONF_USER",
    "TEAM_MEMBER",
    "DIRECTORY_ENTRY",
    "READ_RECEIPT",
    "ROOM_ROLE",
    "JOINABLE_CALL",
    "VISITOR",
    "CONTACT_CHANNEL",
    "LIVECHAT_AGENT",
    "TEAM",
    "REPORT_USER",
    "USER_REPORTS_ROW",
    "MODERATION_REPORT",
];

#[test]
fn guard_5a_each_profile_has_its_pinned_ceiling() {
    let mut fails = Vec::new();
    let mut lines = Vec::new();
    for e in profiles() {
        let p = e.profile;
        let c = ceiling(p);
        lines.push(format!(
            "    (\"{}\", {}, &{:?}), // to an encloser: {}",
            e.name, c.own, c.unbounded, c.generic
        ));
        // W1: orders 1 and 2 fit the budget.
        let w1: u64 = p
            .table
            .rules
            .iter()
            .filter(|r| r.order <= 2 && matches!(r.short, Short::Keep))
            .map(|r| max_weight(r).map_or(u64::MAX, |m| m.own))
            .fold(VALUE_COST as u64, u64::saturating_add);
        let listed = W1_OVER.contains(&e.name);
        if (w1 > p.budget as u64) != listed {
            fails.push(format!(
                "{}: orders 1 and 2 weigh up to {w1}, the budget is {}{}",
                e.name,
                p.budget,
                if listed { "; remove it from W1_OVER" } else { ": orders 1 and 2 must fit the budget (W1), or list it in W1_OVER with the reason" }
            ));
        }
        match CEILINGS.iter().find(|(n, ..)| *n == e.name) {
            None => fails.push(format!("{}: no pinned ceiling", e.name)),
            Some((_, pinned, unbounded)) => {
                let mut parts = c.parts.clone();
                parts.sort_by_key(|(_, w)| std::cmp::Reverse(*w));
                let top: Vec<String> = parts
                    .iter()
                    .take(6)
                    .map(|(k, w)| format!("{k} {w}"))
                    .collect();
                if c.own > *pinned {
                    fails.push(format!(
                        "{}'s ceiling rose from {pinned} to {} through one of {}: a record can now weigh more; pin the new number in CEILINGS with the reason in the commit{}",
                        e.name, c.own, top.join(", "), FIGURES
                    ));
                } else if c.own < *pinned {
                    fails.push(format!(
                        "{}'s ceiling fell from {pinned} to {}: lower CEILINGS{}",
                        e.name, c.own, FIGURES
                    ));
                }
                let want: Vec<String> = unbounded.iter().map(|s| (*s).to_owned()).collect();
                if c.unbounded != want {
                    fails.push(format!(
                        "{}: parts without a bound {:?}, pinned {want:?}",
                        e.name, c.unbounded
                    ));
                }
            }
        }
    }
    println!(
        "guard 5a: {} profiles\n{}",
        profiles().len(),
        lines.join("\n")
    );
    assert!(fails.is_empty(), "{}", fails.join("\n"));
}

// ===== Guard 5b: a record built for weight =====

/// The heaviest raw value of at most `limit` bytes of `json_size` and at
/// most `w` of weight: `k` empty strings in an array, the bytes left in the
/// first (a string alone when not even one more value is allowed).
fn raw_of_weight(limit: usize, w: u64) -> Option<Value> {
    let v = VALUE_COST as u64;
    if w < v || limit < 2 {
        return None;
    }
    let k = (((limit - 2) / 3) as u64).min(w / v - 1);
    if k == 0 {
        let bytes = ((limit - 2) as u64).min(w - v) as usize;
        return Some(json!("x".repeat(bytes)));
    }
    let bytes = ((limit as u64 - 2 - 3 * k).min(w - v * (1 + k))) as usize;
    let mut a = vec![json!(""); k as usize];
    a[0] = json!("x".repeat(bytes));
    Some(Value::Array(a))
}

/// A date the model reads (`{"$date": 1}` and one ignored key holding as
/// many empty arrays as 256 bytes of `json_size` allow): the heaviest value
/// a date slot that is not lenient keeps without making the record invalid.
fn readable_heavy_date() -> Value {
    let mut k = 0;
    loop {
        let v = json!({"$date": 1, "a": vec![json!([]); k + 1]});
        if bound::json_size(&v, MAX_FIXED, 4).is_none() {
            return json!({"$date": 1, "a": vec![json!([]); k]});
        }
        k += 1;
    }
}

/// A string of `bytes` bytes, or of `bytes / 4` four-byte characters for a
/// class measured in characters.
fn heavy_string(class: Class, n: usize) -> Value {
    match unit(class) {
        Unit::Chars => json!("😀".repeat(n)),
        Unit::Bytes => json!("x".repeat(n)),
    }
}

/// The value of `r` that weighs most where only its rule limits it (orders
/// 1 and 2, the parts of objects, must-keep lists): strings at their bound
/// (LABEL in four-byte characters), raw values and dates node-dense at
/// their bound (a date that is not lenient as [`readable_heavy_date`]), a
/// number in an `Any` slot as a 256-byte array, objects with every rule
/// heavy and `null` at their omitted keys, must-keep lists at their count of
/// heavy entries. `None`: absent (an unbounded EXEMPT, a required omitted
/// key, a list the budget sizes).
fn heavy(r: &Rule) -> Option<Value> {
    if r.omit {
        return (r.slot != Slot::Req).then_some(Value::Null);
    }
    Some(match r.class {
        Class::Id
        | Class::Username
        | Class::KeyId
        | Class::Token
        | Class::Url
        | Class::NameList
        | Class::Key
        | Class::Blob
        | Class::Label
        | Class::LabelBytes
        | Class::Prose
        | Class::Text => heavy_string(r.class, r.bound),
        Class::Md => md_sized(u64::MAX)?,
        Class::MdPreview => json!([{"type": "PARAGRAPH", "value": [
            {"type": "PLAIN_TEXT", "value": "😀".repeat(r.bound)}]}]),
        Class::Value => raw_of_weight(r.bound, u64::MAX)?,
        Class::Exempt => return None,
        Class::Fixed(Fixed::Date) => match r.slot {
            Slot::Lenient | Slot::Any => raw_of_weight(MAX_FIXED, u64::MAX)?,
            Slot::Opt | Slot::Req => readable_heavy_date(),
        },
        Class::Fixed(_) if r.slot == Slot::Any => raw_of_weight(MAX_FIXED, u64::MAX)?,
        Class::Fixed(Fixed::Bool) => json!(true),
        Class::Fixed(Fixed::UInt | Fixed::U32 | Fixed::Int | Fixed::Float) => json!(1),
        Class::Object(t) => heavy_object(t),
        Class::List(l) => {
            let e = heavy_entry(&l.elem);
            Value::Array(vec![e; l.max])
        }
        // Only a budget sizes these.
        Class::Reactions(_) | Class::Attachments(_) => return None,
        Class::UrlMeta => Value::Object(
            (0..MAX_META_ENTRIES)
                .map(|i| (format!("{i:0>255}"), json!("x".repeat(bound::MAX_URL))))
                .collect(),
        ),
        Class::FieldValue => json!("x".repeat(MAX_FIELD_VALUE)),
        Class::Record(p) => heavy_record(p),
    })
}

fn heavy_object(t: &Table) -> Value {
    Value::Object(
        t.rules
            .iter()
            .filter_map(|r| heavy(r).map(|v| (r.key.to_owned(), v)))
            .collect(),
    )
}

/// A list entry at its most bytes.
fn heavy_entry(e: &Elem) -> Value {
    match e {
        Elem::Str(c, b) => heavy_string(*c, *b),
        Elem::Object(t) => heavy_object(t),
    }
}

/// An identifier entry with no string bytes: every string field `""`, every
/// other field heavy, `null` at the omitted keys (what an enclosing record
/// counts most per unit of the entry's own cost).
fn empty_entry(e: &Elem) -> Value {
    match e {
        Elem::Str(..) => json!(""),
        Elem::Object(t) => Value::Object(
            t.rules
                .iter()
                .filter_map(|r| {
                    let v = if !r.omit && string_kind(r.class).is_some() {
                        Some(json!(""))
                    } else {
                        heavy(r)
                    };
                    v.map(|v| (r.key.to_owned(), v))
                })
                .collect(),
        ),
    }
}

/// An `md` tree of at most `w` weight (with its key `md`) within the
/// tree's limits: node-dense, the bytes left in its first text.
fn md_sized(w: u64) -> Option<Value> {
    let fw = |v: &Value| "md".len() as u64 + bound::value_weight(v);
    if fw(&md_of(4)) > w {
        return None;
    }
    let (mut lo, mut hi) = (4, MAX_MD_NODES);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if fw(&md_of(mid)) <= w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let mut v = md_of(lo);
    let bytes = md_bytes(&v);
    let more = (w - fw(&v)).min((MAX_MD_TEXT_BYTES - bytes) as u64) as usize;
    if let Some(t) = v[0]["value"].get_mut(0) {
        t["value"] = json!(format!("a{}", "x".repeat(more)));
    }
    Some(v)
}

/// The string and key bytes `md::within_limits` counts.
fn md_bytes(v: &Value) -> usize {
    match v {
        Value::String(s) => s.len(),
        Value::Array(a) => a.iter().map(md_bytes).sum(),
        Value::Object(o) => o.iter().map(|(k, x)| k.len() + md_bytes(x)).sum(),
        _ => 0,
    }
}

/// The heaviest value of `r` whose part weight is at most `w` (a part the
/// budget keeps whole or drops: `Drop`, `Fit`, `Capped`).
fn sized(r: &Rule, w: u64) -> Option<Value> {
    let key = r.key.len() as u64;
    let v = VALUE_COST as u64;
    if let Some(h) = heavy(r)
        && part_weight(r, &h) <= w
    {
        return Some(h);
    }
    if r.omit || w < key + v {
        return None;
    }
    let left = w - key;
    match r.class {
        Class::Value => raw_of_weight(r.bound, left),
        Class::Exempt => raw_of_weight(usize::MAX, left),
        Class::Md => md_sized(w),
        Class::Id
        | Class::Username
        | Class::KeyId
        | Class::Token
        | Class::Url
        | Class::NameList
        | Class::Key
        | Class::Blob
        | Class::Label
        | Class::LabelBytes
        | Class::Prose
        | Class::Text => {
            let room = (left - v) as usize;
            Some(match unit(r.class) {
                Unit::Chars => heavy_string(r.class, (room / 4).min(r.bound)),
                Unit::Bytes => heavy_string(r.class, room.min(r.bound)),
            })
        }
        Class::List(l) => {
            let e = heavy_entry(&l.elem);
            let n = ((left - v) / entry_weight(l, &e)) as usize;
            Some(Value::Array(vec![e; n.min(l.max)]))
        }
        Class::Attachments(t) => Some(fill_attachments(t, r.key, w)),
        Class::MdPreview
        | Class::Fixed(_)
        | Class::Object(_)
        | Class::Reactions(_)
        | Class::UrlMeta
        | Class::FieldValue
        | Class::Record(_) => None,
    }
}

/// Attachments of at most `w` weight with the key: up to
/// `MAX_ATTACHMENTS_PER_LEVEL` entries of one long TEXT field each.
fn fill_attachments(t: &Table, key: &str, w: u64) -> Value {
    let v = VALUE_COST as u64;
    let base = key.len() as u64 + v;
    let field = t
        .rules
        .iter()
        .find(|r| !r.omit && matches!(r.class, Class::Text))
        .expect("an attachment table with a TEXT field");
    let one = 2 * v + field.key.len() as u64;
    let left = w.saturating_sub(base);
    if left < one {
        return json!([]);
    }
    let per_max = one + field.bound as u64;
    let n = left.div_ceil(per_max).min(MAX_ATTACHMENTS_PER_LEVEL as u64);
    let bytes = (left / n - one).min(field.bound as u64) as usize;
    let mut e = seed(t);
    e.insert(field.key.to_owned(), json!("x".repeat(bytes)));
    Value::Array(vec![Value::Object(e); n as usize])
}

/// The Head and Tail parts of one order filled to `room` with what an
/// enclosing record counts most: identifier lists in the order of what one
/// empty entry adds beyond its own cost, each up to its count, reactions of
/// empty usernames and names, other lists of heavy entries; the bytes left
/// into the strings of the entries kept.
fn fill_room(p: &Profile, rules: &[&'static Rule], room: u64) -> BTreeMap<&'static str, Value> {
    let v = VALUE_COST as u64;
    let mut out: BTreeMap<&'static str, Value> = BTreeMap::new();
    let mut left = room;
    for r in rules {
        let base = r.key.len() as u64 + v;
        left = left.saturating_sub(base);
        out.insert(
            r.key,
            match r.class {
                Class::Reactions(_) => json!({}),
                _ => json!([]),
            },
        );
    }
    // (extra per entry, rule) by what an entry adds beyond its own cost.
    let mut items: Vec<(u64, &'static Rule)> = rules
        .iter()
        .map(|r| {
            let extra = match r.class {
                Class::List(l) if l.id_cost => {
                    let e = empty_entry(&l.elem);
                    bound::value_weight(&e) - entry_weight(l, &e)
                }
                Class::Reactions(_) => v - ID_ENTRY_COST as u64,
                _ => 0,
            };
            (extra, *r)
        })
        .collect();
    items.sort_by_key(|(x, _)| std::cmp::Reverse(*x));
    for (_, r) in &items {
        match r.class {
            Class::List(l) => {
                let e = if l.id_cost {
                    empty_entry(&l.elem)
                } else {
                    heavy_entry(&l.elem)
                };
                let cost = entry_weight(l, &e);
                let n = (left / cost).min(l.max as u64);
                left -= n * cost;
                out.insert(r.key, Value::Array(vec![e; n as usize]));
            }
            Class::Reactions(_) => {
                // Keys of up to MAX_REACTION_USERS usernames and as many names.
                let users = reaction_users_max() as u64;
                let mut m = Map::new();
                for k in 0..MAX_REACTION_KEYS {
                    let name = format!("{k:03}");
                    let fixed =
                        name.len() as u64 + v + ("usernames".len() + "names".len()) as u64 + 2 * v;
                    if left < fixed + 2 * ID_ENTRY_COST as u64 {
                        break;
                    }
                    let n = ((left - fixed) / (2 * ID_ENTRY_COST as u64)).min(users);
                    left -= fixed + 2 * n * ID_ENTRY_COST as u64;
                    let e = vec![json!(""); n as usize];
                    m.insert(name, json!({"usernames": e, "names": e}));
                }
                out.insert(r.key, Value::Object(m));
            }
            _ => panic!("{}.{}: a Head or Tail part that is no list", p.name, r.key),
        }
    }
    // The bytes left: into the first string of the entries, up to its bound.
    for (_, r) in &items {
        if left == 0 {
            break;
        }
        let Class::List(l) = r.class else { continue };
        let (field, bound): (Option<&str>, usize) = match l.elem {
            Elem::Str(_, b) => (None, b),
            Elem::Object(t) => match marker_rule(t) {
                Some(m) => (Some(m.key), m.bound),
                None => continue,
            },
        };
        let Some(Value::Array(a)) = out.get_mut(r.key) else {
            continue;
        };
        for e in a.iter_mut() {
            if left == 0 {
                break;
            }
            let add = (bound as u64).min(left) as usize;
            let s = json!("x".repeat(add));
            match field {
                None => *e = s,
                Some(k) => e[k] = s,
            }
            left -= add as u64;
        }
    }
    out
}

/// One record of `p` built for weight, part by part in the table's order
/// as the budget pass keeps them (guard 5b): every part `heavy` where only
/// its rule limits it, capped parts at their cap, each Head/Tail order
/// filled to its share ([`fill_room`]), each `Drop`/`Fit` part and the
/// attachments sized to what remains. A nested record is built the same
/// way, so it is heavy as its encloser counts it.
fn heavy_record(p: &'static Profile) -> Value {
    let mut o = Map::new();
    let mut remaining = (p.budget - VALUE_COST) as u64;
    let mut orders: Vec<u8> = p.table.rules.iter().map(|r| r.order).collect();
    orders.sort_unstable();
    orders.dedup();
    let group = |order: u8| -> Vec<&'static Rule> {
        p.table
            .rules
            .iter()
            .filter(|r| r.order == order && !r.omit && matches!(r.short, Short::Head | Short::Tail))
            .collect()
    };
    // What each later share takes, kept free of the parts the budget
    // decides before it (a nested record's identifier entries count most
    // to its encloser: `lastMessage.content` must leave the mentions their
    // share).
    let reserve: BTreeMap<u8, u64> = orders
        .iter()
        .map(|o| {
            let share = p
                .shares
                .iter()
                .find(|(x, _)| x == o)
                .map_or(0, |(_, s)| *s as u64);
            let g = group(*o);
            let plan = fill_room(p, &g, share);
            let used: u64 = g.iter().map(|r| part_weight(r, &plan[r.key])).sum();
            (*o, used)
        })
        .collect();
    for order in orders.iter().copied() {
        let later: u64 = reserve.range(order + 1..).map(|(_, w)| w).sum();
        let room = p
            .shares
            .iter()
            .find(|(o, _)| *o == order)
            .map_or(remaining, |(_, s)| (*s as u64).min(remaining));
        let mut plan = fill_room(p, &group(order), room);
        for r in p.table.rules.iter().filter(|r| r.order == order) {
            let val = if r.omit {
                heavy(r)
            } else {
                match r.short {
                    Short::Keep => heavy(r),
                    Short::Capped(cap) => sized(r, cap),
                    Short::Head | Short::Tail => plan.remove(r.key),
                    Short::Drop(_) | Short::Fit(_) => sized(r, remaining.saturating_sub(later)),
                    Short::Attachments => match r.class {
                        Class::Attachments(t) => {
                            Some(fill_attachments(t, r.key, remaining.saturating_sub(later)))
                        }
                        _ => None,
                    },
                }
            };
            let Some(x) = val else { continue };
            let w = part_weight(r, &x);
            match r.short {
                Short::Capped(_) => {}
                Short::Keep
                | Short::Head
                | Short::Tail
                | Short::Drop(_)
                | Short::Fit(_)
                | Short::Attachments => remaining = remaining.saturating_sub(w),
            }
            o.insert(r.key.to_owned(), x);
        }
    }
    Value::Object(o)
}

/// The weight of a value by this test's own definition: `VALUE_COST` a
/// value, plus the bytes of its strings and keys.
fn generic_weight(v: &Value) -> u64 {
    let mut w = 0;
    let mut stack = vec![v];
    while let Some(x) = stack.pop() {
        w += VALUE_COST as u64;
        match x {
            Value::String(s) => w += s.len() as u64,
            Value::Array(a) => stack.extend(a),
            Value::Object(o) => {
                for (k, c) in o {
                    w += k.len() as u64;
                    stack.push(c);
                }
            }
            _ => {}
        }
    }
    w
}

/// The bytes of the strings of a value (keys not counted).
fn string_bytes(v: &Value) -> u64 {
    let mut n = 0;
    let mut stack = vec![v];
    while let Some(x) = stack.pop() {
        match x {
            Value::String(s) => n += s.len() as u64,
            Value::Array(a) => stack.extend(a),
            Value::Object(o) => stack.extend(o.values()),
            _ => {}
        }
    }
    n
}

/// Profiles whose instance stays under nine tenths of the pinned ceiling,
/// with the ratio (in hundredths) and why the arithmetic is above what a
/// record reaches.
const LOOSE: &[(&str, u64, &str)] = &[];

/// `record` with every Head and Tail list of its own table doubled, up to
/// its count (the entries repeated); `None` when none grew.
fn overfilled(p: &Profile, record: &Value) -> Option<Value> {
    let mut out = record.clone();
    let mut grew = false;
    for r in p.table.rules.iter().filter(|r| {
        !r.omit && matches!(r.short, Short::Head | Short::Tail) && matches!(r.class, Class::List(_))
    }) {
        let Class::List(l) = r.class else { continue };
        let Some(a) = out.get_mut(r.key).and_then(Value::as_array_mut) else {
            continue;
        };
        let n = a.len();
        let more = n.min(l.max.saturating_sub(n));
        a.extend_from_within(..more);
        grew |= more > 0;
    }
    grew.then_some(out)
}

#[test]
fn guard_5b_a_record_per_profile_built_for_weight() {
    let mut fails = Vec::new();
    let mut lines = Vec::new();
    let mut loose = Vec::new();
    for e in profiles() {
        let p = e.profile;
        let record = heavy_record(p);
        let c = match (e.check)(&record, &[]) {
            Ok(c) => c,
            Err(r) => {
                fails.push(format!("{}: refused ({r})", e.name));
                continue;
            }
        };
        if let Err(g) = (e.gate)(record.clone()) {
            fails.push(format!("{}: the gate gave {g:?}", e.name));
        }
        // What the budget does not decide comes out whole.
        for r in p.table.rules.iter().filter(|r| {
            !r.omit && r.order <= 2 && matches!(r.short, Short::Keep | Short::Capped(_))
        }) {
            if c.value.get(r.key) != record.get(r.key) {
                fails.push(format!(
                    "{}: `{}` (order {}, must keep) did not come out whole",
                    e.name, r.key, r.order
                ));
            }
        }
        let w = u64::from(c.weight);
        let pinned = CEILINGS
            .iter()
            .find(|(n, ..)| *n == e.name)
            .map_or(0, |(_, x, _)| *x);
        let ratio = w * 100 / pinned.max(1);
        lines.push(format!(
            "  {}: weight {w}, ceiling {pinned}, {ratio}/100",
            e.name
        ));
        if w > pinned {
            let now = ceiling(p).own;
            fails.push(if w <= now {
                format!(
                    "{}: a record weighs {w}, over its pinned ceiling {pinned} but within the \
                     ceiling guard 5a computes now, {now}: only the pin is stale; see guard 5a's \
                     message (pin the new number in CEILINGS with the reason in the commit{FIGURES})",
                    e.name
                )
            } else {
                format!(
                    "{}: a record weighs {w}, over its pinned ceiling {pinned} and over the \
                     ceiling guard 5a computes now, {now}: the arithmetic misses what the walk \
                     keeps, or the walk keeps more than the tables allow (a defect of the walk, \
                     e.g. a budget comparison): find which before pinning anything",
                    e.name
                )
            });
        }
        if w * 10 < pinned * 9 {
            loose.push((e.name, ratio));
        }
        if let Some(m) = over_budget(p, &c) {
            fails.push(format!("{}: {m}", e.name));
        }
        // The same record with its Head and Tail lists past their shares:
        // the walk must trim them back.
        let Some(over) = overfilled(p, &record) else {
            continue;
        };
        match (e.check)(&over, &[]) {
            Err(r) => fails.push(format!("{}: overfilled, refused ({r})", e.name)),
            Ok(c) => {
                if u64::from(c.weight) > pinned {
                    let now = ceiling(p).own;
                    fails.push(format!(
                        "{}: overfilled, weighs {}, over its pinned ceiling {pinned}{}",
                        e.name,
                        c.weight,
                        if u64::from(c.weight) <= now {
                            format!(
                                " but within guard 5a's ceiling now, {now}: only the pin is stale"
                            )
                        } else {
                            format!(
                                " and over guard 5a's ceiling now, {now}: the walk does not trim \
                                 its lists back, or the arithmetic misses what it keeps"
                            )
                        }
                    ));
                }
                if let Some(m) = over_budget(p, &c) {
                    fails.push(format!("{}: overfilled, {m}", e.name));
                }
            }
        }
    }
    let want: Vec<(&str, u64)> = LOOSE.iter().map(|(n, r, _)| (*n, *r)).collect();
    if loose != want {
        fails.push(format!(
            "instances under nine tenths of their ceiling (profile, hundredths) {loose:?}, listed \
             in LOOSE {want:?}. A ratio that fell while the tables did not change means the walk \
             now keeps less than the tables promise (a defect of the walk, e.g. a budget \
             comparison) or guard 5a's arithmetic now counts more than the walk can keep: find \
             which; LOOSE is for neither. LOOSE is only for a profile whose record cannot reach \
             its ceiling by design, with the reason; after a change of heavy_record, raise the \
             instance; a profile listed that now reaches nine tenths leaves LOOSE"
        ));
    }
    println!(
        "guard 5b: {} profiles\n{}",
        profiles().len(),
        lines.join("\n")
    );
    assert!(fails.is_empty(), "{}", fails.join("\n"));
}
