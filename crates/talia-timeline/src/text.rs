//! String cuts as upstream's JavaScript makes them: lengths count UTF-16
//! units, previews end on a grapheme.

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::Regex;
use talia_prims::js::{is_js_whitespace, trim_end, utf16_len};
use unicode_segmentation::UnicodeSegmentation;

/// `^\p{M}`, the start of a mark.
static MARK: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^\p{M}").ok());

/// The first `units` UTF-16 units. A character cut in half becomes U+FFFD, as
/// encoding half a surrogate pair does.
pub fn prefix_units(text: &str, units: usize) -> Cow<'_, str> {
    let mut used = 0;
    for (index, ch) in text.char_indices() {
        if used == units {
            return Cow::Borrowed(&text[..index]);
        }
        if used + ch.len_utf16() > units {
            return Cow::Owned(format!("{}\u{fffd}", &text[..index]));
        }
        used += ch.len_utf16();
    }
    Cow::Borrowed(text)
}

/// `graphemePrefix` (`utils/graphemePrefix.ts`): at most `limit` units, ending
/// between graphemes and not before a mark.
pub fn grapheme_prefix(text: &str, limit: usize) -> String {
    if limit == 0 {
        return String::new();
    }
    if utf16_len(text) <= limit {
        return text.to_owned();
    }
    let head = prefix_units(text, limit + 2);
    // Byte offset and UTF-16 offset of every grapheme that starts by `limit`.
    let mut starts = Vec::new();
    let mut units = 0;
    for (byte, grapheme) in head.grapheme_indices(true) {
        if units > limit {
            break;
        }
        starts.push(byte);
        units += utf16_len(grapheme);
    }
    while let Some(byte) = starts.pop() {
        let marked = MARK
            .as_ref()
            .is_some_and(|mark| mark.is_match(&head[byte..]));
        if byte == 0 || !marked {
            return head[..byte].to_owned();
        }
    }
    String::new()
}

/// Appends characters one UTF-16 unit at a time until there are more than
/// `max`, folding runs of whitespace into a space.
fn gather(chars: impl Iterator<Item = char>, max: usize, stop_at_newline: bool) -> (String, usize) {
    let mut out = String::new();
    let mut units = 0;
    let mut pending_space = false;
    for ch in chars {
        if stop_at_newline && ch == '\n' {
            break;
        }
        if is_js_whitespace(ch) {
            pending_space = units > 0;
            continue;
        }
        if pending_space {
            out.push(' ');
            units += 1;
            pending_space = false;
        }
        // The first half of a pair alone may already be over.
        if ch.len_utf16() == 2 && units + 1 > max {
            out.push('\u{fffd}');
            units += 1;
            break;
        }
        out.push(ch);
        units += ch.len_utf16();
        if units > max {
            break;
        }
    }
    (out, units)
}

fn ellipsised(out: String, units: usize, max: usize) -> String {
    if units <= max {
        return out;
    }
    let prefix = grapheme_prefix(&out, max.saturating_sub(1));
    format!("{}…", trim_end(&prefix))
}

/// `compactSingleLinePreview`.
pub fn single_line_preview(value: &str, max: usize) -> String {
    let (out, units) = gather(value.chars(), max, false);
    ellipsised(out, units, max)
}

/// The first line of `value` after any leading space, as a preview.
pub fn first_line_preview(value: &str, max: usize) -> Option<String> {
    let start = value.find(|ch: char| !is_js_whitespace(ch))?;
    let (out, units) = gather(value[start..].chars(), max, true);
    Some(ellipsised(out, units, max))
}

pub const TRUNCATION_MARKER: &str = "\n… output truncated for transport";

/// `truncateDetail`: at most `max_bytes` of UTF-8, the marker included.
pub fn truncate_detail(value: &str, max_bytes: usize) -> Cow<'_, str> {
    if value.len() <= max_bytes {
        return Cow::Borrowed(value);
    }
    // The marker counts toward the cap, so truncating again changes nothing.
    let budget = max_bytes.saturating_sub(TRUNCATION_MARKER.len());
    let prefix = prefix_units(value, budget);
    let mut end = budget.min(prefix.len());
    while !prefix.is_char_boundary(end) {
        end -= 1;
    }
    Cow::Owned(format!("{}{TRUNCATION_MARKER}", &prefix[..end]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_count_utf16_units() {
        assert_eq!(single_line_preview("  a \n b  ", 10), "a b");
        assert_eq!(single_line_preview("abcdef", 4), "abc…");
        // An emoji is two units and one grapheme.
        assert_eq!(single_line_preview("ab😀cd", 4), "ab…");
        assert_eq!(grapheme_prefix("e\u{301}e\u{301}e", 3), "e\u{301}");
    }

    #[test]
    fn a_cut_string_stays_cut() {
        let long = "é".repeat(100);
        let cut = truncate_detail(&long, 64);
        assert!(cut.len() <= 64 && cut.ends_with(TRUNCATION_MARKER));
        assert_eq!(truncate_detail(&cut, 64), cut);
    }
}
