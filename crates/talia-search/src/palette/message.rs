//! Grading a message against a query (`paletteSearch.ts`,
//! `messageSearchTokens` and `messageMatcher`). The server grades thousands of
//! hits per search, so the query is prepared once.

use regress::{Flags, Regex};

use super::fold::{
    COMBINING_ACCENT, accent_at, fold_in_place, fold_str, has_cjk_word, is_exact_query,
    is_word_start, marks_continue_word, skip_accents, strip_combining_accents, unwrap_query,
};
use crate::js;

/// A two-letter Latin substring of a message is noise rather than a match.
const TOKEN_MIN_LENGTH: usize = 3;
/// The most whitespace between two words of an exact query in a message.
pub(crate) const EXACT_PHRASE_GAP: usize = 16;
/// The most decomposed accents on the last letter of a phrase's word.
pub(crate) const PHRASE_WORD_ACCENTS: usize = 3;
/// The accents the server's index drops.
pub(crate) const INDEX_DROPPED_ACCENTS: &str = "\u{300}\u{301}\u{302}\u{303}\u{304}\u{306}\u{307}\u{308}\u{309}\u{30a}\u{30b}\u{30c}\u{30f}\u{311}\u{31b}\u{323}\u{324}\u{325}\u{326}\u{327}\u{328}\u{32d}\u{32e}\u{330}\u{331}";

fn is_dropped_accent(unit: u16) -> bool {
    INDEX_DROPPED_ACCENTS
        .chars()
        .any(|accent| u32::from(accent) == u32::from(unit))
}

pub(crate) const PHRASE_BONUS: f64 = 0.25;
const NEAR_BONUS: f64 = 0.1;
/// About what a result row shows.
const NEAR_SPAN: usize = 60;
/// A token shorter than this must start a word.
const WORD_START_LENGTH: usize = 4;
pub(crate) const PREFIX_QUALITY: f64 = 0.8;
const MID_WORD: f64 = 0.3;

pub(crate) struct MessageTokens {
    /// Every one must match.
    pub(crate) long: Vec<String>,
    /// These only narrow hits.
    pub(crate) short: Vec<String>,
    /// Every token, in the order typed.
    pub(crate) words: Vec<String>,
    /// The query is in double quotes.
    pub(crate) exact: bool,
}

fn straighten(text: &str) -> String {
    text.replace(['‘', '’'], "'")
}

pub(crate) fn search_tokens(query: &str) -> MessageTokens {
    let normalized = js::nfc(&straighten(unwrap_query(query)));
    let lower = talia_prims::js::to_lower_case(&normalized);
    let words: Vec<String> = js::words(&lower).map(str::to_owned).collect();
    let searchable = |token: &&String| {
        let length = token.chars().count();
        length >= TOKEN_MIN_LENGTH || (length == 2 && has_cjk_word(token))
    };
    MessageTokens {
        long: words.iter().filter(searchable).cloned().collect(),
        short: words.iter().filter(|w| !searchable(w)).cloned().collect(),
        exact: is_exact_query(query),
        words,
    }
}

fn regex(pattern: &str, icase: bool) -> Option<Regex> {
    let flags = Flags {
        icase,
        unicode: true,
        ..Flags::default()
    };
    // The words are escaped, so this only fails on a pattern too large to
    // compile, which then matches nothing.
    Regex::with_flags(pattern, flags).ok()
}

fn escape(character: char, out: &mut String) {
    if ".*+?^${}()|[]\\".contains(character) {
        out.push('\\');
    }
    out.push(character);
}

// Upstream lets accents follow a letter or number (`(?<=[\p{L}\p{N}])`). The
// character before is the pattern's own literal here, so that is decided while
// the pattern is written: compiling the class once per character costs more
// than the search.
fn takes_accents(before: Option<char>) -> bool {
    before.is_some_and(|c| js::is_letter(u32::from(c)) || js::is_number(u32::from(c)))
}

/// `word` as a pattern that also reads it with dropped accents on its letters.
fn accented_pattern(word: &[u16]) -> String {
    let inside = format!("[{INDEX_DROPPED_ACCENTS}]*");
    let mut out = String::new();
    let mut before = None;
    for character in js::string(word).chars() {
        if takes_accents(before) {
            out.push_str(&inside);
        }
        escape(character, &mut out);
        before = Some(character);
    }
    out
}

