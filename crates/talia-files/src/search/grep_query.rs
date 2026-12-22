//! What the content search makes of a query before the engine or git sees it
//! (`WorkspaceSearchIndex.ts`): the engine's filter words, case folding,
//! significant white space and whole words.

use std::sync::LazyLock;

use regex::Regex;
use talia_prims::js::{is_js_whitespace, trim, utf16_len};

/// A pattern written here, so it compiles.
fn fixed(pattern: &str) -> Regex {
    #[allow(clippy::expect_used)]
    Regex::new(pattern).expect("a fixed pattern")
}

static LETTER_OR_NUMBER: LazyLock<Regex> = LazyLock::new(|| fixed(r"[\p{L}\p{N}]"));
static EXTENDED_OR_ESCAPE: LazyLock<Regex> =
    LazyLock::new(|| fixed(r"\(\?[A-Za-z-]*x|\\[ \t]|\{[^{}]*[ \t]"));
static BARE_WORD: LazyLock<Regex> = LazyLock::new(|| fixed(r"^[\p{L}\p{M}\p{N}_]+$"));
static ASSERTIONS_ONLY: LazyLock<Regex> = LazyLock::new(|| fixed(r"^(?:[$^]|\\[AbBz])*$"));
static WORD_BRANCH: LazyLock<Regex> = LazyLock::new(|| fixed(r"^(?:[\p{L}\p{M}\p{N}_]\+?)+$"));
static UPPERCASE: LazyLock<Regex> = LazyLock::new(|| fixed(r"\p{Uppercase}"));
static NO_PREFILTER_WRAP: LazyLock<Regex> =
    LazyLock::new(|| fixed("[\u{85}\u{feff}]|\\(\\?[A-Za-z-]*x"));
static OPEN_BRACE_LIST: LazyLock<Regex> = LazyLock::new(|| fixed(r"(?s)\{.*,"));

/// The runs of characters `separates` does not hold, with where they start.
fn runs(text: &str, separates: fn(char) -> bool) -> Vec<(usize, &str)> {
    let mut found = Vec::new();
    let mut start = None;
    for (at, ch) in text.char_indices() {
        match (separates(ch), start) {
            (true, Some(from)) => {
                found.push((from, &text[from..at]));
                start = None;
            }
            (false, None) => start = Some(at),
            _ => {}
        }
    }
    if let Some(from) = start {
        found.push((from, &text[from..]));
    }
    found
}

/// The runs of `\S`.
fn words(query: &str) -> Vec<(usize, &str)> {
    runs(query, is_js_whitespace)
}

/// The runs of `\P{White_Space}`.
fn unicode_words(query: &str) -> Vec<(usize, &str)> {
    runs(query, char::is_whitespace)
}

/// `query.trim().split(/\s+/)`.
pub(super) fn split_words(query: &str) -> Vec<&str> {
    let trimmed = trim(query);
    if trimmed.is_empty() {
        return vec![""];
    }
    words(trimmed).into_iter().map(|(_, word)| word).collect()
}

/// What `/\{(.*)\}/s` captures.
fn braces(word: &str) -> &str {
    match (word.find('{'), word.rfind('}')) {
        (Some(open), Some(close)) if close > open => &word[open + 1..close],
        _ => "",
    }
}

fn lists_letters(braces: &str) -> bool {
    braces.contains(',') && braces.chars().any(|c| c.is_ascii_alphabetic())
}

/// A glob needs a wildcard plus a `/` or a lettered `{a,b}`.
fn is_grep_glob(word: &str) -> bool {
    word.contains(['*', '?', '[', '{']) && (word.contains('/') || lists_letters(braces(word)))
}

/// A word the engine takes out of a query as a file filter. One that starts
/// with `\` is always text.
pub(super) fn is_grep_filter_word(word: &str) -> bool {
    if word.starts_with('\\') {
        return false;
    }
    if let Some(rest) = word.strip_prefix('*') {
        let extension = rest
            .strip_prefix('.')
            .is_some_and(|e| !e.is_empty() && !e.contains(['*', '?', '[', '{']));
        return extension || is_grep_glob(word);
    }
    if let Some(inner) = word.strip_prefix('!') {
        return is_grep_filter_word(inner)
            || (inner.len() >= 3 && LETTER_OR_NUMBER.is_match(inner));
    }
    if word.starts_with('/') {
        return word.chars().any(|c| c != '/');
    }
    word.ends_with('/') || word.starts_with("type:") || is_grep_glob(word)
}

/// The engine greps a lone `src/` or `/src` as text.
fn is_lone_path_word(word: &str, count: usize) -> bool {
    let rooted = word
        .strip_prefix('/')
        .is_some_and(|rest| rest.chars().any(|c| c != '/'));
    let folder = word.len() >= 2 && !word.starts_with(['*', '!']) && word.ends_with('/');
    count == 1 && (rooted || folder)
}

