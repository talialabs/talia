//! What is done to the words a provider hands back: the user's spellings
//! (`customWords.ts`) and the filler words (`fillerWords.ts`). Upstream's
//! patterns look around a match, so they are walked here by hand.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use talia_prims::js;

use crate::upload::CustomWord;

/// A character that goes on a word, for the dictionary: Chinese and Japanese
/// are written without spaces, so their neighbours end a word.
static SPELLED: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"^[[\p{L}\p{M}\p{N}\p{Pc}]--[\p{scx=Han}\p{scx=Hiragana}\p{scx=Katakana}]]$").ok()
});

/// A character that goes on a word, for filler words.
static SPOKEN: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^[\p{L}\p{M}\p{N}_]$").ok());

fn belongs(class: &LazyLock<Option<Regex>>, c: char) -> bool {
    class
        .as_ref()
        .is_some_and(|class| class.is_match(c.encode_utf8(&mut [0; 4])))
}

/// Unicode's simple case folding, as a case-insensitive pattern compares.
fn fold(c: char) -> char {
    fn single(mut mapped: impl Iterator<Item = char>) -> Option<char> {
        let first = mapped.next()?;
        mapped.next().is_none().then_some(first)
    }
    let upper = single(c.to_uppercase()).unwrap_or(c);
    single(upper.to_lowercase()).unwrap_or(upper)
}

fn apostrophe(c: char) -> bool {
    c == '\'' || c == '’'
}

/// The text being matched, by character.
struct Text<'a> {
    source: &'a str,
}

impl Text<'_> {
    fn before(&self, at: usize) -> Option<char> {
        self.source[..at].chars().next_back()
    }

    fn after(&self, at: usize) -> Option<char> {
        self.source[at..].chars().next()
    }

    /// Where `word` ends when it stands at `at`, in any case. With `quotes`
    /// either apostrophe matches the other.
    fn word(&self, at: usize, word: &str, quotes: bool) -> Option<usize> {
        let mut rest = self.source[at..].chars();
        let mut end = at;
        for wanted in word.chars() {
            let found = rest.next()?;
            let same =
                fold(found) == fold(wanted) || (quotes && apostrophe(found) && apostrophe(wanted));
            if !same {
                return None;
            }
            end += found.len_utf8();
        }
        Some(end)
    }
}

/// Rewrites every listed spelling of a term to the term (`applySpeechAliases`).
pub(crate) fn apply_aliases(text: &str, words: &[CustomWord]) -> String {
    let mut spellings = words
        .iter()
        .flat_map(|word| {
            std::iter::once(&word.term)
                .chain(&word.aliases)
                .map(|spelling| (spelling.as_str(), word.term.as_str()))
        })
        .collect::<Vec<_>>();
    // The longest first; equal ones keep their order.
    spellings.sort_by_key(|(spelling, _)| std::cmp::Reverse(js::utf16_len(spelling)));
    if spellings.is_empty() {
        return text.to_owned();
    }
    let folded = |text: &str| text.replace('’', "'");
    let mut lookup = HashMap::new();
    let mut by_folded = HashMap::new();
    for (spelling, term) in &spellings {
        lookup.insert(js::to_lower_case(spelling), *term);
        by_folded
            .entry(js::to_lower_case(&folded(spelling)))
            .or_insert(*term);
    }

    let source = Text { source: text };
    let mut output = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(next) = source.after(at) {
        let starts = !source.before(at).is_some_and(|c| belongs(&SPELLED, c));
        let end = starts.then(|| {
            spellings.iter().find_map(|(spelling, _)| {
                let end = source.word(at, spelling, true)?;
                let ends = !source.after(end).is_some_and(|c| belongs(&SPELLED, c));
                (ends && end > at).then_some(end)
            })
        });
        match end.flatten() {
            Some(end) => {
                let matched = js::to_lower_case(&text[at..end]);
                let term = lookup
                    .get(&matched)
                    .or_else(|| by_folded.get(&folded(&matched)));
                output.push_str(term.copied().unwrap_or(&text[at..end]));
                at = end;
            }
            None => {
                output.push(next);
                at += next.len_utf8();
            }
        }
    }
    output
}

const UNIVERSAL_FILLERS: [&str; 13] = [
    "uh", "uhm", "umm", "uhh", "uhhh", "ehh", "ehm", "ahm", "hmm", "hm", "mmm", "хм", "ммм",
];

