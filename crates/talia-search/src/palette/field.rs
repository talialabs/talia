//! Matching a query against the named fields of a thread: whole words, word
//! starts, words typed together, one typo (`paletteSearch.ts`,
//! `matchSearchFields` and what it calls).

use super::fold::{
    SearchField, alnum_bit, exact_phrase, is_ascii_alnum, is_combining_accent,
    is_kana_voicing_mark, letter_end, marks_continue_word, skip_accents, text_mask,
};
use crate::js;

pub(crate) const WHOLE_WORD: f64 = 1.0;
/// The bonus for a field equal to the whole query lifts a whole word to this.
pub(crate) const WHOLE_NAME: f64 = 1.5;
const MID_WORD: f64 = 0.3;
const TYPO: f64 = 0.45;
/// Whole words typed together.
const JOINED_WORDS: f64 = 0.6;
/// `PICK_PREFIX_MIN_LENGTH`.
pub(crate) const PREFIX_MIN_LENGTH: usize = 3;

struct Token {
    text: Vec<u16>,
    char_mask: u32,
    first_word_bit: u32,
    typo_start_mask: u32,
    has_letter: bool,
    /// Opens with punctuation, which is its own word boundary.
    own_boundary: bool,
    filler: bool,
}

const FILLER_WORDS: [&str; 10] = [
    "a", "an", "and", "for", "in", "of", "on", "the", "to", "with",
];

pub(crate) fn is_filler(word: &str) -> bool {
    FILLER_WORDS.contains(&word)
}

impl Token {
    fn new(text: &str) -> Self {
        let units = js::units(text);
        let first = units.first().copied().unwrap_or(0);
        let first_word_bit = alnum_bit(first);
        let second_word_bit = units.get(1).copied().map_or(0, alnum_bit);
        let typo_start_mask = if units.len() <= 3 {
            first_word_bit
        } else if first_word_bit != 0 && second_word_bit != 0 {
            first_word_bit | second_word_bit
        } else {
            0
        };
        let first_code = u32::from(first);
        Self {
            char_mask: text_mask(&units),
            first_word_bit,
            typo_start_mask,
            has_letter: text.chars().any(|c| js::is_letter(u32::from(c))),
            own_boundary: !units.is_empty()
                && !js::is_alnum(first_code)
                && !js::is_symbol(first_code),
            filler: is_filler(text),
            text: units,
        }
    }
}

/// A query split once, to score every thread with.
pub(crate) struct Query {
    normalized: Vec<u16>,
    tokens: Vec<Token>,
    words: Vec<Vec<u16>>,
    filler_optional: bool,
    exact: bool,
}

impl Query {
    /// `normalized` is [`super::fold::fold_search_query`]'s output.
    pub(crate) fn new(normalized: &str) -> Self {
        let phrase = exact_phrase(normalized);
        let words: Vec<&str> = phrase
            .unwrap_or(normalized)
            .split(' ')
            .filter(|word| !word.is_empty())
            .collect();
        let tokens: Vec<Token> = words.iter().map(|word| Token::new(word)).collect();
        Self {
            normalized: js::units(normalized),
            filler_optional: tokens.iter().any(|token| !token.filler),
            exact: phrase.is_some(),
            words: words.iter().map(|word| js::units(word)).collect(),
            tokens,
        }
    }
}

/// One field and how much it counts.
pub(crate) struct Weighted {
    value: String,
    weight: f64,
    /// Where the thread lives: a word start there does not make the match
    /// strong.
    context: bool,
    /// Four or more letters may match inside a word here: titles only.
    mid_word: bool,
    /// The lowest match that counts here; above none for a command's keywords.
    floor: f64,
    /// Keywords are matched as written.
    typos: bool,
    prepared: std::cell::OnceCell<SearchField>,
}

impl Weighted {
    pub(crate) fn new(value: impl Into<String>, weight: f64) -> Self {
        Self {
            value: value.into(),
            weight,
            context: false,
            mid_word: false,
            floor: 0.0,
            typos: true,
            prepared: std::cell::OnceCell::new(),
        }
    }

