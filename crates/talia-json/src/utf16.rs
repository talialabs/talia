//! JavaScript strings are sequences of UTF-16 code units and may hold a
//! surrogate that is not half of a pair. A Rust `str` cannot.
//!
//! Such lone surrogates reach the wire: `JSON.parse` accepts `"\ud800"`,
//! `String.prototype.slice` cuts a pair in half, and `JSON.stringify` writes
//! what is left as the same escape. talia holds the lone surrogate U+D800 + n
//! as the code point U+10F800 + n, the last 2,048 code points of plane 16
//! (private use). This module reads and writes that form, and so do
//! [`crate::parse`] and the writer.
//!
//! The cost: a real character in U+10F800..=U+10FFFF, which no script or
//! common icon font uses, is treated as a lone surrogate.
//!
//! Where Node turns a string into UTF-8 bytes (a file, a pipe, a SQLite text
//! column, a hash) each lone surrogate becomes U+FFFD: [`to_well_formed`].

use std::borrow::Cow;

/// The code point that stands for the lone surrogate U+D800.
const BASE: u32 = 0x10_F800;

/// The surrogate that `ch` stands for, if it stands for one.
#[must_use]
pub fn lone_surrogate(ch: char) -> Option<u16> {
    let offset = u32::from(ch).checked_sub(BASE)?;
    u16::try_from(0xD800 + offset).ok()
}

/// The `char` that holds a lone surrogate. `None` when `unit` is not a
/// surrogate.
#[must_use]
pub fn char_for_lone_surrogate(unit: u16) -> Option<char> {
    if !(0xD800..=0xDFFF).contains(&unit) {
        return None;
    }
    char::from_u32(BASE + u32::from(unit - 0xD800))
}

/// The UTF-16 code units JavaScript sees in `text`.
pub fn utf16_units(text: &str) -> impl Iterator<Item = u16> + '_ {
    text.chars().flat_map(|ch| {
        let mut units = [0u16; 2];
        let len = match lone_surrogate(ch) {
            Some(unit) => {
                units[0] = unit;
                1
            }
            None => ch.encode_utf16(&mut units).len(),
        };
        units.into_iter().take(len)
    })
}

/// The string of these code units, lone surrogates included.
#[must_use]
pub fn string_from_utf16(units: &[u16]) -> String {
    char::decode_utf16(units.iter().copied())
        .map(|unit| match unit {
            Ok(ch) => ch,
            // Every unpaired surrogate has a stand-in.
            Err(error) => char_for_lone_surrogate(error.unpaired_surrogate())
                .unwrap_or(char::REPLACEMENT_CHARACTER),
        })
        .collect()
}

/// Whether `text` may hold a stand-in: all of them start with the bytes F4 8F.
fn may_hold_surrogate(text: &str) -> bool {
    text.as_bytes().contains(&0xF4)
}

/// The text as Node encodes it to UTF-8: each lone surrogate becomes U+FFFD,
/// and two that form a pair (two halves concatenated again) become their
/// character.
#[must_use]
pub fn to_well_formed(text: &str) -> Cow<'_, str> {
    if !may_hold_surrogate(text) || !text.chars().any(|ch| lone_surrogate(ch).is_some()) {
        return Cow::Borrowed(text);
    }
    let units: Vec<u16> = utf16_units(text).collect();
    Cow::Owned(String::from_utf16_lossy(&units))
}