/// Up to `most` accents after `word`.
fn accents(word: &[u16], most: &str) -> String {
    match takes_accents(js::string(word).chars().next_back()) {
        true => format!("{COMBINING_ACCENT}{{0,{most}}}"),
        false => String::new(),
    }
}

/// Whitespace without a blank line.
const WITHIN_PARAGRAPH_GAP: &str = r"(?=\s)[^\S\n]*(?:\n[^\S\n]*)?";
const NO_BLANK_LINE: &str = r"(?![^\S\n]*\n[^\S\n]*\n)";

fn words_together(words: &[Vec<u16>], exact: bool) -> Option<Regex> {
    // A word that folds to nothing would match anywhere.
    if words.len() < 2 || words.iter().any(Vec::is_empty) {
        return None;
    }
    let most = PHRASE_WORD_ACCENTS.to_string();
    let mut pattern = String::new();
    if !exact {
        pattern.push_str(r"(?<!\p{L})(?<!\p{N})");
    }
    for (at, word) in words.iter().enumerate() {
        pattern.push_str(&accented_pattern(word));
        if at + 1 < words.len() {
            pattern.push_str(&accents(word, &most));
            match exact {
                true => {
                    pattern.push_str(NO_BLANK_LINE);
                    pattern.push_str(&format!(r"\s{{1,{EXACT_PHRASE_GAP}}}"));
                }
                false => pattern.push_str(WITHIN_PARAGRAPH_GAP),
            }
        } else if exact {
            pattern.push_str(&accents(word, ""));
        } else {
            pattern.push_str(&accents(word, &most));
            pattern.push_str(&format!(r"(?!{COMBINING_ACCENT}*(?:\p{{L}}|\p{{N}}))"));
        }
    }
    regex(&pattern, true)
}

/// The last position at or before `from` that is not a combining accent.
fn skip_accents_back(text: &[u16], from: Option<usize>) -> Option<usize> {
    let mut position = from?;
    while position > 0 && accent_at(text, position) {
        position -= 1;
    }
    Some(position)
}

fn starts_word_at(text: &[u16], index: usize) -> bool {
    let Some(character) = js::unit(text, index) else {
        return false;
    };
    // A token that opens with punctuation brings its own boundary.
    if !js::is_alnum(character) && !js::is_symbol(character) {
        return true;
    }
    let previous = skip_accents_back(text, index.checked_sub(1));
    let before = skip_accents_back(text, previous.and_then(|at| at.checked_sub(1)));
    is_word_start(
        before.and_then(|at| js::unit(text, at)),
        previous.and_then(|at| js::unit(text, at)),
        character,
        js::unit(text, skip_accents(text, index + 1)),
    )
}

/// Whether a word ends right before an index. The accent run around the last
/// index is kept, so hits inside one run scan it once.
struct WordEnds<'a> {
    text: &'a [u16],
    run: Option<(usize, usize)>,
}

impl<'a> WordEnds<'a> {
    fn new(text: &'a [u16]) -> Self {
        Self { text, run: None }
    }

    fn at(&mut self, end: usize) -> bool {
        let text = self.text;
        let before = end.checked_sub(1).is_some_and(|at| accent_at(text, at));
        if !accent_at(text, end) && !before {
            return end >= text.len()
                || (!marks_continue_word(text, end)
                    && (!js::is_alnum_at(text, end) || starts_word_at(text, end)));
        }
        let (start, after) = match self.run {
            Some((start, after)) if end >= start && end <= after => (start, after),
            _ => {
                let mut start = end;
                while start > 0 && accent_at(text, start - 1) {
                    start -= 1;
                }
                let after = skip_accents(text, end);
                self.run = Some((start, after));
                (start, after)
            }
        };
        let Some(next) = js::unit(text, after) else {
            return true;
        };
        if marks_continue_word(text, after) {
            return false;
        }
        if !js::is_alnum(next) {
            return true;
        }
        // The accented letter stands before the next one: "CaféTools".
        is_word_start(
            js::unit_before(text, start, 2),
            js::unit_before(text, start, 1),
            next,
            js::unit(text, after + 1),
        )
    }
}

