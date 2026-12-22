//! Texts that must not become too long (`cutGraphemes`, `WorktreeSetupTracker.ts`).

use std::sync::LazyLock;

use regex::Regex;
use talia_prims::js::utf16_len;
use unicode_segmentation::UnicodeSegmentation as _;

const MAX_GRAPHEME: usize = 32;

fn starts_with_mark(text: &str) -> bool {
    static MARK: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^\p{M}").ok());
    let first = text.char_indices().nth(1).map_or(text.len(), |(at, _)| at);
    let mark = MARK.as_ref();
    mark.is_some_and(|mark| mark.is_match(&text[..first]))
}

/// At most `limit` UTF-16 units, without cutting what looks like one letter.
/// One that is very long is cut anyway.
pub(crate) fn cut_graphemes(text: &str, limit: usize) -> &str {
    if utf16_len(text) <= limit {
        return text;
    }
    let mut units = 0;
    let mut hard = 0;
    let mut probe = text.len();
    for (at, c) in text.char_indices() {
        if units <= limit {
            hard = at;
        }
        if units >= limit + MAX_GRAPHEME {
            probe = at;
            break;
        }
        units += c.len_utf16();
    }
    let probe = &text[..probe];
    let (mut end, mut cut, mut cut_units) = (0, 0, 0);
    units = 0;
    for grapheme in probe.graphemes(true) {
        units += utf16_len(grapheme);
        end += grapheme.len();
        if units > limit {
            break;
        }
        if !starts_with_mark(&probe[end..]) {
            (cut, cut_units) = (end, units);
        }
    }
    match limit - cut_units > MAX_GRAPHEME {
        true => &text[..hard],
        false => &text[..cut],
    }
}

/// Cuts to `limit` units, the last of them an ellipsis.
pub(crate) fn clamp(text: &str, limit: usize) -> String {
    if utf16_len(text) <= limit {
        return text.to_owned();
    }
    format!("{}…", cut_graphemes(text, limit - 1))
}

#[cfg(test)]
mod tests {
    use super::clamp;

    #[test]
    fn a_long_text_ends_with_an_ellipsis() {
        assert_eq!(clamp("abcd", 4), "abcd");
        assert_eq!(clamp("abcde", 4), "abc…");
        assert_eq!(clamp("ab😀de", 4), "ab…");
    }
}