fn language_fillers(language: &str) -> &'static [&'static str] {
    match language {
        "en" => &["um", "ah", "eh"],
        "de" => &["äh", "ähm"],
        "fr" => &["euh"],
        _ => &[],
    }
}

/// Where the correction cue's words end when they stand at `at`.
fn cue_end(source: &Text<'_>, at: usize, cue: &[&str]) -> Option<usize> {
    let mut end = at;
    for (index, word) in cue.iter().enumerate() {
        if index > 0 {
            let space = source.source[end..]
                .chars()
                .take_while(|c| js::is_js_whitespace(*c))
                .map(char::len_utf8)
                .sum::<usize>();
            if space == 0 {
                return None;
            }
            end += space;
        }
        end = source.word(end, word, false)?;
    }
    (end > at).then_some(end)
}

/// How often the correction cue's words stand in `text` (`countCue`).
pub(crate) fn count_cue(text: &str, cue: &str) -> usize {
    let cue = cue
        .split(js::is_js_whitespace)
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>();
    if cue.is_empty() {
        return 0;
    }
    // Unlike a filler's, a cue's neighbour is a letter, a digit or `_`.
    let goes_on = |c: char| c.is_alphanumeric() || c == '_';
    let source = Text { source: text };
    let (mut count, mut at) = (0, 0);
    while let Some(next) = source.after(at) {
        let found = (!source.before(at).is_some_and(goes_on))
            .then(|| cue_end(&source, at, &cue))
            .flatten()
            .filter(|&end| !source.after(end).is_some_and(goes_on));
        match found {
            Some(end) => {
                count += 1;
                at = end;
            }
            None => at += next.len_utf8(),
        }
    }
    count
}

/// Removes filler words, but never the words that correct what was said
/// (`removeSpeechFillerWords`).
pub(crate) fn remove_filler_words(text: &str, language: &str, cue: Option<&str>) -> String {
    let base = language.split(['-', '_']).next().unwrap_or_default();
    let base = js::to_lower_case(base);
    let fillers = UNIVERSAL_FILLERS
        .iter()
        .chain(language_fillers(&base))
        .collect::<Vec<_>>();
    let cue = cue
        .map(|cue| {
            cue.split(js::is_js_whitespace)
                .filter(|word| !word.is_empty())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let source = Text { source: text };
    let mut kept = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(next) = source.after(at) {
        let ends = |end: usize| !source.after(end).is_some_and(|c| belongs(&SPOKEN, c));
        if !source.before(at).is_some_and(|c| belongs(&SPOKEN, c)) {
            if let Some(end) = cue_end(&source, at, &cue).filter(|end| ends(*end)) {
                kept.push_str(&text[at..end]);
                at = end;
                continue;
            }
            let filler = fillers
                .iter()
                .find_map(|word| source.word(at, word, false).filter(|end| ends(*end)));
            if let Some(mut end) = filler {
                if matches!(source.after(end), Some(',' | '.')) {
                    end += 1;
                }
                at = end;
                continue;
            }
        }
        kept.push(next);
        at += next.len_utf8();
    }
    js::trim(&tidy_spaces(&kept)).to_owned()
}

/// A run of two or more spaces becomes one, and none stands beside a line's end.
fn tidy_spaces(text: &str) -> String {
    let line_end = |c: char| c == '\r' || c == '\n';
    let space = |c: char| js::is_js_whitespace(c) && !line_end(c);
    let mut output = String::with_capacity(text.len());
    let mut run = String::new();
    let mut after_line_end = false;
    for c in text.chars() {
        if space(c) {
            run.push(c);
            continue;
        }
        if !line_end(c) && !after_line_end && !run.is_empty() {
            let many = run.chars().nth(1).is_some();
            output.push_str(if many { " " } else { &run });
        }
        run.clear();
        after_line_end = line_end(c);
        output.push(c);
    }
    output
}

/// The words a provider is told to listen for: hints first, so they survive
/// its cap of 100 (`speechRecognitionWords`).
pub(crate) fn recognition_words<'a>(
    hints: &'a [String],
    terms: impl Iterator<Item = &'a str>,
    accepts: impl Fn(&str) -> bool,
) -> Vec<&'a str> {
    let mut seen = HashSet::new();
    hints
        .iter()
        .map(String::as_str)
        .chain(terms)
        .filter(|word| seen.insert(*word) && accepts(word))
        .take(100)
        .collect()
}
