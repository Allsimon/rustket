//! Pure text operations of the composer: formatting around a selection,
//! autocomplete triggers and completion, slash command parsing, quotes and
//! permalinks. Offsets are byte offsets into a `\n`-separated string.

use std::ops::Range;

use rustket_core::compose::clamp;
pub use rustket_core::compose::suggest::{Trigger, TriggerKind, complete, trigger_at};
pub use rustket_core::compose::{
    Edited, close_code_block, parse_slash, permalink, too_long, too_many_bytes, with_quotes,
};

/// Formatting toolbar actions (Rocket.Chat markdown, as the web client's
/// formatting buttons insert it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Bold,
    Italic,
    Strike,
    Code,
    CodeBlock,
    Link,
    Quote,
}

impl Format {
    pub const ALL: [Self; 7] = [
        Self::Bold,
        Self::Italic,
        Self::Strike,
        Self::Code,
        Self::CodeBlock,
        Self::Link,
        Self::Quote,
    ];

    /// Inline markers `(before, after)`; `None` for line-based formats.
    fn markers(self) -> Option<(&'static str, &'static str)> {
        Some(match self {
            Self::Bold => ("*", "*"),
            Self::Italic => ("_", "_"),
            Self::Strike => ("~", "~"),
            Self::Code => ("`", "`"),
            Self::CodeBlock | Self::Link | Self::Quote => return None,
        })
    }
}

/// Applies `fmt` around `sel` (a cursor when empty). Inline formats toggle:
/// a selection already wrapped in the markers is unwrapped.
pub fn apply_format(text: &str, sel: Range<usize>, fmt: Format) -> Edited {
    let sel = clamp(text, sel);
    let selected = &text[sel.clone()];
    if let Some((before, after)) = fmt.markers() {
        // Toggle off: markers right outside or inside the selection.
        let outside = sel.start >= before.len()
            && text[..sel.start].ends_with(before)
            && text[sel.end..].starts_with(after);
        if outside && !selected.is_empty() {
            let start = sel.start - before.len();
            let end = sel.end + after.len();
            let new = format!("{}{}{}", &text[..start], selected, &text[end..]);
            return Edited {
                text: new,
                selection: start..start + selected.len(),
            };
        }
        let inside = selected.len() >= before.len() + after.len()
            && selected.starts_with(before)
            && selected.ends_with(after);
        if inside {
            let inner = &selected[before.len()..selected.len() - after.len()];
            let new = format!("{}{}{}", &text[..sel.start], inner, &text[sel.end..]);
            return Edited {
                text: new,
                selection: sel.start..sel.start + inner.len(),
            };
        }
        let new = format!(
            "{}{before}{selected}{after}{}",
            &text[..sel.start],
            &text[sel.end..]
        );
        let start = sel.start + before.len();
        return Edited {
            text: new,
            selection: start..start + selected.len(),
        };
    }
    match fmt {
        Format::Link => {
            // `[text](https://)`: the URL placeholder is selected for typing.
            let label = selected;
            let url = "https://";
            let new = format!("{}[{label}]({url}){}", &text[..sel.start], &text[sel.end..]);
            let url_start = sel.start + 1 + label.len() + 2;
            Edited {
                text: new,
                selection: url_start..url_start + url.len(),
            }
        }
        Format::CodeBlock => {
            let lead = if sel.start == 0 || text[..sel.start].ends_with('\n') {
                ""
            } else {
                "\n"
            };
            let trail = if text[sel.end..].is_empty() || text[sel.end..].starts_with('\n') {
                ""
            } else {
                "\n"
            };
            let new = format!(
                "{}{lead}```\n{selected}\n```{trail}{}",
                &text[..sel.start],
                &text[sel.end..]
            );
            let start = sel.start + lead.len() + 4;
            Edited {
                text: new,
                selection: start..start + selected.len(),
            }
        }
        Format::Quote => {
            // Prefix every touched line with "> ".
            let line_start = text[..sel.start].rfind('\n').map_or(0, |i| i + 1);
            let line_end = text[sel.end..]
                .find('\n')
                .map_or(text.len(), |i| sel.end + i);
            let block = &text[line_start..line_end];
            let all_quoted = block.lines().all(|l| l.starts_with("> ")) && !block.is_empty();
            let lines: Vec<String> = if block.is_empty() {
                vec!["> ".to_owned()]
            } else if all_quoted {
                block
                    .split('\n')
                    .map(|l| l.strip_prefix("> ").unwrap_or(l).to_owned())
                    .collect()
            } else {
                block.split('\n').map(|l| format!("> {l}")).collect()
            };
            let replaced = lines.join("\n");
            let new = format!("{}{replaced}{}", &text[..line_start], &text[line_end..]);
            let end = line_start + replaced.len();
            Edited {
                text: new,
                selection: end..end,
            }
        }
        _ => Edited {
            text: text.to_owned(),
            selection: sel,
        },
    }
}