fn fence_marker(line: &[u16]) -> Option<(u16, usize)> {
    let indent = line.iter().take_while(|&&unit| unit == 0x20).count();
    if indent > 3 {
        return None;
    }
    let marker = *line.get(indent)?;
    if marker != u16::from(b'`') && marker != u16::from(b'~') {
        return None;
    }
    let run = line[indent..].iter().take_while(|&&u| u == marker).count();
    (run >= 3).then_some((marker, run))
}

fn is_heading(line: &[u16]) -> bool {
    let indent = line.iter().take_while(|&&unit| unit == 0x20).count();
    if indent > 3 {
        return false;
    }
    let hashes = line[indent..]
        .iter()
        .take_while(|&&unit| unit == u16::from(b'#'))
        .count();
    (1..=6).contains(&hashes)
        && line
            .get(indent + hashes)
            .is_none_or(|&unit| js::is_space_unit(unit))
}

/// Where the Markdown headings outside fenced code end.
fn heading_line_ends(text: &[u16]) -> Vec<usize> {
    let mut ends = Vec::new();
    let mut fence: Option<(u16, usize)> = None;
    let mut start = 0;
    for line in text.split(|&unit| unit == u16::from(b'\n')) {
        let opener = fence_marker(line);
        if let Some((marker, run)) = fence {
            if opener.is_some_and(|(m, n)| m == marker && n >= run) {
                fence = None;
            }
        } else if opener.is_some() {
            fence = opener;
        } else if is_heading(line) {
            ends.push(start + line.len());
        }
        start += line.len() + 1;
    }
    ends
}

/// Where a phrase sits in `text` as whole words. `searched` is `text` folded
/// in place.
fn find_phrase(text: &[u16], searched: &[u16], pattern: &Regex) -> Option<(usize, usize)> {
    let mut from = 0;
    let mut ends = WordEnds::new(text);
    let mut headings: Option<Vec<usize>> = None;
    let mut crosses_heading = |start: usize, end: usize| {
        let mut newline = js::find(text, &[u16::from(b'\n')], start);
        while let Some(at) = newline
            && at < end
        {
            if headings
                .get_or_insert_with(|| heading_line_ends(text))
                .contains(&at)
            {
                return true;
            }
            newline = js::find(text, &[u16::from(b'\n')], at + 1);
        }
        false
    };
    while from <= searched.len() {
        let found = pattern.find_from_utf16(searched, from).next()?;
        let range = found.range();
        if starts_word_at(text, range.start)
            && ends.at(range.end)
            && !crosses_heading(range.start, range.end)
        {
            return Some((range.start, range.end));
        }
        // A whole character on.
        from = range.start + js::step(searched, range.start);
    }
    None
}

/// `/^(?=[a-f]*\d)[0-9a-f]{7,}$/i`: a commit SHA or UUID part.
fn is_hex_id(text: &[u16]) -> bool {
    let hex = |&unit: &u16| u8::try_from(unit).is_ok_and(|byte| byte.is_ascii_hexdigit());
    let digit = |&unit: &u16| u8::try_from(unit).is_ok_and(|byte| byte.is_ascii_digit());
    text.len() >= 7 && text.iter().all(hex) && text.iter().any(digit)
}

/// Whether a hit sits past the start of a hex ID. The letters-and-digits run
/// around the hit is kept for later hits in the same run.
struct HexHits<'a> {
    text: &'a [u16],
    run: Option<(usize, usize, bool)>,
}

impl HexHits<'_> {
    fn inside(&mut self, index: usize, hit_end: usize) -> bool {
        let text = self.text;
        let (start, _, hex) = match self.run {
            Some(run) if hit_end <= run.1 => run,
            _ => {
                let mut start = index;
                while start > 0 && js::is_alnum_at(text, start - 1) {
                    start -= 1;
                }
                let mut end = hit_end;
                while js::is_alnum_at(text, end) {
                    end += 1;
                }
                let run = (start, end, is_hex_id(&text[start..end]));
                self.run = Some(run);
                run
            }
        };
        hex && start < index
    }
}

