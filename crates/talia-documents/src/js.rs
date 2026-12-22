//! JavaScript's strings: lengths in UTF-16 units, its white space and its
//! regular-expression classes.

use regex::Regex;

/// `String.prototype.length`.
pub(crate) fn len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

/// The longest start of `text` that is at most `units` long. A character
/// that would be cut in half is left out.
pub(crate) fn head(text: &str, units: usize) -> &str {
    let mut used = 0;
    for (at, c) in text.char_indices() {
        used += c.len_utf16();
        if used > units {
            return &text[..at];
        }
    }
    text
}

/// `\s`, which is also what `trim` removes.
pub(crate) fn space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

pub(crate) fn trim(text: &str) -> &str {
    text.trim_matches(space)
}

pub(crate) fn trim_start(text: &str) -> &str {
    text.trim_start_matches(space)
}

pub(crate) fn trim_end(text: &str) -> &str {
    text.trim_end_matches(space)
}

pub(crate) fn blank(text: &str) -> bool {
    trim(text).is_empty()
}

/// `\s+` replaced by `with`.
pub(crate) fn collapse(text: &str, with: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_space = false;
    for c in text.chars() {
        if space(c) {
            if !in_space {
                out.push_str(with);
            }
            in_space = true;
        } else {
            out.push(c);
            in_space = false;
        }
    }
    out
}

/// A pattern written here, so one that does not compile is a programming
/// error that the tests find.
#[allow(clippy::unwrap_used)]
pub(crate) fn pattern(source: &str) -> Regex {
    Regex::new(source).unwrap()
}

macro_rules! re {
    ($source:expr) => {{
        static PATTERN: std::sync::LazyLock<regex::Regex> =
            std::sync::LazyLock::new(|| $crate::js::pattern($source));
        &*PATTERN
    }};
}
pub(crate) use re;

/// Whether the class `pattern` matches the character.
pub(crate) fn is(pattern: &Regex, c: char) -> bool {
    pattern.is_match(c.encode_utf8(&mut [0; 4]))
}