    pub(crate) fn context(mut self) -> Self {
        self.context = true;
        self
    }

    pub(crate) fn mid_word(mut self) -> Self {
        self.mid_word = true;
        self
    }

    /// A hidden keyword of a command (`scoreSearchTerms`): no typos, and no
    /// matches inside a word; whole words only for a short query. The server
    /// ranks no commands; the native app's palette does.
    #[allow(dead_code, reason = "used by the native app, which includes this file")]
    pub(crate) fn keyword(mut self, whole_words: bool) -> Self {
        self.floor = if whole_words { WHOLE_WORD } else { 0.7 };
        self.typos = false;
        self
    }

    fn field(&self) -> &SearchField {
        self.prepared.get_or_init(|| SearchField::new(&self.value))
    }
}

pub(crate) struct FieldsMatch {
    /// Roughly 0.3 (inside a word) to 1.5 (exact title).
    pub(crate) quality: f64,
    /// Every non-filler token matched a whole word at full weight.
    pub(crate) whole_words: bool,
    /// Every token matched at a word start, without a typo.
    pub(crate) strong: bool,
    /// Whether the first field shows any of the match.
    pub(crate) shows_first: bool,
}

fn word_end(field: &SearchField, index: usize) -> usize {
    let text = &field.text;
    if field.ascii {
        let mut end = index + 1;
        while end < text.len() && !field.starts_word(end) && is_ascii_alnum(text[end]) {
            end += 1;
        }
        return end;
    }
    let next = |at: usize| {
        if field.accented {
            skip_accents(text, at + 1)
        } else {
            at + 1
        }
    };
    let mut end = next(index);
    while end < text.len() && !field.starts_word(end) && js::is_alnum_at(text, end) {
        end = next(end);
    }
    end
}

fn equal_slice(
    left: &[u16],
    left_start: usize,
    right: &[u16],
    right_start: usize,
    length: usize,
) -> bool {
    // `charCodeAt` past the end is NaN, which equals nothing.
    (0..length).all(|offset| {
        matches!(
            (left.get(left_start + offset), right.get(right_start + offset)),
            (Some(a), Some(b)) if a == b
        )
    })
}

/// One substitution, insertion, deletion or swap of neighbours; with
/// `swap_only`, only a swap.
fn within_one_edit(
    left: &[u16],
    right: &[u16],
    right_start: usize,
    right_length: usize,
    swap_only: bool,
) -> bool {
    let left_length = left.len();
    let diff = left_length as isize - right_length as isize;
    if swap_only {
        if diff != 0 {
            return false;
        }
    } else if !(-1..=1).contains(&diff) {
        return false;
    }
    let same =
        |a: usize, b: usize| matches!((left.get(a), right.get(b)), (Some(x), Some(y)) if x == y);
    let min = left_length.min(right_length);
    let mut index = 0;
    while index < min && same(index, right_start + index) {
        index += 1;
    }
    if index == left_length && index == right_length {
        return !swap_only;
    }
    let rest = |from: usize, extra: usize| left_length.saturating_sub(from + extra);
    let swapped = diff == 0
        && left_length.saturating_sub(index) > 1
        && same(index, right_start + index + 1)
        && same(index + 1, right_start + index)
        && equal_slice(
            left,
            index + 2,
            right,
            right_start + index + 2,
            rest(index, 2),
        );
    if swap_only {
        return swapped;
    }
    match diff {
        0 => {
            swapped
                || equal_slice(
                    left,
                    index + 1,
                    right,
                    right_start + index + 1,
                    rest(index, 1),
                )
        }
        1 => equal_slice(
            left,
            index + 1,
            right,
            right_start + index,
            right_length.saturating_sub(index),
        ),
        _ => equal_slice(left, index, right, right_start + index + 1, rest(index, 0)),
    }
}