/// Inserts `insert` at `sel` (replacing the selection).
pub fn insert(text: &str, sel: Range<usize>, insert: &str) -> Edited {
    let sel = clamp(text, sel);
    let new = format!("{}{insert}{}", &text[..sel.start], &text[sel.end..]);
    let end = sel.start + insert.len();
    Edited {
        text: new,
        selection: end..end,
    }
}

/// Inserts a mention/word at the cursor with a space before it when the
/// previous character is not whitespace, and a trailing space.
pub fn insert_word(text: &str, sel: Range<usize>, word: &str) -> Edited {
    let sel = clamp(text, sel);
    let before = &text[..sel.start];
    let lead = if before.is_empty() || before.ends_with(char::is_whitespace) {
        ""
    } else {
        " "
    };
    insert(text, sel, &format!("{lead}{word} "))
}

/// The byte range of `selected` in `text` that contains (or touches) `cursor`
/// — word/line selections (double/triple click) keep the cursor inside the
/// selected text without an anchor.
pub fn selection_around(text: &str, selected: &str, cursor: usize) -> Option<Range<usize>> {
    if selected.is_empty() {
        return None;
    }
    text.match_indices(selected)
        .map(|(i, s)| i..i + s.len())
        .filter(|r| r.start <= cursor && cursor <= r.end)
        .min_by_key(|r| r.start.abs_diff(cursor).min(r.end.abs_diff(cursor)))
}

/// Group mentions in a message text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Broad {
    pub all: bool,
    pub here: bool,
}

/// `@all` / `@here` outside code (fenced blocks and backtick spans), as
/// whole tokens: not inside a word or an address (`a@all.com`,
/// `@allison`); a trailing `.` or `-` ends the token.
pub fn broad_mentions(text: &str) -> Broad {
    let mut b = Broad::default();
    let mut fenced = false;
    for line in text.split('\n') {
        let fences = line.matches("```").count();
        if fenced || fences > 0 {
            if fences % 2 == 1 {
                fenced = !fenced;
            }
            continue;
        }
        scan_broad(line.as_bytes(), &mut b);
    }
    b
}

