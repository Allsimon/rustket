//! The stack a gated parse needs (design §3.12 test 17, risk M4): the
//! deepest documents serde_json reads, and the deepest the gate keeps,
//! parsed through the gate into the typed models, cloned and dropped on a
//! thread with a small stack ([`STACK`]).
//!
//! The walk is iterative except along the tables (attachments, at most
//! `walk::MAX_ATTACHMENT_DEPTH` = 4 levels); raw values and `md` trees are
//! measured without recursion and pruned before the typed models, which
//! recurse, read them. Two kinds of case: a document past every limit (the
//! deep part must be gone: the gate pruned it), and a document at the
//! limits (the deep part must be kept, its depth asserted on the output:
//! a case that lost it would prove nothing). A gate that let deeper parts
//! through would overflow the stack here and abort this binary, which is
//! why it is a binary of its own. Every case runs in a spawned thread with
//! the stack size set (the main thread's differs between Linux, macOS and
//! Windows), and a panic in it is a failure.
//!
//! The threads these sizes stand for: the desktop parses on tokio's workers
//! and blocking threads (tokio's default, 2 MiB) and the mobile facade on
//! its runtime's (`rustket-ffi/src/runtime.rs` `THREAD_STACK`, 8 MiB). CI
//! runs this binary in debug only, on Linux, macOS and Windows.
//!
//! Least stack each case needs, measured on Linux x86_64
//! (`x86_64-unknown-linux-gnu`) with `rustc 1.99.1 (58cf8f9c3 2026-10-13)`
//! by halving and doubling the thread's size (`STACK_PROBE=<bytes>`
//! overrides it), to 4 KiB (2026-12-15; KiB, debug / release):
//!
//! | case | debug | release |
//! |---|---|---|
//! | deep attachments (past the limit) | 264 | 64 |
//! | deep `md` (past the limit) | 220 | 52 |
//! | deep PLAINTEXT (past the limit) | 252 | 60 |
//! | deep room `customFields` (past the limit) | 216 | 52 |
//! | `md` at its depth limit, kept | 152 | 44 |
//! | the deepest kept message | 260 | 68 |
//! | the same in a reported message and a moderation report | 340 | 100 |
//! | room `customFields` at their depth limit, kept | 76 | 28 |
//! | the frame builder at serde_json's depth limit, kept | 264 | 64 |
//! | the frame builder, objects to serde_json's depth limit, kept | 280 | 68 |
//!
//! On Linux x86_64 the cases run on about 1.5 times the largest need,
//! rounded up to 64 KiB: 512 KiB in debug, 192 KiB in release. Elsewhere
//! (not measured: other ABIs and frame layouts) they run on the sizes used
//! before, 1 MiB in debug and 512 KiB in release. Each is far under the
//! threads the parses run on. CI installs the current stable toolchain, not
//! the one measured with: debug frame sizes move between releases, so a
//! later rustc can need more on Linux (a loud stack-overflow abort, then
//! measure again); on Windows and macOS CI runs only the generous sizes,
//! never measured there.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use rocketchat::bound::MAX_VALUE_DEPTH;
use rocketchat::e2e::DecryptedMessage;
use rocketchat::models::admin::{ModerationReport, ReportedMessage};
use rocketchat::models::md::MAX_MD_DEPTH;
use rocketchat::models::{Message, Room};
use serde_json::Value;

/// The stack of a case's thread; see the module doc.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const STACK: usize = if cfg!(debug_assertions) {
    STACK_DEBUG
} else {
    STACK_RELEASE
};
#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
const STACK: usize = if cfg!(debug_assertions) {
    1 << 20
} else {
    512 << 10
};
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const STACK_DEBUG: usize = 512 << 10;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const STACK_RELEASE: usize = 192 << 10;

/// [`STACK`], or `STACK_PROBE` (bytes) to measure a case's need.
fn stack() -> usize {
    std::env::var("STACK_PROBE")
        .ok()
        .map_or(STACK, |v| v.parse().unwrap())
}