enum Needle<'a> {
    Text(&'a [u16]),
    Pattern(&'a Regex),
}

impl Needle<'_> {
    /// The next hit at or after `from`, and where to search on.
    fn next(&self, searched: &[u16], from: usize) -> Option<(usize, usize, usize)> {
        match self {
            Needle::Text(token) => {
                if token.is_empty() {
                    return None;
                }
                let at = js::find(searched, token, from)?;
                Some((at, at + token.len(), at + 1))
            }
            Needle::Pattern(pattern) => {
                if from > searched.len() {
                    return None;
                }
                let found = pattern.find_from_utf16(searched, from).next()?.range();
                let next = found.start + js::step(searched, found.start);
                Some((found.start, found.end, next))
            }
        }
    }
}

struct Found {
    at: Vec<usize>,
    quality: f64,
}

/// Where a token best sits in `folded`, a fold of `text`: every place it is a
/// whole word, else a word start, else inside a word.
fn find_token(text: &[u16], folded: &[u16], token: &Needle<'_>, first_only: bool) -> Option<Found> {
    let mut quality = 0.0;
    let mut at = Vec::new();
    let mut hex = HexHits { text, run: None };
    let mut ends = WordEnds::new(text);
    let mut from = 0;
    while let Some((index, end, next)) = token.next(folded, from) {
        from = next;
        if hex.inside(index, end) {
            continue;
        }
        let found = if !starts_word_at(text, index) {
            MID_WORD
        } else if ends.at(end) {
            1.0
        } else {
            PREFIX_QUALITY
        };
        if found > quality {
            quality = found;
            at = vec![index];
            if first_only && quality == 1.0 {
                return Some(Found { at, quality });
            }
        } else if !first_only && found == quality {
            at.push(index);
        }
    }
    (!at.is_empty()).then_some(Found { at, quality })
}

/// The shortest stretch of text holding one place of each word.
fn shortest_span(places: &[Vec<usize>]) -> (usize, usize) {
    if !places.is_empty() && places.iter().all(|at| at.len() == 1) {
        let start = places.iter().map(|at| at[0]).min().unwrap_or(0);
        let end = places.iter().map(|at| at[0]).max().unwrap_or(0);
        return (start, end - start);
    }
    let mut hits: Vec<(usize, usize)> = places
        .iter()
        .enumerate()
        .flat_map(|(word, at)| at.iter().map(move |&index| (index, word)))
        .collect();
    hits.sort_by_key(|&(index, _)| index);
    let mut counts = vec![0_usize; places.len()];
    let mut covered = 0;
    let mut best = (hits.first().map_or(0, |hit| hit.0), usize::MAX);
    let mut left = 0;
    for &(index, word) in &hits {
        counts[word] += 1;
        if counts[word] == 1 {
            covered += 1;
        }
        while covered == places.len() {
            let (first_index, first_word) = hits[left];
            if index - first_index < best.1 {
                best = (first_index, index - first_index);
            }
            counts[first_word] -= 1;
            if counts[first_word] == 0 {
                covered -= 1;
            }
            left += 1;
        }
    }
    best
}

pub(crate) struct MessageMatch {
    /// 1 for whole words, 0.8 when one only starts a word, 0.3 when one only
    /// appears inside words, plus a bonus when written together or near.
    pub(crate) quality: f64,
    /// Where a snippet should start to show the match, in UTF-16 units.
    pub(crate) offset: usize,
}

struct Token {
    plain: Vec<u16>,
    folded: Vec<u16>,
    accented: Option<Regex>,
    non_ascii: bool,
    must_start_word: bool,
    /// Too short to search, a token only narrows.
    grades: bool,
}

pub(crate) struct MessageMatcher {
    tokens: Vec<Token>,
    phrase: Option<Regex>,
    folded_phrase: Option<Regex>,
    query_non_ascii: bool,
    exact: bool,
    words: usize,
    long: usize,
    short: usize,
}

fn has_non_ascii(text: &[u16]) -> bool {
    text.iter().any(|&unit| unit >= 0x80)
}

/// "İ" lowercases to two units, which would shift every offset after it.
fn lower_in_place(text: &[u16]) -> Vec<u16> {
    let lower = js::lower(text);
    if lower.len() == text.len() {
        lower
    } else {
        fold_in_place(text)
    }
}

