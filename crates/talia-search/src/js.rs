//! Upstream's search runs on JavaScript strings: offsets count UTF-16 units,
//! `text[i]` is one unit and a lone surrogate is in no character class. The
//! ports work on `[u16]` so that every offset means what it means upstream.

use icu_normalizer::{ComposingNormalizerBorrowed, DecomposingNormalizerBorrowed};
use icu_properties::CodePointMapData;
use icu_properties::props::{GeneralCategory, GeneralCategoryGroup};

pub(crate) fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

pub(crate) fn string(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

/// `String.prototype.length`.
pub(crate) fn len(text: &str) -> usize {
    talia_prims::js::utf16_len(text)
}

pub(crate) fn is_high_surrogate(unit: u16) -> bool {
    (0xd800..0xdc00).contains(&unit)
}

pub(crate) fn is_low_surrogate(unit: u16) -> bool {
    (0xdc00..0xe000).contains(&unit)
}

/// `codePointAt(index)`: the pair that starts here, or the unit itself.
pub(crate) fn code_point_at(text: &[u16], index: usize) -> Option<u32> {
    let first = *text.get(index)?;
    if is_high_surrogate(first)
        && let Some(&second) = text.get(index + 1)
        && is_low_surrogate(second)
    {
        let high = u32::from(first) - 0xd800;
        return Some(0x10000 + (high << 10) + (u32::from(second) - 0xdc00));
    }
    Some(u32::from(first))
}

/// How far the next whole character is from `index`.
pub(crate) fn step(text: &[u16], index: usize) -> usize {
    if code_point_at(text, index).is_some_and(|code| code > 0xffff) {
        2
    } else {
        1
    }
}

/// `text[index]`, as the code point a class test sees.
pub(crate) fn unit(text: &[u16], index: usize) -> Option<u32> {
    text.get(index).map(|&unit| u32::from(unit))
}

/// `text[index - back]`, which may be before the start.
pub(crate) fn unit_before(text: &[u16], index: usize, back: usize) -> Option<u32> {
    index.checked_sub(back).and_then(|at| unit(text, at))
}

pub(crate) fn category(code: u32) -> GeneralCategory {
    CodePointMapData::<GeneralCategory>::new().get32(code)
}

fn in_group(code: u32, group: GeneralCategoryGroup) -> bool {
    group.contains(category(code))
}

/// `[\p{L}\p{N}]`.
pub(crate) fn is_alnum(code: u32) -> bool {
    match u8::try_from(code) {
        Ok(byte) if byte.is_ascii() => byte.is_ascii_alphanumeric(),
        _ => {
            in_group(code, GeneralCategoryGroup::Letter)
                || in_group(code, GeneralCategoryGroup::Number)
        }
    }
}

pub(crate) fn is_alnum_at(text: &[u16], index: usize) -> bool {
    unit(text, index).is_some_and(is_alnum)
}

pub(crate) fn is_letter(code: u32) -> bool {
    in_group(code, GeneralCategoryGroup::Letter)
}

/// `\p{N}`.
pub(crate) fn is_number(code: u32) -> bool {
    in_group(code, GeneralCategoryGroup::Number)
}

pub(crate) fn is_lowercase(code: u32) -> bool {
    category(code) == GeneralCategory::LowercaseLetter
}

pub(crate) fn is_uppercase(code: u32) -> bool {
    category(code) == GeneralCategory::UppercaseLetter
}

/// `\p{So}`.
pub(crate) fn is_symbol(code: u32) -> bool {
    category(code) == GeneralCategory::OtherSymbol
}

/// `\p{M}`.
pub(crate) fn is_mark(code: u32) -> bool {
    in_group(code, GeneralCategoryGroup::Mark)
}

/// JavaScript's `\s`.
pub(crate) fn is_space(code: u32) -> bool {
    char::from_u32(code).is_some_and(talia_prims::js::is_js_whitespace)
}

pub(crate) fn is_space_unit(unit: u16) -> bool {
    is_space(u32::from(unit))
}

pub(crate) fn nfc(text: &str) -> String {
    ComposingNormalizerBorrowed::new_nfc()
        .normalize(text)
        .into_owned()
}

pub(crate) fn nfd(text: &str) -> String {
    DecomposingNormalizerBorrowed::new_nfd()
        .normalize(text)
        .into_owned()
}

pub(crate) fn nfkd(text: &str) -> String {
    DecomposingNormalizerBorrowed::new_nfkd()
        .normalize(text)
        .into_owned()
}

/// Whether a letter and the mark after it compose into one unit.
pub(crate) fn composes(letter: u16, mark: u16) -> bool {
    String::from_utf16(&[letter, mark]).is_ok_and(|pair| len(&nfc(&pair)) == 1)
}

/// `toLowerCase`. Lone surrogates stay as they are.
pub(crate) fn lower(text: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(text.len());
    let mut run = String::new();
    for decoded in char::decode_utf16(text.iter().copied()) {
        match decoded {
            Ok(c) => run.push(c),
            Err(lone) => {
                out.extend(talia_prims::js::to_lower_case(&run).encode_utf16());
                run.clear();
                out.push(lone.unpaired_surrogate());
            }
        }
    }
    out.extend(talia_prims::js::to_lower_case(&run).encode_utf16());
    out
}

/// `indexOf(needle, from)`.
pub(crate) fn find(text: &[u16], needle: &[u16], from: usize) -> Option<usize> {
    let Some(&first) = needle.first() else {
        return Some(from.min(text.len()));
    };
    let last = text.len().checked_sub(needle.len())?;
    (from..=last).find(|&at| text[at] == first && text[at..].starts_with(needle))
}

/// `text.split(/\s+/)` without the empty parts.
pub(crate) fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(talia_prims::js::is_js_whitespace)
        .filter(|word| !word.is_empty())
}
