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

/// `Number(value)` of a string.
pub(crate) fn number(value: &str) -> f64 {
    let value = trim(value);
    if value.is_empty() {
        return 0.0;
    }
    let radix = match value.get(..2) {
        Some("0x" | "0X") => Some(16),
        Some("0o" | "0O") => Some(8),
        Some("0b" | "0B") => Some(2),
        _ => None,
    };
    if let Some(radix) = radix {
        let digits = &value[2..];
        return if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
            f64::NAN
        } else {
            digits.chars().fold(0.0, |sum, c| {
                sum * f64::from(radix) + f64::from(c.to_digit(radix).unwrap_or(0))
            })
        };
    }
    match value {
        "Infinity" | "+Infinity" => f64::INFINITY,
        "-Infinity" => f64::NEG_INFINITY,
        _ if value
            .bytes()
            .all(|b| b.is_ascii_digit() || b"+-.eE".contains(&b)) =>
        {
            value.parse().unwrap_or(f64::NAN)
        }
        _ => f64::NAN,
    }
}

/// The array index a string names once it is a number.
pub(crate) fn index(value: &str) -> Option<usize> {
    let number = number(value);
    // Whole, not negative and below 2^32.
    (number.fract() == 0.0 && (0.0..4_294_967_295.0).contains(&number)).then_some(number as usize)
}