/// Filter words as the engine's plain mode reads them.
fn is_plain_filter_word(word: &str, count: usize) -> bool {
    if is_lone_path_word(word, count) || !is_grep_filter_word(word) {
        return false;
    }
    !is_grep_glob(word) || word.contains('/') || word.starts_with('!') || word.starts_with("*.")
}

/// Puts `flags` before the first search word, after any file filters.
fn insert_regex_flags(query: &str, flags: &str) -> String {
    let found = words(query);
    let count = found.len();
    let Some((at, word)) = found
        .into_iter()
        .find(|(_, word)| is_lone_path_word(word, count) || !is_grep_filter_word(word))
    else {
        return query.to_owned();
    };
    let guard = if is_grep_filter_word(&format!("{flags}{word}")) {
        r"\x00{0}"
    } else {
        ""
    };
    format!("{}{guard}{flags}{}", &query[..at], &query[at..])
}

fn has_significant_space(text: &str) -> bool {
    text.starts_with(' ') || text.ends_with(' ') || text.contains("  ") || text.contains('\t')
}

/// The query in runs of search words between its filter words, each run
/// written by `run`; a filter word goes through `filter` with one white space
/// character kept beside it as the engine's separator.
fn rewrite_runs(
    query: &str,
    found: Vec<(usize, &str)>,
    is_filter: impl Fn(&str) -> bool,
    filter: impl Fn(&str) -> String,
    mut search_word: impl FnMut(&str),
    mut run: impl FnMut(&str) -> String,
) -> String {
    let mut result = String::new();
    let mut index = 0;
    let mut run_start = None;
    for (start, word) in found {
        let end = start + word.len();
        if is_filter(word) {
            if let Some(from) = run_start.take() {
                let separator = query[..start]
                    .char_indices()
                    .next_back()
                    .map_or(start, |(at, _)| at);
                result.push_str(&run(&query[from..separator]));
                result.push_str(&filter(&query[separator..end]));
            } else {
                result.push_str(&filter(&query[index..end]));
            }
            index = end;
            continue;
        }
        if run_start.is_none() {
            let separator_end = if index > 0 {
                index + query[index..].chars().next().map_or(0, char::len_utf8)
            } else {
                0
            };
            result.push_str(&query[index..separator_end]);
            run_start = Some(separator_end);
        }
        search_word(word);
        index = end;
    }
    match run_start {
        Some(from) => result.push_str(&run(&query[from..])),
        None => result.push_str(&query[index..]),
    }
    result
}

/// The engine trims and joins words with one space before compiling a regex,
/// so significant spaces and tabs are spelled out.
fn preserve_regex_whitespace(query: &str) -> String {
    if !has_significant_space(query) || trim(query).is_empty() || EXTENDED_OR_ESCAPE.is_match(query)
    {
        return query.to_owned();
    }
    let has_filter_escape = std::cell::Cell::new(false);
    rewrite_runs(
        query,
        words(query),
        is_grep_filter_word,
        str::to_owned,
        |word| {
            if [r"\*", r"\!", r"\/"].iter().any(|e| word.starts_with(e)) {
                has_filter_escape.set(true);
            }
        },
        |raw| {
            if has_filter_escape.replace(false) || !has_significant_space(raw) {
                return raw.to_owned();
            }
            let encoded = raw.replace(' ', r"\x20").replace('\t', r"\x09");
            if is_grep_filter_word(&encoded) {
                raw.to_owned()
            } else {
                encoded
            }
        },
    )
}

