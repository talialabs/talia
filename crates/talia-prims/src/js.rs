//! The JavaScript string operations upstream's results depend on.
//!
//! Strings are held as `talia_json::utf16` says: a lone surrogate, which
//! [`slice`] leaves when it cuts a pair, is a stand-in character.

use std::borrow::Cow;

use talia_json::utf16::{lone_surrogate, string_from_utf16, utf16_units};

/// What `trim` removes and `\s` matches: white space and line terminators.
/// Unlike [`char::is_whitespace`] it has U+FEFF and not U+0085.
#[must_use]
pub fn is_js_whitespace(ch: char) -> bool {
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

#[must_use]
pub fn trim(text: &str) -> &str {
    text.trim_matches(is_js_whitespace)
}

#[must_use]
pub fn trim_start(text: &str) -> &str {
    text.trim_start_matches(is_js_whitespace)
}

#[must_use]
pub fn trim_end(text: &str) -> &str {
    text.trim_end_matches(is_js_whitespace)
}

/// `text.length`.
#[must_use]
pub fn utf16_len(text: &str) -> usize {
    if text.is_ascii() {
        text.len()
    } else {
        utf16_units(text).count()
    }
}

/// Where `text.slice` starts or ends for an argument that may be negative.
fn position(at: i64, length: usize) -> usize {
    let distance = usize::try_from(at.unsigned_abs()).unwrap_or(usize::MAX);
    if at < 0 {
        length.saturating_sub(distance)
    } else {
        distance.min(length)
    }
}

/// `text.slice(start, end)`, in UTF-16 code units.
#[must_use]
pub fn slice(text: &str, start: i64, end: Option<i64>) -> Cow<'_, str> {
    let length = utf16_len(text);
    let start = position(start, length);
    let end = end.map_or(length, |end| position(end, length)).max(start);
    if text.is_ascii() {
        return Cow::Borrowed(&text[start..end]);
    }
    let units: Vec<u16> = utf16_units(text).take(end).skip(start).collect();
    Cow::Owned(string_from_utf16(&units))
}

/// Letters whose case pairs are from a Unicode newer than V8's (17), which
/// the pinned Rust already knows.
fn newer_than_v8(ch: char) -> bool {
    matches!(
        ch,
        '\u{277}' | '\u{27c}' | '\u{a7dd}' | '\u{a7e2}' | '\u{ab4b}' | '\u{ab4c}'
            | '\u{ab6c}' | '\u{ab6d}' | '\u{1df40}' | '\u{1df41}' | '\u{1df48}'..='\u{1df4b}'
            | '\u{1df4d}' | '\u{1df4e}' | '\u{1df51}' | '\u{1df52}' | '\u{1df68}'..='\u{1df6f}'
            | '\u{1df72}'..='\u{1df7f}' | '\u{1df95}'
    )
}

fn map_case(text: &str, map: fn(&str) -> String) -> String {
    if text.is_ascii() || !text.contains(newer_than_v8) {
        return map(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(newer_than_v8) {
        out.push_str(&map(&rest[..at]));
        let mut after = rest[at..].chars();
        out.extend(after.next());
        rest = after.as_str();
    }
    out.push_str(&map(rest));
    out
}

/// `toLowerCase()`, and `toLocaleLowerCase()` in an English locale.
#[must_use]
pub fn to_lower_case(text: &str) -> String {
    map_case(text, str::to_lowercase)
}

/// `toUpperCase()`.
#[must_use]
pub fn to_upper_case(text: &str) -> String {
    map_case(text, str::to_uppercase)
}

/// The `URIError` of a string that cannot be encoded or decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum UriError {
    /// A lone surrogate cannot be encoded.
    #[error("URI malformed")]
    Encode,
    #[error("URI malformed")]
    Decode,
}

fn encode(text: &str, keep: &[u8]) -> Result<String, UriError> {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    // Two stand-ins that form a pair are the character they stand for.
    let text = if text.chars().any(|ch| lone_surrogate(ch).is_some()) {
        let units: Vec<u16> = utf16_units(text).collect();
        Cow::Owned(String::from_utf16(&units).map_err(|_| UriError::Encode)?)
    } else {
        Cow::Borrowed(text)
    };
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) || keep.contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 0xf)]));
        }
    }
    Ok(out)
}

/// `encodeURIComponent`.
///
/// # Errors
///
/// When `text` holds a lone surrogate.
pub fn encode_uri_component(text: &str) -> Result<String, UriError> {
    encode(text, b"")
}

/// `encodeURI`.
///
/// # Errors
///
/// As [`encode_uri_component`].
pub fn encode_uri(text: &str) -> Result<String, UriError> {
    encode(text, b";/?:@&=+$,#")
}

fn hex_byte(bytes: &[u8], at: usize) -> Result<u8, UriError> {
    let digit = |offset: usize| {
        bytes
            .get(at + offset)
            .and_then(|&byte| char::from(byte).to_digit(16))
            .ok_or(UriError::Decode)
    };
    if bytes.get(at) != Some(&b'%') {
        return Err(UriError::Decode);
    }
    u8::try_from(digit(1)? * 16 + digit(2)?).map_err(|_| UriError::Decode)
}

/// `decodeURIComponent`.
///
/// # Errors
///
/// On a `%` without two hex digits, or escapes that are not UTF-8.
pub fn decode_uri_component(text: &str) -> Result<String, UriError> {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let (mut copied, mut at) = (0, 0);
    while let Some(found) = bytes[at..].iter().position(|&byte| byte == b'%') {
        at += found;
        out.push_str(&text[copied..at]);
        let first = hex_byte(bytes, at)?;
        let length = match first.leading_ones() {
            0 => 1,
            ones @ 2..=4 => ones as usize,
            _ => return Err(UriError::Decode),
        };
        let mut sequence = [first, 0, 0, 0];
        for (index, slot) in sequence.iter_mut().enumerate().take(length).skip(1) {
            *slot = hex_byte(bytes, at + 3 * index)?;
        }
        let decoded = std::str::from_utf8(&sequence[..length]).map_err(|_| UriError::Decode)?;
        out.push_str(decoded);
        at += 3 * length;
        copied = at;
    }
    out.push_str(&text[copied..]);
    Ok(out)
}
