//! Looking through an open file: what the find field matches, as the web app's editor matches it
//! (`@pierre/diffs`, `search/index.js`), and the words that count the matches.

use std::ops::Range;

use regex::RegexBuilder;

/// The most matches that are looked for (`MAX_SEARCH_MATCHES`).
const MOST: usize = 100_000;
/// What ends a word, besides spaces and control characters (`WORD_SEPARATORS`).
const SEPARATORS: &str = "`~!@#$%^&*()-=+[{]}\\|;:'\",.<>/?";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    pub text: String,
    pub case: bool,
    pub word: bool,
    pub regex: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    /// The first line is 0.
    pub line: usize,
    /// In the bytes of the line.
    pub range: Range<usize>,
}

fn separator(one: Option<char>) -> bool {
    one.is_none_or(|one| one <= ' ' || one == '\u{7f}' || SEPARATORS.contains(one))
}

/// Where `query` stands in `lines`, which have no ends of line. Nothing matches across lines, and
/// an expression that cannot be read matches nothing.
///
/// Unlike the web app's, an expression cannot look ahead or behind, nor name what it matched before.
#[must_use]
pub fn matches<'a>(lines: impl Iterator<Item = &'a str>, query: &Query) -> Vec<Match> {
    let text = query.text.as_str();
    let breaks = |of: &str| text.contains(of);
    if text.is_empty() || breaks("\n") || breaks("\r") {
        return Vec::new();
    }
    if query.regex && (breaks("\\n") || breaks("\\r")) {
        return Vec::new();
    }
    let source = if query.regex {
        text.to_owned()
    } else {
        regex::escape(text)
    };
    let built = RegexBuilder::new(&source)
        .case_insensitive(!query.case)
        .build();
    let Ok(pattern) = built else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for (line, words) in lines.enumerate() {
        for one in pattern.find_iter(words) {
            if one.is_empty() {
                continue;
            }
            let whole = || {
                separator(words[..one.start()].chars().next_back())
                    && separator(words[one.end()..].chars().next())
            };
            if query.word && !whole() {
                continue;
            }
            found.push(Match {
                line,
                range: one.range(),
            });
            if found.len() >= MOST {
                return found;
            }
        }
    }
    found
}

/// The match to show when the query changes: the first at or after `line`, else the first.
#[must_use]
pub fn first_from(found: &[Match], line: usize) -> Option<usize> {
    let at = found.partition_point(|one| one.line < line);
    (!found.is_empty()).then_some(if at < found.len() { at } else { 0 })
}

/// The match after `current`, or before it where `back`; round at the ends.
#[must_use]
pub fn step(current: Option<usize>, count: usize, back: bool) -> Option<usize> {
    let last = count.checked_sub(1)?;
    Some(match (current, back) {
        (None, false) => 0,
        (None | Some(0), true) => last,
        (Some(at), true) => at - 1,
        (Some(at), false) if at < last => at + 1,
        (Some(_), false) => 0,
    })
}

/// What stands beside the field.
#[must_use]
pub fn counted(current: Option<usize>, count: usize) -> String {
    match (current, count) {
        (_, 0) => "No results".to_owned(),
        (Some(at), _) => format!("{} of {count}", at + 1),
        (None, 1) => "1 result".to_owned(),
        (None, _) => format!("{count} results"),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    /// Where a byte of a line is in the units JavaScript counts.
    fn units(line: &str, byte: usize) -> usize {
        line[..byte].encode_utf16().count()
    }

    #[test]
    fn matches_as_the_web_apps_editor_does() {
        let expected: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected/file_find.json"))
                .expect("expected values");
        let lines: Vec<&str> = expected["lines"]
            .as_array()
            .expect("lines")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        for case in expected["cases"].as_array().expect("cases") {
            let query = Query {
                text: case["text"].as_str().expect("text").to_owned(),
                case: case["caseSensitive"] == true,
                word: case["wholeWord"] == true,
                regex: case["regex"] == true,
            };
            let ours: Vec<[usize; 3]> = matches(lines.iter().copied(), &query)
                .into_iter()
                .map(|one| {
                    let line = lines[one.line];
                    let range = one.range;
                    [one.line, units(line, range.start), units(line, range.end)]
                })
                .collect();
            let theirs: Vec<[usize; 3]> =
                serde_json::from_value(case["matches"].clone()).expect("matches");
            assert_eq!(ours, theirs, "{query:?}");
        }
    }

    #[test]
    fn steps_go_round_and_the_count_says_where() {
        assert_eq!(step(None, 0, false), None);
        assert_eq!(step(None, 3, false), Some(0));
        assert_eq!(step(None, 3, true), Some(2));
        assert_eq!(step(Some(2), 3, false), Some(0));
        assert_eq!(step(Some(0), 3, true), Some(2));
        assert_eq!(counted(None, 0), "No results");
        assert_eq!(counted(Some(2), 7), "3 of 7");
        assert_eq!(counted(None, 1), "1 result");
        let at = |line| Match { line, range: 0..1 };
        let found = [at(1), at(4)];
        assert_eq!(first_from(&found, 2), Some(1));
        assert_eq!(first_from(&found, 9), Some(0));
        assert_eq!(first_from(&[], 0), None);
    }
}
