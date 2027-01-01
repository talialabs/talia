//! Folding case and accents one UTF-16 unit at a time, so offsets in folded
//! text read from the original, and where words start
//! (`packages/shared/src/paletteSearch.ts`).

use crate::js;

/// `[\u0300-\u036f\u1ab0-\u1aff\u1dc0-\u1dff\ufe20-\ufe2f]`.
pub(crate) fn is_combining_accent(code: u32) -> bool {
    matches!(code, 0x300..=0x36f | 0x1ab0..=0x1aff | 0x1dc0..=0x1dff | 0xfe20..=0xfe2f)
}

pub(crate) const COMBINING_ACCENT: &str = r"[\u0300-\u036f\u1ab0-\u1aff\u1dc0-\u1dff\ufe20-\ufe2f]";

pub(crate) fn accent_at(text: &[u16], index: usize) -> bool {
    js::unit(text, index).is_some_and(is_combining_accent)
}

pub(crate) fn is_kana_voicing_mark(code: u32) -> bool {
    matches!(code, 0x3099 | 0x309a)
}

/// A vowel sign or accent; variation selectors follow emoji, not letters.
fn is_letter_mark(code: u32) -> bool {
    use icu_properties::props::GeneralCategory as Category;
    !matches!(code, 0xfe00..=0xfe0f | 0xe0100..=0xe01ef)
        && matches!(
            js::category(code),
            Category::NonspacingMark | Category::SpacingMark
        )
}

fn is_spaceless(code: u32) -> bool {
    matches!(code, 0x0e00..=0x0eff | 0x1000..=0x109f | 0x1780..=0x17ff)
}

/// Chinese and Japanese text has no spaces, so each ideograph or kana starts a
/// word.
pub(crate) fn is_cjk(code: u32) -> bool {
    matches!(code, 0x3040..=0x30ff | 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff)
}

/// Two Chinese, Japanese or Korean characters already make a common word.
pub(crate) fn has_cjk_word(token: &str) -> bool {
    token
        .chars()
        .any(|c| is_cjk(u32::from(c)) || matches!(c, '\u{ac00}'..='\u{d7af}'))
}

/// A vowel sign, or a joiner before a letter, continues the word.
pub(crate) fn marks_continue_word(text: &[u16], end: usize) -> bool {
    let Some(code) = js::unit(text, end) else {
        return false;
    };
    (is_letter_mark(code) && !is_combining_accent(code))
        || (matches!(code, 0x200c | 0x200d) && js::is_alnum_at(text, end + 1))
}

fn continues_word(previous: u32, character: u32) -> bool {
    js::is_alnum(previous)
        || (is_letter_mark(previous) && js::is_alnum(character) && !is_spaceless(character))
}

/// Whether `character` starts a word after `previous` and `before_previous`
/// (`None` at the start): after a non-letter, at a camelCase or digit boundary,
/// or at any Chinese or Japanese character.
pub(crate) fn is_word_start(
    before_previous: Option<u32>,
    previous: Option<u32>,
    character: u32,
    next: Option<u32>,
) -> bool {
    if !(js::is_alnum(character) || js::is_symbol(character)) {
        return false;
    }
    let Some(previous) = previous else {
        return true;
    };
    // A possessive or contraction does not start a word.
    if matches!(previous, 0x27 | 0x2019) && before_previous.is_some_and(js::is_alnum) {
        return false;
    }
    !continues_word(previous, character)
        || (js::is_lowercase(previous) && js::is_uppercase(character))
        // The last capital of an acronym starts the next word: "JSONSchema".
        || (js::is_uppercase(previous)
            && js::is_uppercase(character)
            && next.is_some_and(js::is_lowercase))
        || js::is_number(previous) != js::is_number(character)
        || is_cjk(character)
}

/// The first position at or after `from` that is not a combining accent.
pub(crate) fn skip_accents(text: &[u16], from: usize) -> usize {
    let mut position = from;
    while accent_at(text, position) {
        position += 1;
    }
    position
}

/// Where the letter at `at` ends, past its decomposed accents and a kana
/// voicing mark it composes with.
pub(crate) fn letter_end(text: &[u16], at: usize) -> usize {
    let end = skip_accents(text, at + 1);
    match text.get(end) {
        Some(&mark) if is_kana_voicing_mark(u32::from(mark)) && js::composes(text[at], mark) => {
            end + 1
        }
        _ => end,
    }
}

