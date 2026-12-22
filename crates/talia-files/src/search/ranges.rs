//! Where in a line the matches are, counted in UTF-16 units as JavaScript
//! does.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};
use talia_prims::js::utf16_len;

/// fff cuts a line at this many bytes and reports no ranges past it.
pub(super) const LINE_PREVIEW_BYTES: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Range {
    pub start: usize,
    pub end: usize,
}

impl Range {
    pub(super) fn wire(self) -> Value {
        json!({ "start": self.start, "end": self.end })
    }
}

static WORD_CHARACTER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^[\p{L}\p{M}\p{N}_]$").ok());

fn is_word(ch: Option<char>) -> bool {
    ch.is_some_and(|c| {
        WORD_CHARACTER
            .as_ref()
            .is_some_and(|word| word.is_match(c.encode_utf8(&mut [0; 4])))
    })
}

/// A line as its UTF-16 units.
pub(super) struct Units(Vec<u16>);

impl Units {
    pub(super) fn of(line: &str) -> Self {
        Self(line.encode_utf16().collect())
    }

    /// `String.fromCodePoint(line.codePointAt(index))`; `None` also for half
    /// of a pair, which is no word character either.
    fn at(&self, index: usize) -> Option<char> {
        let units = self.0.get(index..)?;
        char::decode_utf16(units.iter().copied()).next()?.ok()
    }

    fn before(&self, index: usize) -> Option<char> {
        let previous = *self.0.get(index.checked_sub(1)?)?;
        let start = if (0xdc00..=0xdfff).contains(&previous) {
            index.checked_sub(2)?
        } else {
            index - 1
        };
        self.at(start)
    }

    /// `isWholeWordRange`.
    pub(super) fn is_whole_word(&self, range: Range) -> bool {
        if range.end <= range.start {
            return false;
        }
        let left = range.start == 0
            || !is_word(self.before(range.start))
            || !is_word(self.at(range.start));
        let right = range.end >= self.0.len()
            || !is_word(self.at(range.end))
            || !is_word(self.before(range.end));
        left && right
    }
}

/// `findWordRanges`: every match of `word`; for whole words a rejected match
/// is tried again one character on.
pub(super) fn find_word_ranges(line: &str, word: &Regex, whole_word: bool) -> Vec<Range> {
    let units = Units::of(line);
    let mut ranges = Vec::new();
    let mut from = 0;
    while from <= line.len() {
        let Some(found) = word.find_at(line, from) else {
            break;
        };
        let start = utf16_len(&line[..found.start()]);
        let range = Range {
            start,
            end: start + utf16_len(found.as_str()),
        };
        let next = |at: usize| at + line[at..].chars().next().map_or(1, char::len_utf8);
        let accepted = !whole_word || units.is_whole_word(range);
        if accepted {
            ranges.push(range);
        }
        from = if accepted && !found.is_empty() {
            found.end()
        } else {
            next(found.start())
        };
    }
    ranges
}

/// The units of `bytes` up to `offset`, decoded as Node decodes them.
fn units_before(bytes: &[u8], offset: usize) -> usize {
    utf16_len(&String::from_utf8_lossy(&bytes[..offset.min(bytes.len())]))
}

/// `mapContentMatchRanges`: the engine's byte ranges as ranges of the line.
pub(super) fn map_byte_ranges(
    line: &str,
    bytes: &[(u32, u32)],
    raw_line: Option<&[u8]>,
) -> Vec<Range> {
    let length = utf16_len(line);
    let ascii = raw_line.is_none() && line.is_ascii();
    let raw = raw_line.unwrap_or(line.as_bytes());
    let index = |offset: u32| {
        let offset = offset as usize;
        if ascii {
            offset.min(length)
        } else {
            units_before(raw, offset).min(length)
        }
    };
    bytes
        .iter()
        .map(|&(start, end)| Range {
            start: index(start),
            end: index(end),
        })
        .collect()
}

pub(super) fn may_have_more_content(line: &str) -> bool {
    line.len() > LINE_PREVIEW_BYTES - 4
}

/// `locateRegexMatches`: git's column is right for a line's first match only,
/// so the others are found by their text.
pub(super) fn locate_matches(line: &str, column: usize, texts: &[String]) -> Vec<Range> {
    let bytes = line.as_bytes();
    let units: Vec<u16> = line.encode_utf16().collect();
    let first = units_before(bytes, column.saturating_sub(1));
    let mut ranges: Vec<Range> = Vec::new();
    for text in texts {
        let needle: Vec<u16> = text.encode_utf16().collect();
        let from = ranges.last().map_or(first, |r| r.end);
        let found = if needle.is_empty() {
            Some(from.min(units.len()))
        } else {
            units
                .get(from..)
                .and_then(|rest| rest.windows(needle.len()).position(|w| w == needle))
                .map(|at| from + at)
        };
        if let Some(start) = found {
            ranges.push(Range {
                start,
                end: start + needle.len(),
            });
        } else if ranges.is_empty() {
            // git outside a UTF-8 locale can match part of a character.
            let end = column.saturating_sub(1) + text.len();
            ranges.push(Range {
                start: first,
                end: units_before(bytes, end),
            });
        } else {
            break;
        }
    }
    ranges
}
