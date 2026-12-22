//! The one line of a message a result shows (`ThreadSearch.ts`,
//! `buildSearchSnippet`).

use std::collections::BTreeSet;
use std::sync::LazyLock;

use regress::Regex;
use unicode_segmentation::UnicodeSegmentation;

use crate::js;

/// Up to this many UTF-16 units.
const LENGTH: usize = 240;
/// Result rows show one line, so the match must sit near the start.
const LEAD: usize = 24;

fn is_simple_grapheme(unit: u16) -> bool {
    matches!(unit, 0..=0x7f | 0x30a0..=0x30ff | 0x4e00..=0x9fff)
}

/// ASCII, the Katakana block and basic Han break between one another, except
/// for CRLF.
fn simple_around(text: &[u16], index: usize) -> bool {
    let simple = |at: usize| text.get(at).copied().is_some_and(is_simple_grapheme);
    index.checked_sub(1).is_some_and(simple) && simple(index)
}

/// `segmenter.segment(text).containing(index)`: where the grapheme starts and
/// ends.
fn grapheme_containing(text: &[u16], index: usize) -> Option<(usize, usize)> {
    let text = js::string(text);
    let mut start = 0;
    for grapheme in text.graphemes(true) {
        let end = start + js::len(grapheme);
        if index < end {
            return Some((start, end));
        }
        start = end;
    }
    None
}

/// Marks, joiners, presentation selectors and skin tones draw on the character
/// before them.
fn is_attached(text: &[u16], at: usize) -> bool {
    let pair = &text[at..text.len().min(at + 2)];
    js::code_point_at(pair, 0)
        .is_some_and(|code| js::is_mark(code) || matches!(code, 0x1f3fb..=0x1f3ff | 0x200d))
}

#[derive(Clone, Copy)]
enum Mark {
    /// A run of backticks, by its length.
    Code(usize),
    /// `**`.
    Bold,
    /// A blank line, by its length.
    Paragraph(usize),
}

impl Mark {
    fn len(self) -> usize {
        match self {
            Mark::Code(n) | Mark::Paragraph(n) => n,
            Mark::Bold => 2,
        }
    }
}

/// `` /`+|\*\*|\n[^\S\n]*\n/g ``.
fn marks(text: &[u16]) -> Vec<(usize, Mark)> {
    let backtick = u16::from(b'`');
    let star = u16::from(b'*');
    let newline = u16::from(b'\n');
    let mut found = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let mark = if text[at] == backtick {
            Some(Mark::Code(
                text[at..].iter().take_while(|&&u| u == backtick).count(),
            ))
        } else if text[at] == star && text.get(at + 1) == Some(&star) {
            Some(Mark::Bold)
        } else if text[at] == newline {
            let blank = text[at + 1..]
                .iter()
                .take_while(|&&u| u != newline && js::is_space_unit(u))
                .count();
            (text.get(at + 1 + blank) == Some(&newline)).then_some(Mark::Paragraph(blank + 2))
        } else {
            None
        };
        match mark {
            Some(mark) => {
                found.push((at, mark));
                at += mark.len();
            }
            None => at += 1,
        }
    }
    found
}

fn last_index_of(text: &[u16], needle: &[u16], from: usize) -> Option<usize> {
    let last = text.len().checked_sub(needle.len())?.min(from);
    (0..=last).rev().find(|&at| text[at..].starts_with(needle))
}

/// `(?:^|\n) {0,3}$` on the four units before a fence.
fn starts_line(before: &[u16]) -> bool {
    let spaces = before.iter().rev().take_while(|&&u| u == 0x20).count();
    spaces <= 3
        && before
            .len()
            .checked_sub(spaces + 1)
            .is_none_or(|at| before[at] == u16::from(b'\n'))
}