fn typo_in_ascii(field: &SearchField, token: &Token) -> f64 {
    let token_length = token.text.len();
    let short = token_length <= 4;
    let text = &field.text;
    let first = token.text.first().copied();
    let second = token.text.get(1).copied();
    for &index in &field.word_start_indices {
        let code = text.get(index).copied();
        let first_letter_kept = code == first
            || (token_length > 3
                && code == second
                && text.get(index + 1).copied() == first
                && index + 1 < text.len());
        if !first_letter_kept {
            continue;
        }
        let mut run_end = index + 1;
        while run_end < text.len() && is_ascii_alnum(text[run_end]) {
            run_end += 1;
        }
        let word_length = run_end - index;
        if (token_length <= word_length
            && within_one_edit(&token.text, text, index, token_length, short))
            || (!short
                && token_length - 1 <= word_length
                && within_one_edit(&token.text, text, index, token_length - 1, false))
            || (token_length < word_length
                && within_one_edit(&token.text, text, index, token_length + 1, false))
        {
            return TYPO;
        }
    }
    0.0
}

/// The field's letters without decomposed accents or composing voicing marks.
struct TypoLetters {
    text: Vec<u16>,
    /// Source index of a letter to its index in `text`.
    at: Vec<usize>,
    /// Letter index to the first non-alphanumeric letter after it.
    run_ends: Vec<usize>,
}

fn typo_letters(field: &SearchField) -> TypoLetters {
    let source = &field.text;
    let mut at = vec![0; source.len()];
    let mut text = Vec::new();
    let mut index = 0;
    while index < source.len() {
        at[index] = text.len();
        text.push(source[index]);
        index = if field.accented {
            letter_end(source, index)
        } else {
            index + 1
        };
    }
    let mut run_ends = vec![0; text.len()];
    let mut run_end = text.len();
    for letter in (0..text.len()).rev() {
        run_ends[letter] = run_end;
        if !js::is_alnum_at(&text, letter) {
            run_end = letter;
        }
    }
    TypoLetters { text, at, run_ends }
}

fn typo(field: &SearchField, token: &Token) -> f64 {
    if field.ascii {
        return typo_in_ascii(field, token);
    }
    let token_length = token.text.len();
    let short = token_length <= 4;
    let first = token.text.first().copied();
    let second = token.text.get(1).copied();
    let mut letters = None;
    for &index in &field.word_start_indices {
        // A typo keeps the first letter, unless it swaps the first two of a
        // longer word.
        let head = field.text.get(index).copied();
        if head != first && (token_length <= 3 || head != second) {
            continue;
        }
        let letters = letters.get_or_insert_with(|| typo_letters(field));
        let start = letters.at[index];
        if head != first && letters.text.get(start + 1).copied() != first {
            continue;
        }
        let word_length = letters.run_ends[start] - start;
        if (token_length <= word_length
            && within_one_edit(&token.text, &letters.text, start, token_length, short))
            || (!short
                && token_length - 1 <= word_length
                && within_one_edit(&token.text, &letters.text, start, token_length - 1, false))
            || (token_length < word_length
                && within_one_edit(&token.text, &letters.text, start, token_length + 1, false))
        {
            return TYPO;
        }
    }
    0.0
}

/// Where `word` ends when it is at `at` in folded `text`, skipping accents the
/// word does not hold.
pub(crate) fn word_end_at(text: &[u16], word: &[u16], at: usize) -> Option<usize> {
    let mut end = at;
    let mut after_letter = false;
    for (index, &expected) in word.iter().enumerate() {
        while after_letter && text.get(end).is_some_and(|&unit| unit != expected) {
            if !is_combining_accent(u32::from(text[end])) {
                break;
            }
            end += 1;
        }
        if text.get(end) != Some(&expected) {
            return None;
        }
        if !is_combining_accent(u32::from(expected)) {
            after_letter = js::is_alnum(u32::from(expected));
        }
        end += 1;
        if let Some(&mark) = text.get(end)
            && is_kana_voicing_mark(u32::from(mark))
            && word.get(index + 1) != Some(&mark)
            && js::composes(text[end - 1], mark)
        {
            end += 1;
        }
    }
    Some(if after_letter {
        skip_accents(text, end)
    } else {
        end
    })
}

