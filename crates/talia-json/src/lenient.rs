//! Upstream's `fromLenientJson` (`packages/shared/src/schemaJson.ts`): JSON
//! with comments and trailing commas, as settings and project files are read.

use serde_json::Value;

use crate::parse::{SyntaxError, parse};

/// JavaScript's `\s`.
fn is_space(ch: char) -> bool {
    matches!(
        ch,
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

/// The length of the string literal that starts `text`, if it is closed.
fn string_literal(text: &str) -> Option<usize> {
    let mut chars = text.char_indices().skip(1);
    while let Some((at, ch)) = chars.next() {
        match ch {
            '"' => return Some(at + 1),
            '\\' => {
                // The expression's `.` matches no line terminator.
                let (_, escaped) = chars.next()?;
                if matches!(escaped, '\n' | '\r' | '\u{2028}' | '\u{2029}') {
                    return None;
                }
            }
            _ => {}
        }
    }
    None
}

/// Copies `text`, offering each position outside a string literal to
/// `replace`, which returns how much it consumed after writing what stands for
/// it.
fn rewrite(text: &str, replace: impl Fn(&str, &mut String) -> Option<usize>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(ch) = rest.chars().next() {
        let taken = if ch == '"' {
            string_literal(rest).inspect(|&length| out.push_str(&rest[..length]))
        } else {
            replace(rest, &mut out)
        };
        let length = taken.unwrap_or_else(|| {
            out.push(ch);
            ch.len_utf8()
        });
        rest = &rest[length..];
    }
    out
}

fn comment(rest: &str, out: &mut String) -> Option<usize> {
    let length = if rest.starts_with("//") {
        rest.find(['\r', '\n']).unwrap_or(rest.len())
    } else if rest.starts_with("/*") {
        rest.get(2..)?.find("*/")? + 4
    } else {
        return None;
    };
    out.push(' ');
    Some(length)
}

fn comma(rest: &str, out: &mut String) -> Option<usize> {
    let after = rest.get(1..)?.trim_start_matches(is_space);
    let next = rest.len() - after.len();
    match rest.as_bytes()[0] {
        // A comma right after an opener trails nothing: it is left for
        // `JSON.parse` to reject.
        b'[' | b'{' if after.starts_with(',') => {
            out.push_str(&rest[..=next]);
            Some(next + 1)
        }
        b',' if after.starts_with(['}', ']']) => {
            out.push_str(&rest[1..=next]);
            Some(next + 1)
        }
        _ => None,
    }
}

/// `text` without a byte order mark, comments and trailing commas.
#[must_use]
pub fn strip_lenient(text: &str) -> String {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    rewrite(&rewrite(text, comment), comma)
}

/// `JSON.parse` of [`strip_lenient`]'s text.
///
/// # Errors
///
/// As [`parse`].
pub fn parse_lenient(text: &str) -> Result<Value, SyntaxError> {
    parse(&strip_lenient(text))
}