// Letters with a stroke or no dot do not decompose; each has one plain
// look-alike.
fn stroke_letter(c: char) -> Option<char> {
    match c {
        'ł' => Some('l'),
        'ø' => Some('o'),
        'đ' | 'ð' => Some('d'),
        'ħ' => Some('h'),
        'ı' => Some('i'),
        _ => None,
    }
}

fn replace_first(text: &mut String, matches: impl Fn(char) -> Option<char>) {
    let found = text
        .char_indices()
        .find_map(|(at, c)| matches(c).map(|to| (at, c.len_utf8(), to)));
    if let Some((at, width, to)) = found {
        text.replace_range(at..at + width, to.encode_utf8(&mut [0; 4]));
    }
}

fn fold_character(character: char) -> String {
    let decomposed = js::nfkd(character.encode_utf8(&mut [0; 4]));
    let bare: String = decomposed
        .chars()
        .filter(|&c| !js::is_mark(u32::from(c)))
        .collect();
    let mut folded = talia_prims::js::to_lower_case(&bare);
    replace_first(&mut folded, |c| (c == 'ς').then_some('σ'));
    // A typed straight apostrophe finds a curly one.
    replace_first(&mut folded, |c| matches!(c, '‘' | '’').then_some('\''));
    replace_first(&mut folded, stroke_letter);
    folded
}

/// `text` with case and accents folded, the same length in UTF-16 units. A
/// letter that folds to more or less than one unit stays as it is.
pub(crate) fn fold_in_place(text: &[u16]) -> Vec<u16> {
    let folded: Vec<u16> = text
        .iter()
        .map(|&unit| {
            if unit < 0x80 {
                return unit;
            }
            // A surrogate is folded on its own upstream, which changes nothing.
            let Some(character) = char::from_u32(u32::from(unit)) else {
                return unit;
            };
            let mut to = fold_character(character).encode_utf16().collect::<Vec<_>>();
            match (to.len(), to.pop()) {
                (1, Some(to)) => to,
                _ => unit,
            }
        })
        .collect();
    js::lower(&folded)
}

pub(crate) fn fold_str(text: &str) -> Vec<u16> {
    fold_in_place(&js::units(text))
}

/// `[\u0300-\u036f]` removed.
pub(crate) fn strip_combining_accents(word: &[u16]) -> Vec<u16> {
    word.iter()
        .copied()
        .filter(|&unit| !matches!(unit, 0x300..=0x36f))
        .collect()
}

/// One field of a thread, folded, with its word starts.
pub(crate) struct SearchField {
    pub(crate) text: Vec<u16>,
    pub(crate) word_starts: Vec<bool>,
    pub(crate) word_start_indices: Vec<usize>,
    pub(crate) accented: bool,
    pub(crate) ascii: bool,
    /// ASCII a-z and 0-9 present, and present at word starts.
    pub(crate) char_mask: u32,
    pub(crate) word_start_mask: u32,
}

/// Bits 0..25 for a-z, 26..30 for the digit pairs.
pub(crate) fn alnum_bit(code: u16) -> u32 {
    match code {
        97..=122 => 1 << (code - 97),
        48..=57 => 1 << (26 + ((code - 48) >> 1)),
        _ => 0,
    }
}

pub(crate) fn text_mask(text: &[u16]) -> u32 {
    text.iter().fold(0, |mask, &unit| mask | alnum_bit(unit))
}

pub(crate) fn is_ascii_alnum(unit: u16) -> bool {
    matches!(unit, 97..=122 | 48..=57)
}

fn is_ascii_alnum_any_case(unit: u16) -> bool {
    matches!(unit, 97..=122 | 65..=90 | 48..=57)
}