fn match_token(
    field: &SearchField,
    token: &Token,
    typos: bool,
    primary: bool,
    mid_word: bool,
) -> f64 {
    let token_length = token.text.len();
    if token_length == 0 {
        return 0.0;
    }
    let missing = token.char_mask & !field.char_mask;
    let typo_possible =
        token.typo_start_mask == 0 || (field.word_start_mask & token.typo_start_mask) != 0;
    if missing != 0 {
        if !typos
            || token_length < 3
            || !token.has_letter
            || (missing & (missing - 1)) != 0
            || !typo_possible
        {
            return 0.0;
        }
        return typo(field, token);
    }

    let mut best = 0.0_f64;
    let text = &field.text;
    let length = text.len();
    let ratio = |run: usize| 0.7 + (0.2 * token_length as f64) / run as f64;
    if field.ascii {
        let mut from = 0;
        while let Some(index) = js::find(text, &token.text, from) {
            from = index + 1;
            let end = index + token_length;
            if field.starts_word(index) || token.own_boundary {
                if end >= length || field.starts_word(end) || !is_ascii_alnum(text[end]) {
                    return WHOLE_WORD;
                }
                let mut run_end = end;
                while run_end < length && is_ascii_alnum(text[run_end]) {
                    run_end += 1;
                }
                best = best.max(ratio(run_end - index));
            } else if mid_word && token_length >= 4 && best == 0.0 {
                best = MID_WORD;
            }
        }
    } else {
        let needle = if field.accented {
            &token.text[..1]
        } else {
            &token.text[..]
        };
        let mut from = 0;
        while let Some(index) = js::find(text, needle, from) {
            from = index + 1;
            let end = if field.accented {
                match word_end_at(text, &token.text, index) {
                    Some(end) => end,
                    None => continue,
                }
            } else {
                index + token_length
            };
            if field.starts_word(index) || token.own_boundary {
                // Whole when the match ends where a word ends.
                let whole = end >= length
                    || (!marks_continue_word(text, end)
                        && (field.starts_word(end) || !js::is_alnum_at(text, end)));
                if whole {
                    return WHOLE_WORD;
                }
                let mut run_end = index + token_length;
                let mut at = end;
                while at < length && (js::is_alnum_at(text, at) || marks_continue_word(text, at)) {
                    run_end += 1;
                    at = if field.accented {
                        skip_accents(text, at + 1)
                    } else {
                        at + 1
                    };
                }
                best = best.max(ratio(run_end - index));
            } else if mid_word && token_length >= 4 && best == 0.0 {
                best = MID_WORD;
            }
        }
    }

    // Joined words are exact, so they count without the typo pass.
    if best <= MID_WORD
        && primary
        && token_length >= 2
        && (token.first_word_bit == 0 || (field.word_start_mask & token.first_word_bit) != 0)
        && joined_words(field, token)
    {
        return JOINED_WORDS;
    }
    if best > MID_WORD || !typos || token_length < 3 || !token.has_letter {
        return best;
    }
    if typo_possible {
        let score = typo(field, token);
        if score != 0.0 {
            return score;
        }
    }
    best
}

fn joined_prefix_end(
    field: &SearchField,
    at: usize,
    end: usize,
    token: &[u16],
    rest_offset: usize,
) -> Option<usize> {
    let rest = token.len() - rest_offset;
    if rest > end.saturating_sub(at) {
        return None;
    }
    if !field.accented {
        return equal_slice(token, rest_offset, &field.text, at, rest).then_some(at + rest);
    }
    word_end_at(&field.text, &token[rest_offset..], at).filter(|&found| found <= end)
}

fn plain_word_length(field: &SearchField, start: usize, end: usize) -> usize {
    if !field.accented {
        return end - start;
    }
    field.text[start..end]
        .iter()
        .filter(|&&unit| !is_combining_accent(u32::from(unit)))
        .count()
}