pub(super) fn escape_regexp(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len());
    for ch in input.chars() {
        if r"\^$.*+?()[]{}|/".contains(ch) {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

fn case_forms(letter: char) -> Vec<String> {
    let lower: String = letter.to_lowercase().collect();
    let upper: String = letter.to_uppercase().collect();
    if upper == "Σ" {
        return ["Σ", "σ", "ς"].map(str::to_owned).to_vec();
    }
    if lower == "ß" {
        return ["ß", "ẞ"].map(str::to_owned).to_vec();
    }
    let letter = letter.to_string();
    let mut forms = vec![letter.clone()];
    if lower != letter {
        forms.push(lower.clone());
    }
    // A literal letter must not turn into another word, as ß into SS.
    if upper != letter && upper != lower && upper.to_lowercase() == lower {
        forms.push(upper);
    }
    forms
}

pub(super) fn fold_literal(query: &str) -> String {
    let mut folded = String::new();
    for letter in query.chars() {
        if letter.is_ascii_alphabetic() {
            folded.push('[');
            folded.push(letter.to_ascii_lowercase());
            folded.push(letter.to_ascii_uppercase());
            folded.push(']');
            continue;
        }
        let forms = case_forms(letter);
        if forms.len() == 1 {
            folded.push_str(&escape_regexp(&letter.to_string()));
        } else {
            let escaped: Vec<String> = forms.iter().map(|f| escape_regexp(f)).collect();
            folded.push_str(&format!("(?:{})", escaped.join("|")));
        }
    }
    folded
}

/// The engine's plain search folds ASCII only, so accented letters need a
/// pattern.
pub(super) fn folds_case(query: &str) -> bool {
    let found = unicode_words(query);
    let count = found.len();
    found
        .into_iter()
        .filter(|(_, word)| !is_plain_filter_word(word, count))
        .any(|(_, word)| {
            word.chars()
                .any(|c| !c.is_ascii() && case_forms(c).len() > 1)
        })
}

fn fold_engine_literal(query: &str) -> String {
    let found = unicode_words(query);
    let count = found.len();
    rewrite_runs(
        query,
        found,
        |word| is_plain_filter_word(word, count),
        // Lower-cased as in plain mode.
        str::to_lowercase,
        |_| {},
        |raw| {
            let mut encoded = String::new();
            for ch in fold_literal(raw).chars() {
                if !ch.is_whitespace() {
                    encoded.push(ch);
                } else if ch.is_ascii() {
                    encoded.push_str(&format!(r"\x{:02x}", u32::from(ch)));
                } else {
                    encoded.push_str(&format!(r"\u{{{:x}}}", u32::from(ch)));
                }
            }
            let reads_as_filter = is_grep_filter_word(&encoded)
                || encoded.starts_with(['!', '*'])
                || [r"\*", r"\!", r"\/"].iter().any(|e| encoded.starts_with(e));
            if reads_as_filter {
                format!(r"\x00{{0}}{encoded}")
            } else {
                encoded
            }
        },
    )
}

/// A request's query and switches.
#[derive(Debug, Clone)]
pub(crate) struct ContentQuery {
    pub query: String,
    pub limit: usize,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub use_regex: bool,
}

/// `buildContentSearchQuery`: what the engine is asked, and whether as a
/// regex.
pub(super) fn engine_query(input: &ContentQuery) -> (String, bool) {
    if input.use_regex {
        let query = preserve_regex_whitespace(&input.query);
        let flags = if input.case_sensitive {
            "(?R)"
        } else {
            "(?Ri)"
        };
        return (insert_regex_flags(&query, flags), true);
    }
    if input.case_sensitive {
        (input.query.clone(), false)
    } else if folds_case(&input.query) {
        (fold_engine_literal(&input.query), true)
    } else {
        (input.query.to_lowercase(), false)
    }
}

/// `simplifyWholeWordRegex`: alternatives of bare words, longest first.
pub(super) fn simplify_whole_word_regex(query: &str) -> Option<String> {
    let mut branches: Vec<&str> = query
        .split('|')
        .filter(|branch| !ASSERTIONS_ONLY.is_match(branch))
        .collect();
    if branches.len() > 1 && branches.iter().all(|b| BARE_WORD.is_match(b)) {
        branches.sort_by_key(|branch| std::cmp::Reverse(utf16_len(branch)));
        return Some(branches.join("|"));
    }
    branches
        .iter()
        .all(|b| WORD_BRANCH.is_match(b))
        .then(|| branches.join("|"))
}

const CONTINUATION: &str = r"[\x80-\xBF]";
const NON_WORD: &str = r"(?u:[^\p{L}\p{M}\p{N}_\x0a])";
const BAD_SECOND_OF_3: &str = r"(?:\xE0[\x80-\x9F]|\xED[\xA0-\xBF])";
const BAD_SECOND_OF_4: &str = r"(?:\xF0[\x80-\x8F]|\xF4[\x90-\xBF])";
const NO_CONTINUATION: &str = r"(?:$|[^\x80-\xBF\x0a])";

/// The line's edge, a character that is no word character, or bytes that are
/// not UTF-8, which the word check takes for a boundary.
static WORD_START: LazyLock<String> = LazyLock::new(|| {
    let ill_formed = [
        r"[\xC0-\xFF]".to_owned(),
        format!(r"(?:^|[^\x80-\xBF\xC2-\xF4\x0a]){CONTINUATION}{{1,3}}"),
        format!(r"[\xC2-\xDF]{CONTINUATION}{{2,3}}"),
        format!(r"[\xE0-\xEF](?:{CONTINUATION}|{CONTINUATION}{{3}})"),
        format!(r"[\xF0-\xF4]{CONTINUATION}{{1,2}}"),
        format!("{CONTINUATION}{{4}}"),
        format!("{BAD_SECOND_OF_3}{CONTINUATION}"),
        format!("{BAD_SECOND_OF_4}{CONTINUATION}{{2}}"),
    ]
    .join("|");
    format!("(?:^|{NON_WORD}|{ill_formed})")
});

static WORD_END: LazyLock<String> = LazyLock::new(|| {
    let ill_formed = [
        r"[\x80-\xC1\xF5-\xFF]".to_owned(),
        format!(r"[\xC2-\xF4]{NO_CONTINUATION}"),
        format!(r"[\xE0-\xF4]{CONTINUATION}{NO_CONTINUATION}"),
        format!(r"[\xF0-\xF4]{CONTINUATION}{{2}}{NO_CONTINUATION}"),
        BAD_SECOND_OF_3.to_owned(),
        BAD_SECOND_OF_4.to_owned(),
    ]
    .join("|");
    format!("(?:$|{NON_WORD}|{ill_formed})")
});

fn is_word_char(ch: char) -> bool {
    BARE_WORD.is_match(ch.encode_utf8(&mut [0; 4]))
}

/// `canPrefilterWholeWord`: a plain word whose ends are word characters.
pub(super) fn can_prefilter_whole_word(input: &ContentQuery) -> bool {
    input.whole_word
        && !input.use_regex
        && input.query.chars().next().is_some_and(is_word_char)
        && input.query.chars().next_back().is_some_and(is_word_char)
        && !input
            .query
            .chars()
            .any(|c| is_js_whitespace(c) || c == '\u{85}' || c == '\\')
        && !is_grep_filter_word(&input.query)
}

pub(super) struct WholeWordPrefilter {
    /// What the engine searches with.
    pub pattern: String,
    /// Finds the word in a returned line.
    pub word: Regex,
    /// The exact boundaries, for truncated lines and files.
    pub exact: String,
}

pub(super) fn whole_word_prefilter(
    input: &ContentQuery,
) -> Result<WholeWordPrefilter, regex::Error> {
    let (start, end) = (WORD_START.as_str(), WORD_END.as_str());
    if !input.query.is_empty() && input.query.is_ascii() {
        let escaped = escape_regexp(&input.query);
        let flags = if input.case_sensitive { "-u" } else { "i-u" };
        return Ok(WholeWordPrefilter {
            // `-u` keeps `\b` and `i` to ASCII.
            pattern: format!(r"(?{flags})\b{escaped}\b"),
            word: Regex::new(&format!("(?{flags}){escaped}"))?,
            exact: format!("{start}(?{flags}:{escaped}){end}"),
        });
    }
    let (query, regex) = engine_query(input);
    let literal = if regex {
        query.clone()
    } else {
        escape_regexp(&query)
    };
    // As plain search does: ASCII letters fold, and nothing while an upper
    // case character is left in the lower-cased query.
    let word = if input.case_sensitive || regex || UPPERCASE.is_match(&query) {
        literal
    } else {
        literal
            .chars()
            .map(|c| {
                if c.is_ascii_lowercase() {
                    format!("[{c}{}]", c.to_ascii_uppercase())
                } else {
                    c.to_string()
                }
            })
            .collect()
    };
    let pattern = format!("{start}{word}{end}");
    Ok(WholeWordPrefilter {
        word: Regex::new(&word)?,
        exact: pattern.clone(),
        pattern,
    })
}

/// `buildWholeWordRegex`.
pub(super) fn whole_word_regex(query: &str, word_only: bool) -> String {
    let (start, end) = (WORD_START.as_str(), WORD_END.as_str());
    if word_only {
        format!("{start}(?:{query}){end}")
    } else {
        format!(r"(?:(?u:\b)|{start})(?:{query})(?:(?u:\b)|{end})")
    }
}

/// `buildWholeWordRegexPrefilter`: zero-width edges around a query whose first
/// and last words are search text.
pub(super) fn whole_word_regex_prefilter(query: &str) -> Option<String> {
    if NO_PREFILTER_WRAP.is_match(query) {
        return None;
    }
    let found = split_words(query);
    let is_filter = |word: &str| {
        word.starts_with(['*', '!'])
            || word.contains('/')
            || word.starts_with("type:")
            || lists_letters(braces(word))
    };
    let (first, last) = (found.first()?, found.last()?);
    if is_filter(first) || is_filter(last) {
        return None;
    }
    if found.len() > 1 && OPEN_BRACE_LIST.is_match(last) {
        return None;
    }
    Some(format!(
        r"\x00{{0}}(?-u:\b{{start-half}}|\b)(?:{})(?-u:\b{{end-half}}|\b)",
        found.join(" ")
    ))
}