fn straighten_units(text: &[u16]) -> Vec<u16> {
    text.iter()
        .map(|&unit| match unit {
            0x2018 | 0x2019 => 0x27,
            other => other,
        })
        .collect()
}

impl MessageMatcher {
    pub(crate) fn new(query: &str) -> Self {
        let MessageTokens {
            long,
            short,
            words,
            exact,
        } = search_tokens(query);
        let tokens = long
            .iter()
            .chain(&short)
            .map(|token| {
                let folded = strip_combining_accents(&fold_str(token));
                Token {
                    plain: js::units(token),
                    accented: regex(&accented_pattern(&folded), false),
                    folded,
                    non_ascii: !token.is_ascii(),
                    must_start_word: token.chars().count() < WORD_START_LENGTH,
                    grades: long.contains(token),
                }
            })
            .collect();
        let as_typed: Vec<Vec<u16>> = words.iter().map(|word| js::units(word)).collect();
        // Accents typed or left out still read as written together.
        let bare: Vec<Vec<u16>> = words
            .iter()
            .map(|word| strip_combining_accents(&fold_str(word)))
            .collect();
        Self {
            tokens,
            phrase: words_together(&as_typed, exact),
            folded_phrase: words_together(&bare, exact),
            query_non_ascii: !query.is_ascii(),
            exact,
            words: words.len(),
            long: long.len(),
            short: short.len(),
        }
    }

    /// `None` when a token is missing or a short one never starts a word.
    pub(crate) fn grade(&self, text: &[u16]) -> Option<MessageMatch> {
        let plain = lower_in_place(text);
        let mut folded: Option<Vec<u16>> = None;
        let mut quality = 1.0_f64;
        let mut positions = Vec::with_capacity(self.tokens.len());
        let mut decomposed: Option<bool> = None;
        let first_only = self.tokens.len() == 1;
        let non_ascii = has_non_ascii(text);
        for token in &self.tokens {
            let mut found = find_token(text, &plain, &Needle::Text(&token.plain), first_only);
            // Accents typed or left out.
            if found.as_ref().is_none_or(|found| found.quality != 1.0)
                && !token.folded.is_empty()
                && (token.non_ascii || non_ascii)
            {
                let folded = folded.get_or_insert_with(|| fold_in_place(text));
                let accented = *decomposed
                    .get_or_insert_with(|| text.iter().any(|&unit| is_dropped_accent(unit)));
                let needle = match (&token.accented, accented) {
                    (Some(pattern), true) => Needle::Pattern(pattern),
                    _ => Needle::Text(&token.folded),
                };
                if let Some(other) = find_token(text, folded, &needle, first_only)
                    && found
                        .as_ref()
                        .is_none_or(|found| other.quality >= found.quality)
                {
                    found = Some(other);
                }
            }
            let found = found?;
            if found.quality == MID_WORD && token.must_start_word {
                return None;
            }
            if token.grades {
                quality = quality.min(found.quality);
            }
            positions.push(found.at);
        }
        // Written together as typed: the snippet starts there.
        let together = self
            .phrase
            .as_ref()
            .and_then(|phrase| find_phrase(text, &straighten_units(&plain), phrase))
            .or_else(|| {
                let phrase = self.folded_phrase.as_ref()?;
                if !(self.query_non_ascii || non_ascii) {
                    return None;
                }
                let folded = folded.get_or_insert_with(|| fold_in_place(text));
                find_phrase(text, &straighten_units(folded), phrase)
            });
        if let Some((start, _)) = together {
            return Some(MessageMatch {
                quality: quality + PHRASE_BONUS,
                offset: start,
            });
        }
        // An exact query matches only written together; a single word must be
        // whole.
        if self.exact && (self.words > 1 || quality < 1.0) {
            return None;
        }
        // Else the shortest stretch that holds every word.
        let (start, length) = shortest_span(&positions);
        Some(MessageMatch {
            quality: if self.long > 1 && length <= NEAR_SPAN {
                quality + NEAR_BONUS
            } else {
                quality
            },
            offset: if self.short > 0 && self.long > 0 && length > NEAR_SPAN {
                shortest_span(&positions[..self.long]).0
            } else {
                start
            },
        })
    }
}