/// Whether the token is whole words typed together ("vscode" in "VS Code").
fn joined_words(field: &SearchField, token: &Token) -> bool {
    let text = &field.text;
    let length = text.len();
    let needle = &token.text;
    let token_length = needle.len();
    let first_word_start = field.word_start_indices.first().copied();
    let skip_to_word = |mut at: usize| {
        while at < length && !field.starts_word(at) {
            at += 1;
        }
        at
    };
    let mut from = 0;
    while let Some(start) = js::find(text, &needle[..1], from) {
        from = start + 1;
        if !field.starts_word(start) {
            continue;
        }
        let mut runs: Vec<(usize, usize)> = Vec::new();
        let mut at = start;
        let mut offset = 0;
        while offset < token_length && at < length {
            if text[at] != needle[offset] {
                break;
            }
            let end = word_end(field, at);
            let rest = token_length - offset;
            // The next word may be joined over an apostrophe.
            let after_apostrophe = |at: usize, offset: usize| {
                at + 1 < length
                    && text[at] == 39
                    && joined_prefix_end(field, at + 1, word_end(field, at + 1), needle, offset)
                        .is_some()
            };
            if !field.accented {
                let word_length = end - at;
                if rest <= word_length {
                    if equal_slice(needle, offset, text, at, rest) && !runs.is_empty() {
                        runs.push((at, at + rest));
                        offset = token_length;
                    }
                    break;
                }
                if !equal_slice(needle, offset, text, at, word_length) {
                    break;
                }
                runs.push((at, end));
                offset += word_length;
                at = end;
                at = if after_apostrophe(at, offset) {
                    at + 1
                } else {
                    skip_to_word(at)
                };
            } else {
                if let Some(found) = joined_prefix_end(field, at, end, needle, offset) {
                    if !runs.is_empty() {
                        runs.push((at, found));
                        offset = token_length;
                    }
                    break;
                }
                let word: Vec<u16> = text[at..end]
                    .iter()
                    .copied()
                    .filter(|&unit| !is_combining_accent(u32::from(unit)))
                    .collect();
                if !needle[offset..].starts_with(&word) {
                    break;
                }
                runs.push((at, end));
                offset += word.len();
                at = end;
                at = if after_apostrophe(at, offset) {
                    at + 1
                } else {
                    skip_to_word(at)
                };
            }
        }
        if offset < token_length || runs.len() < 2 {
            continue;
        }
        let Some(&(last_start, last_end)) = runs.last() else {
            continue;
        };
        let qualified = last_end == word_end(field, last_start)
            || plain_word_length(field, last_start, last_end) >= 3
            || Some(start) == first_word_start
            || runs[..runs.len() - 1]
                .iter()
                .all(|&(start, end)| plain_word_length(field, start, end) >= 3);
        if qualified {
            return true;
        }
    }
    false
}

/// Where `words` sit side by side as whole words, whatever whitespace is
/// between them.
fn find_whole_phrase(field: &SearchField, words: &[Vec<u16>]) -> Option<(usize, usize)> {
    let text = &field.text;
    let first = words.first()?;
    let head = u32::from(*first.first()?);
    let own_boundary = !js::is_alnum(head) && !js::is_symbol(head);
    let mut from = 0;
    while let Some(start) = js::find(text, &first[..1], from) {
        from = start + 1;
        if !field.starts_word(start) && !own_boundary {
            continue;
        }
        let mut end = word_end_at(text, first, start);
        for word in &words[1..] {
            let Some(at) = end else { break };
            let separator = skip_accents(text, at);
            let mut next = separator;
            while next < text.len() && js::is_space_unit(text[next]) {
                next += 1;
            }
            end = if next > separator {
                word_end_at(text, word, next)
            } else {
                None
            };
        }
        let Some(end) = end else { continue };
        // A separate accent belongs to the last word.
        let end = skip_accents(text, end);
        let ends_word = end >= text.len()
            || (!marks_continue_word(text, end)
                && (field.starts_word(end) || !js::is_alnum_at(text, end)));
        if ends_word {
            return Some((start, end));
        }
    }
    None
}