impl SearchField {
    pub(crate) fn new(source: &str) -> Self {
        let units = js::units(source);
        let mut word_starts = vec![false; units.len()];
        let mut word_start_indices = Vec::new();
        if source.is_ascii() {
            let text = js::units(&source.to_ascii_lowercase());
            let (mut before_previous, mut previous) = (0u16, 0u16);
            for (index, &code) in units.iter().enumerate() {
                let lower = text[index];
                let after_apostrophe = previous == 39 && is_ascii_alnum_any_case(before_previous);
                if alnum_bit(lower) != 0 && !after_apostrophe {
                    let digit = |unit: u16| matches!(unit, 48..=57);
                    let starts = index == 0
                        || !is_ascii_alnum_any_case(previous)
                        || digit(previous) != digit(code)
                        || (matches!(code, 65..=90)
                            && (matches!(previous, 97..=122)
                                || (matches!(previous, 65..=90)
                                    && matches!(units.get(index + 1), Some(97..=122)))));
                    if starts {
                        word_starts[index] = true;
                        word_start_indices.push(index);
                    }
                }
                before_previous = previous;
                previous = code;
            }
            let word_start_mask = word_start_indices
                .iter()
                .fold(0, |mask, &at| mask | alnum_bit(text[at]));
            return Self {
                char_mask: text_mask(&text),
                word_start_mask,
                text,
                word_starts,
                word_start_indices,
                accented: false,
                ascii: true,
            };
        }
        let characters: Vec<u32> = source.chars().map(u32::from).collect();
        let (mut before_previous, mut previous) = (None, None);
        let mut index = 0;
        let mut next_position = 0;
        for (position, &character) in characters.iter().enumerate() {
            // One cursor per accent run.
            if next_position <= position {
                next_position = position + 1;
                while characters
                    .get(next_position)
                    .copied()
                    .is_some_and(is_combining_accent)
                {
                    next_position += 1;
                }
            }
            let next = characters.get(next_position).copied();
            if is_word_start(before_previous, previous, character, next) {
                word_starts[index] = true;
                word_start_indices.push(index);
            }
            if !is_combining_accent(character) || previous.is_none() {
                before_previous = previous;
                previous = Some(character);
            }
            index += if character > 0xffff { 2 } else { 1 };
        }
        let text = fold_in_place(&units);
        let accented = units.iter().any(|&unit| {
            is_combining_accent(u32::from(unit)) || is_kana_voicing_mark(u32::from(unit))
        });
        let word_start_mask = word_start_indices
            .iter()
            .fold(0, |mask, &at| mask | alnum_bit(text[at]));
        Self {
            char_mask: text_mask(&text),
            word_start_mask,
            text,
            word_starts,
            word_start_indices,
            accented,
            ascii: false,
        }
    }

    pub(crate) fn starts_word(&self, index: usize) -> bool {
        self.word_starts.get(index).copied().unwrap_or(false)
    }
}

fn is_quote_or_space(c: char) -> bool {
    matches!(c, '"' | '\'' | '`' | '“' | '”' | '‘' | '’') || talia_prims::js::is_js_whitespace(c)
}

/// Without the quotes and spaces around a query.
pub(crate) fn unwrap_query(query: &str) -> &str {
    query.trim_matches(is_quote_or_space)
}

/// Double quotes around the whole query ask for its words together.
pub(crate) fn is_exact_query(query: &str) -> bool {
    let quote = |c: char| matches!(c, '"' | '“' | '”');
    let trimmed = talia_prims::js::trim(query);
    js::len(trimmed) > 2
        && trimmed.chars().next().is_some_and(quote)
        && trimmed.chars().next_back().is_some_and(quote)
}

pub(crate) fn fold_words(text: &str) -> String {
    let folded = js::string(&fold_str(&js::nfc(text)));
    js::words(&folded).collect::<Vec<_>>().join(" ")
}

pub(crate) fn fold_query_words(query: &str) -> String {
    fold_words(unwrap_query(query))
}

/// The folded, whitespace-collapsed query; empty when there is nothing to
/// match. An exact query keeps straight double quotes around its words.
pub(crate) fn fold_search_query(query: &str) -> String {
    let words = fold_query_words(query);
    if !words.is_empty() && is_exact_query(query) {
        format!("\"{words}\"")
    } else {
        words
    }
}

/// The words of a folded exact query.
pub(crate) fn exact_phrase(normalized: &str) -> Option<&str> {
    if js::len(normalized) > 2 {
        normalized.strip_prefix('"')?.strip_suffix('"')
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folding_keeps_the_length() {
        let text = js::units("Éditeur ﬁx İstanbul ß 𝒜");
        assert_eq!(fold_in_place(&text).len(), text.len());
    }
}