fn scan_broad(line: &[u8], b: &mut Broad) {
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let joiner = |c: u8| matches!(c, b'.' | b'-');
    let mut code = false;
    for (i, &c) in line.iter().enumerate() {
        if c == b'`' {
            code = !code;
            continue;
        }
        if code || c != b'@' || (i > 0 && (word(line[i - 1]) || joiner(line[i - 1]))) {
            continue;
        }
        let rest = &line[i + 1..];
        for (tok, all) in [(&b"all"[..], true), (&b"here"[..], false)] {
            if !rest.starts_with(tok) {
                continue;
            }
            let ends = match (rest.get(tok.len()), rest.get(tok.len() + 1)) {
                (None, _) => true,
                (Some(&n), _) if word(n) => false,
                (Some(&n), Some(&m)) if joiner(n) => !(word(m) || joiner(m)),
                _ => true,
            };
            if ends {
                if all {
                    b.all = true;
                } else {
                    b.here = true;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn word_selection_is_found_around_the_cursor() {
        assert_eq!(selection_around("hello world", "world", 9), Some(6..11));
        assert_eq!(selection_around("ab ab", "ab", 4), Some(3..5));
        assert_eq!(selection_around("ab ab", "ab", 1), Some(0..2));
        assert_eq!(selection_around("hello", "x", 2), None);
    }

    #[test]
    fn inline_format_wraps_and_toggles() {
        let e = apply_format("hello world", 6..11, Format::Bold);
        assert_eq!(e.text, "hello *world*");
        assert_eq!(&e.text[e.selection.clone()], "world");
        // Applying again unwraps.
        let e2 = apply_format(&e.text, e.selection.clone(), Format::Bold);
        assert_eq!(e2.text, "hello world");
        assert_eq!(e2.selection, 6..11);
        // Selection including the markers unwraps too.
        let e3 = apply_format("a ~b~", 2..5, Format::Strike);
        assert_eq!(e3.text, "a b");
    }

    #[test]
    fn inline_format_without_selection_places_cursor_inside() {
        let e = apply_format("x ", 2..2, Format::Code);
        assert_eq!(e.text, "x ``");
        assert_eq!(e.selection, 3..3);
        let e = apply_format("", 0..0, Format::Italic);
        assert_eq!(e.text, "__");
        assert_eq!(e.selection, 1..1);
    }

    #[test]
    fn link_selects_the_url() {
        let e = apply_format("see docs", 4..8, Format::Link);
        assert_eq!(e.text, "see [docs](https://)");
        assert_eq!(&e.text[e.selection.clone()], "https://");
    }

    #[test]
    fn code_block_on_own_lines() {
        let e = apply_format("run ls now", 4..6, Format::CodeBlock);
        assert_eq!(e.text, "run \n```\nls\n```\n now");
        assert_eq!(&e.text[e.selection.clone()], "ls");
        let e = apply_format("", 0..0, Format::CodeBlock);
        assert_eq!(e.text, "```\n\n```");
        assert_eq!(e.selection, 4..4);
    }

    #[test]
    fn quote_prefixes_lines_and_toggles() {
        let e = apply_format("one\ntwo\nthree", 1..5, Format::Quote);
        assert_eq!(e.text, "> one\n> two\nthree");
        let e = apply_format(&e.text, 2..8, Format::Quote);
        assert_eq!(e.text, "one\ntwo\nthree");
        let e = apply_format("", 0..0, Format::Quote);
        assert_eq!(e.text, "> ");
        assert_eq!(e.selection, 2..2);
    }

    #[test]
    fn insert_word_spacing() {
        assert_eq!(insert_word("hi", 2..2, "@bob").text, "hi @bob ");
        assert_eq!(insert_word("hi ", 3..3, "@bob").text, "hi @bob ");
        assert_eq!(insert_word("", 0..0, "@bob").text, "@bob ");
        let e = insert_word("ab", 1..1, ":x:");
        assert_eq!(e.text, "a :x: b");
        assert_eq!(e.selection, 6..6);
    }

    #[test]
    fn broad_mention_tokens() {
        let b = |t: &str| {
            let r = broad_mentions(t);
            (r.all, r.here)
        };
        assert_eq!(b("@all"), (true, false));
        assert_eq!(b("hi @here!"), (false, true));
        assert_eq!(b("(@all)"), (true, false));
        assert_eq!(b("Hello @all."), (true, false));
        assert_eq!(b("@all, @here"), (true, true));
        assert_eq!(b("@allison"), (false, false));
        assert_eq!(b("@all.team"), (false, false));
        assert_eq!(b("a@all.com"), (false, false));
        assert_eq!(b("x.@all"), (false, false));
        assert_eq!(b("`@all`"), (false, false));
        assert_eq!(b("see `code` and @here"), (false, true));
        assert_eq!(b("```\n@all\n```\nok"), (false, false));
        assert_eq!(b("```\n@all\n```\n@here"), (false, true));
        assert_eq!(b("@ALL"), (false, false));
        assert_eq!(b("café @here"), (false, true));
    }
}
