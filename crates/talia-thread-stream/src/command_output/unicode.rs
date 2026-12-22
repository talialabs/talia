//! What a character takes up on the screen.

use super::tables::{MODIFIER_BASE, VARIATION_SELECTOR, WIDE, ZERO_WIDTH};

fn within(ranges: &[(u32, u32)], c: char) -> bool {
    let code = u32::from(c);
    let past = ranges.partition_point(|&(from, _)| from <= code);
    past > 0 && code <= ranges[past - 1].1
}

/// Columns: 0 for a mark or an ignorable, 2 for a wide character.
pub(super) fn char_width(c: char) -> usize {
    if c.is_ascii() {
        1
    } else if within(ZERO_WIDTH, c) {
        0
    } else if within(WIDE, c) {
        2
    } else {
        1
    }
}

pub(super) fn text_width(text: &str) -> usize {
    if text.is_ascii() {
        text.len()
    } else {
        text.chars().map(char_width).sum()
    }
}

/// The length in UTF-16 code units, which is what upstream's bounds count.
pub(super) fn units(text: &str) -> usize {
    if text.is_ascii() {
        text.len()
    } else {
        text.chars().map(char::len_utf16).sum()
    }
}

/// The byte at which `count` code units are behind, rounded up to a whole
/// character, and whether no rounding was needed.
pub(super) fn split_units(text: &str, count: usize) -> (usize, bool) {
    if text.is_ascii() {
        return (count.min(text.len()), count <= text.len());
    }
    let mut seen = 0;
    for (at, c) in text.char_indices() {
        if seen >= count {
            return (at, seen == count);
        }
        seen += c.len_utf16();
    }
    (text.len(), seen == count)
}

fn regional_indicator(c: char) -> bool {
    ('\u{1f1e6}'..='\u{1f1ff}').contains(&c)
}

/// Whether text cut before `c` would leave it without what it belongs to.
/// `preceding` is what comes before it, nearest first.
pub(super) fn is_detached(c: char, preceding: impl Iterator<Item = char>) -> bool {
    if !c.is_ascii() && within(ZERO_WIDTH, c) {
        return true;
    }
    if ('\u{1f3fb}'..='\u{1f3ff}').contains(&c) {
        let mut base = preceding.skip_while(|&p| within(VARIATION_SELECTOR, p));
        return base.next().is_some_and(|p| within(MODIFIER_BASE, p));
    }
    if regional_indicator(c) {
        return preceding.take_while(|&p| regional_indicator(p)).count() % 2 == 1;
    }
    false
}