/// An exact query: one field must hold its words together as typed.
fn match_exact_phrase(words: &[Vec<u16>], fields: &[Weighted]) -> Option<FieldsMatch> {
    if words.is_empty() {
        return None;
    }
    let mut best = 0.0_f64;
    let mut first = None;
    for (position, weighted) in fields.iter().enumerate() {
        if weighted.value.is_empty() {
            continue;
        }
        let Some(range) = find_whole_phrase(weighted.field(), words) else {
            continue;
        };
        best = best.max(weighted.weight);
        if position == 0 {
            first = Some(range);
        }
    }
    if best == 0.0 {
        return None;
    }
    let bonus = match first {
        Some((0, end)) if end == fields[0].field().text.len() => WHOLE_NAME - WHOLE_WORD,
        Some(_) if words.len() > 1 => 0.25,
        _ => 0.0,
    };
    Some(FieldsMatch {
        quality: best + bonus,
        whole_words: best >= WHOLE_WORD,
        strong: true,
        shows_first: first.is_some(),
    })
}

/// Every query token must match some field. Quality is the mean of each
/// token's best weighted match, plus a bonus when the first field holds the
/// whole query as a phrase or equals it.
pub(crate) fn match_fields(query: &Query, fields: &[Weighted], typos: bool) -> Option<FieldsMatch> {
    if query.normalized.is_empty() {
        return None;
    }
    if query.exact {
        return match_exact_phrase(&query.words, fields);
    }
    if query.tokens.is_empty() {
        return None;
    }
    let first = fields.first().filter(|field| !field.value.is_empty());
    let mut shows_first = false;
    let mut total = 0.0;
    let mut counted = 0_u32;
    let mut not_whole = false;
    let mut strong = true;
    for token in &query.tokens {
        let mut best = 0.0_f64;
        let mut in_first = false;
        let mut at_word_start = false;
        for (position, weighted) in fields.iter().enumerate() {
            if weighted.value.is_empty() {
                continue;
            }
            let weight = weighted.weight;
            if position > 0 && best >= weight && at_word_start {
                continue;
            }
            // A field with the first one's text is the same prepared field
            // upstream.
            let primary = position == 0 || first.is_some_and(|first| first.value == weighted.value);
            let typos = typos && weighted.typos;
            let score = match_token(weighted.field(), token, typos, primary, weighted.mid_word);
            if score == 0.0 || score < weighted.floor {
                continue;
            }
            in_first |= primary;
            if score >= 0.7 && !weighted.context {
                at_word_start = true;
            }
            best = best.max(score * weight);
        }
        if best == 0.0 {
            if query.filler_optional && token.filler {
                continue;
            }
            return None;
        }
        strong &= at_word_start;
        shows_first |= in_first;
        total += best;
        counted += 1;
        // Optional filler never decides the whole-word tier; a query of only
        // filler never earns it.
        if token.filler {
            not_whole |= !query.filler_optional;
        } else {
            not_whole |= token.text.len() < PREFIX_MIN_LENGTH || best < WHOLE_WORD;
        }
    }
    let mut quality = total / f64::from(counted);
    if let Some(first) = first {
        let text = &first.field().text;
        let normalized = &query.normalized;
        if first.field().accented {
            let exact = word_end_at(text, normalized, 0) == Some(text.len());
            let mut start = (!exact && query.tokens.len() > 1)
                .then(|| js::find(text, &normalized[..1], 0))
                .flatten();
            while let Some(at) = start {
                if word_end_at(text, normalized, at).is_some() {
                    break;
                }
                start = js::find(text, &normalized[..1], at + 1);
            }
            quality += if exact {
                WHOLE_NAME - WHOLE_WORD
            } else if start.is_some() {
                0.25
            } else {
                0.0
            };
        } else if text == normalized {
            quality += WHOLE_NAME - WHOLE_WORD;
        } else if query.tokens.len() > 1 && js::find(text, normalized, 0).is_some() {
            quality += 0.25;
        }
    }
    Some(FieldsMatch {
        quality,
        whole_words: !not_whole,
        strong,
        shows_first,
    })
}