/// `text` from `start` to `end` without the bold and code marks a thread
/// hides. Marks pair over the whole paragraphs around the range.
fn without_marks(text: &[u16], start: usize, end: usize) -> Vec<u16> {
    let excerpt = &text[start..end];
    if !excerpt
        .iter()
        .any(|&u| u == u16::from(b'*') || u == u16::from(b'`'))
    {
        return excerpt.to_vec();
    }
    let breaks = [js::units("\n\n"), js::units("\n\r\n")];
    let from = breaks
        .iter()
        .filter_map(|blank| last_index_of(text, blank, start))
        .max()
        .unwrap_or(0);
    let to = breaks
        .iter()
        .filter_map(|blank| js::find(text, blank, end.saturating_sub(1)))
        .min()
        .map_or(text.len(), |at| at.min(text.len()))
        .max(end);
    let context = &text[from..to];
    let marks = marks(context);

    let mut closers = vec![None; marks.len()];
    let mut later = std::collections::HashMap::new();
    for (index, &(_, mark)) in marks.iter().enumerate().rev() {
        match mark {
            Mark::Paragraph(_) => later.clear(),
            Mark::Code(run) => {
                closers[index] = later.insert(run, index);
            }
            Mark::Bold => {}
        }
    }
    let visible = |at: Option<usize>| {
        at.and_then(|at| context.get(at))
            .is_some_and(|&u| !js::is_space_unit(u))
    };
    let mut hidden = BTreeSet::new();
    let mut opener = None;
    let mut index = 0;
    while index < marks.len() {
        let (at, mark) = marks[index];
        match mark {
            Mark::Paragraph(_) => opener = None,
            Mark::Code(run) => {
                if let Some(closer) = closers[index] {
                    hidden.insert(index);
                    hidden.insert(closer);
                    index = closer;
                } else if run >= 3 && starts_line(&context[at.saturating_sub(4)..at]) {
                    // A fence may run to the end of a block.
                    hidden.insert(index);
                }
            }
            Mark::Bold => match opener {
                Some(open) if visible(at.checked_sub(1)) => {
                    hidden.insert(open);
                    hidden.insert(index);
                    opener = None;
                }
                _ if visible(Some(at + 2)) => opener = Some(index),
                _ => {}
            },
        }
        index += 1;
    }

    let last = end - from;
    let mut cursor = start - from;
    let mut shown = Vec::new();
    for index in hidden {
        let (at, mark) = marks[index];
        if at >= last {
            break;
        }
        if at + mark.len() <= cursor {
            continue;
        }
        shown.extend_from_slice(&context[cursor..cursor.max(at)]);
        cursor = at + mark.len();
    }
    if cursor < last {
        shown.extend_from_slice(&context[cursor..last]);
    }
    shown
}

/// `.replace(/\s+/g, " ").trim()`.
fn collapse(text: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(text.len());
    let mut space = false;
    for &unit in text {
        if js::is_space_unit(unit) {
            space = true;
        } else {
            if space && !out.is_empty() {
                out.push(0x20);
            }
            space = false;
            out.push(unit);
        }
    }
    out
}

/// Up to 240 units starting a few words before the match at `match_start`,
/// whitespace collapsed, with ellipses where the text was cut.
pub(crate) fn snippet(text: &[u16], match_start: usize) -> String {
    let match_start = match_start.min(text.len());
    let mut start = match_start.saturating_sub(LEAD);
    if start > 0
        && let Some(space) = text[start..match_start]
            .iter()
            .position(|&u| js::is_space_unit(u))
    {
        start += space + 1;
    }
    // Cut between characters, not inside a surrogate pair or before a mark.
    while start < match_start && (js::is_low_surrogate(text[start]) || is_attached(text, start)) {
        start += 1;
    }
    if start > 0 && start < text.len() && !simple_around(text, start) {
        // Start at a pair that resets flag pairing.
        let mut segment_start = start;
        while segment_start > 0 && !simple_around(text, segment_start) {
            segment_start -= 1;
        }
        let segment_end = text.len().min(start + LENGTH * 2);
        if let Some((at, end)) =
            grapheme_containing(&text[segment_start..segment_end], start - segment_start)
            && at < start - segment_start
        {
            let (grapheme_start, after) = (segment_start + at, segment_start + end);
            if after <= match_start {
                start = after;
            } else if match_start - grapheme_start <= LEAD {
                start = grapheme_start;
            }
        }
    }
    // Collapsing whitespace shortens the text, so read more of it.
    let mut raw_end = text.len().min(start + LENGTH * 2);
    if raw_end < text.len() {
        if text[raw_end - 1] == u16::from(b'\r') && text[raw_end] == u16::from(b'\n') {
            raw_end += 1;
        } else if !simple_around(text, raw_end) {
            let window = &text[start..text.len().min(raw_end + LENGTH)];
            if let Some((_, end)) = grapheme_containing(window, raw_end - start - 1) {
                raw_end = start + end;
            }
        }
    }
    let shown = collapse(&without_marks(text, start, raw_end));
    // Stop between grapheme clusters.
    let mut end = shown.len().min(LENGTH - 2);
    if end < shown.len() && !simple_around(&shown, end) {
        end = grapheme_containing(&shown, end).map_or(end, |(at, _)| at);
    }
    let cut = end < shown.len() || raw_end < text.len();
    format!(
        "{}{}{}",
        if start > 0 { "…" } else { "" },
        js::string(&shown[..end]),
        if cut { "…" } else { "" }
    )
}

static WEBHOOK_URL_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::with_flags(
        r#"(\/(?:v1\\*\/hooks\\*\/[0-9a-f]{16}|api\\*\/hooks)\\*\/[^/\s"'\\]+\\*\/)(?:[A-Za-z0-9_-]|%[\da-fA-F]{2})+"#,
        "g",
    )
    .expect("the pattern is written here")
});

/// A webhook URL with its last segment withheld (`withoutWebhookUrlToken`).
pub(crate) fn without_webhook_token(text: &str) -> std::borrow::Cow<'_, str> {
    // Upstream's gate: escaped slashes alone are not looked at.
    if !text.contains("/hooks/") {
        return text.into();
    }
    WEBHOOK_URL_TOKEN.replace_all(text, "$1[withheld]").into()
}