/// Runs `f` on a thread with [`STACK`] bytes of stack and reports a panic.
fn on_small_stack(name: &str, f: impl FnOnce() + Send + 'static) {
    let h = std::thread::Builder::new()
        .name(name.to_owned())
        .stack_size(stack())
        .spawn(f)
        .expect("spawn");
    if let Err(e) = h.join() {
        let m = e
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| e.downcast_ref::<&str>().map(|s| (*s).to_owned()))
            .unwrap_or_default();
        panic!("{name}: {m}");
    }
}

/// `leaf` inside `n - 1` arrays (`[[…leaf…]]`): `n` deep for a scalar leaf.
fn nested(n: usize, leaf: &str) -> String {
    format!("{}{leaf}{}", "[".repeat(n - 1), "]".repeat(n - 1))
}

/// The deepest nesting serde_json reads into a `Value` (its recursion limit
/// of 128 open containers), found and checked here so the cases sit at it.
fn deepest() -> usize {
    let ok = |n: usize| serde_json::from_str::<Value>(&nested(n, "1")).is_ok();
    let n = (1..=256).take_while(|n| ok(*n)).last().unwrap();
    assert!(!ok(n + 1));
    assert_eq!(n, 128, "serde_json's recursion limit moved");
    n
}

/// A message whose attachments nest until the document is `depth` deep:
/// `{"attachments": [{"attachments": [ … ]}]}`, each level an object in an
/// array.
fn deep_attachments(depth: usize) -> String {
    // The message object, then two containers per attachment level.
    let levels = (depth - 1) / 2;
    let mut s = String::new();
    for _ in 0..levels {
        s.push_str(r#"{"text":"t","attachments":["#);
    }
    s.push_str("{}");
    for _ in 0..levels {
        s.push_str("]}");
    }
    s
}

/// The attachment levels of a parsed message.
fn levels(a: &[rocketchat::models::MessageAttachment]) -> usize {
    a.iter()
        .map(|x| 1 + x.attachments.as_deref().map_or(0, levels))
        .max()
        .unwrap_or(0)
}

#[test]
fn a_deep_attachment_document_parses_and_drops_on_a_small_stack() {
    let depth = deepest() - 1;
    on_small_stack("attachments", move || {
        let text = format!(
            r#"{{"_id":"m","rid":"r","msg":"x","attachments":[{}]}}"#,
            deep_attachments(depth - 2)
        );
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(json_depth(&v), depth);
        drop(v);
        let m: Message = serde_json::from_str(&text).unwrap();
        // `walk::MAX_ATTACHMENT_DEPTH`.
        assert_eq!(levels(m.attachments.as_deref().unwrap_or_default()), 4);
        drop(m);
    });
}

#[test]
fn a_deep_md_parses_and_drops_on_a_small_stack() {
    let depth = deepest();
    on_small_stack("md", move || {
        // `md` at depth 2 of the message: its tree reaches the limit.
        let text = format!(
            r#"{{"_id":"m","rid":"r","msg":"x","md":{}}}"#,
            nested(depth - 2, r#"{"type":"PLAIN_TEXT","value":"a"}"#)
        );
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(json_depth(&v), depth);
        drop(v);
        let m: Message = serde_json::from_str(&text).unwrap();
        // Past `md::MAX_MD_DEPTH` (32): dropped, the text stays.
        assert!(m.md.is_none());
        assert_eq!(m.msg, "x");
    });
}

#[test]
fn a_deep_plaintext_parses_and_drops_on_a_small_stack() {
    let depth = deepest() - 1;
    on_small_stack("plaintext", move || {
        let text = format!(
            r#"{{"msg":"x","attachments":[{}]}}"#,
            deep_attachments(depth - 2)
        );
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(json_depth(&v), depth);
        let d = DecryptedMessage::from_owned(v).unwrap();
        assert_eq!(levels(d.attachments.as_deref().unwrap_or_default()), 4);
        // The md of an attachment nested to the limit, under PLAINTEXT.
        let text = format!(
            r#"{{"msg":"x","attachments":[{{"md":{}}}]}}"#,
            nested(deepest() - 4, r#"{"type":"PLAIN_TEXT","value":"a"}"#)
        );
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(json_depth(&v), deepest());
        let d = DecryptedMessage::from_owned(v).unwrap();
        let a = d.attachments.unwrap_or_default();
        assert!(a[0].md.is_none());
    });
}

#[test]
fn deep_room_custom_fields_parse_and_drop_on_a_small_stack() {
    let depth = deepest();
    on_small_stack("customFields", move || {
        let text = format!(
            r#"{{"_id":"r","t":"p","customFields":{}}}"#,
            nested(depth - 1, "1")
        );
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(json_depth(&v), depth);
        drop(v);
        let r: Room = serde_json::from_str(&text).unwrap();
        // Past `bound::MAX_VALUE_DEPTH` (16): dropped and marked.
        assert!(r.custom_fields.is_none());
        assert!(r.bounded.custom_fields_dropped);
    });
}

/// The nesting of a value (a scalar is 1), without recursion.
fn json_depth(v: &Value) -> usize {
    let mut most = 0;
    let mut stack = vec![(v, 1usize)];
    while let Some((v, d)) = stack.pop() {
        most = most.max(d);
        match v {
            Value::Array(a) => stack.extend(a.iter().map(|x| (x, d + 1))),
            Value::Object(o) => stack.extend(o.values().map(|x| (x, d + 1))),
            _ => {}
        }
    }
    most
}

/// An `md` tree exactly `depth` deep (the root array is 1): a paragraph of
/// BOLD nodes nested as far as they go, the innermost node one the typed
/// model keeps as an unknown `Value` that fills the last levels.
fn md_tree(depth: usize) -> String {
    // The root array at 1, the paragraph at 2, its `value` at 3: inline
    // nodes at the even depths from 4.
    fn inline(at: usize, depth: usize) -> String {
        if depth >= at + 3 {
            format!(r#"{{"type":"BOLD","value":[{}]}}"#, inline(at + 2, depth))
        } else {
            format!(r#"{{"type":"FILL","value":{}}}"#, nested(depth - at, "1"))
        }
    }
    format!(r#"[{{"type":"PARAGRAPH","value":[{}]}}]"#, inline(4, depth))
}

/// The limits the needs in the module doc were measured with. At 1.5 times
/// the need a doubled limit can still fit (the report case needs between
/// 340 and 512 KiB in debug with `MAX_MD_DEPTH` at 64), so a moved limit
/// fails here and the needs are measured again.
fn measured_limits() {
    for (name, now, measured) in [
        ("md::MAX_MD_DEPTH", MAX_MD_DEPTH, 32),
        ("bound::MAX_VALUE_DEPTH", MAX_VALUE_DEPTH, 16),
    ] {
        assert_eq!(
            now, measured,
            "{name} moved: measure each case's stack again (STACK_PROBE) and set STACK and the module doc's table"
        );
    }
}

/// The depth of a typed value written back as JSON.
fn depth_of<T: serde::Serialize>(t: &T) -> usize {
    json_depth(&serde_json::to_value(t).unwrap())
}

/// `walk::MAX_ATTACHMENT_DEPTH`, the levels the gate keeps.
const KEPT_ATTACHMENT_LEVELS: usize = 4;

/// A message with an `md` at its depth limit and attachments nested
/// `levels` deep, the innermost with an `md` and a `descriptionMd` at the
/// limit.
fn message_with(levels: usize) -> String {
    let md = md_tree(MAX_MD_DEPTH);
    let mut inner = format!(r#"{{"text":"t","md":{md},"descriptionMd":{md}}}"#);
    for _ in 1..levels {
        inner = format!(r#"{{"text":"t","attachments":[{inner}]}}"#);
    }
    format!(r#"{{"_id":"m","rid":"r","msg":"x","md":{md},"attachments":[{inner}]}}"#)
}

/// The deepest message the gate keeps whole.
fn deepest_kept_message() -> String {
    message_with(KEPT_ATTACHMENT_LEVELS)
}

/// The innermost attachment of a parsed message.
fn innermost(m: &Message) -> &rocketchat::models::MessageAttachment {
    let mut a = &m.attachments.as_deref().unwrap()[0];
    while let Some(next) = a.attachments.as_deref().and_then(<[_]>::first) {
        a = next;
    }
    a
}

/// What [`deepest_kept_message`] must keep: every level, every tree.
fn assert_kept_whole(m: &Message) {
    assert_eq!(
        levels(m.attachments.as_deref().unwrap_or_default()),
        KEPT_ATTACHMENT_LEVELS
    );
    assert_eq!(depth_of(&m.md), MAX_MD_DEPTH);
    let a = innermost(m);
    assert_eq!(depth_of(&a.md), MAX_MD_DEPTH);
    assert_eq!(depth_of(&a.description_md), MAX_MD_DEPTH);
}

#[test]
fn an_md_at_its_depth_limit_is_kept_and_parses_on_a_small_stack() {
    measured_limits();
    on_small_stack("md kept", move || {
        let text = |d: usize| format!(r#"{{"_id":"m","rid":"r","msg":"x","md":{}}}"#, md_tree(d));
        // The limit, found by name: one level more is dropped.
        let m: Message = serde_json::from_str(&text(MAX_MD_DEPTH + 1)).unwrap();
        assert!(m.md.is_none());
        let m: Message = serde_json::from_str(&text(MAX_MD_DEPTH)).unwrap();
        assert_eq!(depth_of(&m.md), MAX_MD_DEPTH);
        let c = m.clone();
        drop(m);
        drop(c);
    });
}

#[test]
fn the_deepest_kept_message_parses_clones_and_drops_on_a_small_stack() {
    measured_limits();
    on_small_stack("message kept", move || {
        // One attachment level more is cut to the kept levels.
        let m: Message = serde_json::from_str(&message_with(KEPT_ATTACHMENT_LEVELS + 1)).unwrap();
        assert_eq!(
            levels(m.attachments.as_deref().unwrap_or_default()),
            KEPT_ATTACHMENT_LEVELS
        );
        let m: Message = serde_json::from_str(&deepest_kept_message()).unwrap();
        assert_kept_whole(&m);
        let c = m.clone();
        drop(m);
        assert_kept_whole(&c);
        drop(c);
    });
}

#[test]
fn a_report_of_the_deepest_kept_message_parses_on_a_small_stack() {
    measured_limits();
    on_small_stack("reports", move || {
        let text = format!(r#"{{"_id":"p","message":{}}}"#, deepest_kept_message());
        let r: ReportedMessage = serde_json::from_str(&text).unwrap();
        assert_kept_whole(r.message.as_ref().unwrap());
        let c = r.clone();
        drop(r);
        drop(c);
        let r: ModerationReport = serde_json::from_str(&text).unwrap();
        assert_kept_whole(r.message.as_ref().unwrap());
        let c = r.clone();
        drop(r);
        drop(c);
    });
}

#[test]
fn room_custom_fields_at_their_depth_limit_are_kept_on_a_small_stack() {
    measured_limits();
    on_small_stack("customFields kept", move || {
        let text = |d: usize| format!(r#"{{"_id":"r","t":"p","customFields":{}}}"#, nested(d, "1"));
        // The limit, found by name: one level more is dropped.
        let r: Room = serde_json::from_str(&text(MAX_VALUE_DEPTH + 1)).unwrap();
        assert!(r.custom_fields.is_none());
        let r: Room = serde_json::from_str(&text(MAX_VALUE_DEPTH)).unwrap();
        assert_eq!(
            json_depth(r.custom_fields.as_ref().unwrap()),
            MAX_VALUE_DEPTH
        );
        let c = r.clone();
        drop(r);
        drop(c);
    });
}

/// A changed-message frame whose attachments nest `n` levels (inside the
/// first, each `attachments` value is weighed apart), the innermost holding
/// `fill` (a JSON text).
fn frame(n: usize, fill: &str) -> String {
    let mut inner = format!(r#"{{"text":"t","fill":{fill}}}"#);
    for _ in 1..n {
        inner = format!(r#"{{"text":"t","attachments":[{inner}]}}"#);
    }
    format!(
        r#"{{"msg":"changed","collection":"stream-room-messages","fields":{{"eventName":"r","args":[{{"_id":"m","rid":"r","msg":"x","attachments":[{inner}]}}]}}}}"#
    )
}

/// The nested `attachments` levels whose innermost apart array the builder
/// keeps under the session's frame cap, measured with.
const APART_LEVELS: usize = 31;

fn text_depth(text: &str) -> usize {
    json_depth(&serde_json::from_str(text).unwrap())
}

#[test]
fn the_frame_builder_at_the_depth_limit_keeps_its_nested_parts_on_a_small_stack() {
    // The builder's cap in a session (`SessionOptions::max_frame_weight`).
    let cap = rocketchat::SessionOptions::default().max_frame_weight;
    // What the builder keeps, by its depth (it clones and drops it too).
    // (`None` past the cap or past serde_json's depth limit.)
    let built = |text: &str| rocketchat::rest::built_depth(text, cap).ok().flatten();
    // The most levels whose innermost part, an array (itself weighed
    // apart), the builder keeps: each nested apart part is weighed against
    // what is left of the one around it.
    let kept = |n: usize| {
        let t = frame(n, "[1]");
        built(&t).is_some_and(|d| d == text_depth(&t))
    };
    let n = (1..=64).take_while(|n| kept(*n)).last().unwrap();
    assert!(!kept(n + 1));
    // The apart levels the reserve allows (`rest/record.rs`
    // `RESERVE_DIVISOR`): more would make this case deeper in apart levels
    // than its stack was measured for.
    assert_eq!(
        n, APART_LEVELS,
        "the builder now keeps {n} nested apart levels: measure this case's stack again (STACK_PROBE) and set APART_LEVELS, STACK and the module doc's table"
    );
    // That array nested up to serde_json's depth limit (its entries are
    // not weighed apart).
    let room = deepest() - text_depth(&frame(n, "1"));
    let text = frame(n, &nested(room + 1, "1"));
    assert_eq!(text_depth(&text), deepest());
    on_small_stack("frame", move || {
        let depth = rocketchat::rest::built_depth(&text, cap).unwrap();
        assert_eq!(depth, Some(deepest()), "the nested parts were not kept");
    });
}

/// A frame whose record nests objects under ordinary keys
/// (`{"x":{"x":…}}`) to serde_json's depth limit: no part weighed apart, so
/// the builder keeps it whole at the greatest depth, one object level each
/// (a key, a map, a `value_of` call).
fn object_frame(depth: usize) -> String {
    // The frame, `fields`, `args`, the record and the innermost scalar take
    // five levels.
    let inner = depth - 5;
    format!(
        r#"{{"msg":"changed","collection":"stream-room-messages","fields":{{"eventName":"r","args":[{{"_id":"m","rid":"r","msg":"x","x":{}1{}}}]}}}}"#,
        r#"{"x":"#.repeat(inner),
        "}".repeat(inner)
    )
}

#[test]
fn the_frame_builder_keeps_objects_nested_to_the_depth_limit_on_a_small_stack() {
    let cap = rocketchat::SessionOptions::default().max_frame_weight;
    let text = object_frame(deepest());
    assert_eq!(text_depth(&text), deepest());
    // One level more is past serde_json's limit.
    assert!(rocketchat::rest::built_depth(&object_frame(deepest() + 1), cap).is_err());
    on_small_stack("frame objects", move || {
        let depth = rocketchat::rest::built_depth(&text, cap).unwrap();
        assert_eq!(depth, Some(deepest()), "the nested objects were not kept");
    });
}
