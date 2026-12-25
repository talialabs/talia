//! The words of an error as one reads them: what a provider or a gateway sent comes apart into a
//! sentence, a hint and the rest (`parseReadableError` of the web app).

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

/// An error in parts.
#[derive(Clone, Debug, PartialEq)]
pub struct Readable {
    pub summary: String,
    /// What one can do about it, where the error says so.
    pub guidance: Option<String>,
    /// All of it as it came, where the summary leaves something out.
    pub details: Option<String>,
}

/// Longer than this, or of more lines, an error is cut to its first sentence.
const LONG: usize = 260;
const MANY_LINES: usize = 4;
const LONGEST_SUMMARY: usize = 180;
/// A note in parentheses up to this long goes with the summary.
const SHORT_NOTE: usize = 48;

fn pattern(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a pattern of this file")
}

static STATUS: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^(?i-u:API Error|Error|HTTP)\s*:?\s*([0-9]{3})(?-u:\b)"));
static DIAGNOSTIC: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?-u:\b)(?i-u:providers?=|model=|last (?:upstream )?error:|error_description|request_id=|trace_id=|cf-ray|upstream\s+error)|(?i-u:\[REDACTED\])",
    )
});
static HINT: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"\.\s+((?:This|If|Please|Try|Check|Retry|Wait|Contact|Start|Run|You) )")
});
static SENTENCE: LazyLock<Regex> = LazyLock::new(|| pattern(r"[.?!]\s"));

/// As JavaScript counts.
fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The first `most` units of `text` as JavaScript counts, without half a character.
fn first(text: &str, most: usize) -> &str {
    let mut taken = 0;
    let end = text.char_indices().find(|(_, char)| {
        taken += char.len_utf16();
        taken > most
    });
    end.map_or(text, |(at, _)| &text[..at])
}

fn filled(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| !text.trim().is_empty())
}

/// The message and the type of an error that is JSON.
fn fields(json: &str) -> Option<(Option<String>, Option<String>)> {
    let value: Value = serde_json::from_str(json).ok()?;
    let nested = &value["error"];
    let message = filled(&nested["message"]).or_else(|| filled(&value["message"]));
    let own = || filled(&value["type"]).filter(|kind| !kind.trim().eq_ignore_ascii_case("error"));
    let kind = filled(&nested["type"])
        .or_else(|| filled(&nested["code"]))
        .or_else(own);
    (message.is_some() || kind.is_some()).then(|| {
        let kind = kind.map(|kind| kind.trim().to_owned());
        (message.map(str::to_owned), kind)
    })
}

/// The parenthesis that closes the one `text` begins with.
fn closing(text: &str) -> Option<usize> {
    let mut depth = 0_usize;
    text.char_indices().find_map(|(at, char)| {
        match char {
            '(' => depth += 1,
            ')' => {
                depth = depth.checked_sub(1)?;
                return (depth == 0).then_some(at);
            }
            _ => {}
        }
        None
    })
}

/// `summary` and what stood behind the part that was taken out: a short note goes with the
/// summary, more is a hint.
fn with_rest(summary: String, rest: &str, all: &str) -> Readable {
    let note = rest.starts_with('(') && length(rest) <= SHORT_NOTE;
    Readable {
        summary: if note {
            format!("{summary} {rest}")
        } else {
            summary
        },
        guidance: (!note && !rest.is_empty()).then(|| rest.to_owned()),
        details: Some(all.to_owned()),
    }
}

/// What follows the part that was taken out, from its first word.
fn rest(text: &str) -> &str {
    text.trim_start_matches(|char: char| char.is_whitespace() || matches!(char, '.' | ';' | ':'))
        .trim_end()
}

/// JSON among words: "API Error: 529 {…}. Try again."
fn embedded(all: &str) -> Option<Readable> {
    let (start, end) = all.find('{').zip(all.rfind('}'))?;
    if start == 0 || end < start {
        return None;
    }
    let (message, kind) = fields(&all[start..=end])?;
    let core = message.map(|message| message.trim().to_owned()).or(kind)?;
    let status = STATUS.captures(all[..start].trim());
    let summary = match status {
        Some(status) => format!("API Error {}: {core}", &status[1]),
        None => core,
    };
    Some(with_rest(summary, rest(&all[end + 1..]), all))
}

/// What a gateway puts in parentheses for its maker: "All failed (providers=…). Try again."
fn diagnosed(all: &str) -> Option<Readable> {
    let mut from = 0;
    while let Some(found) = all[from..].find(" (") {
        let open = from + found;
        let segment = &all[open + 1..];
        let close = closing(segment);
        let inside = close.map_or(segment, |close| &segment[..=close]);
        let head = all[..open].trim_end();
        if !DIAGNOSTIC.is_match(inside) || length(head) < 8 {
            from = open + 2;
            continue;
        }
        let after = match close {
            Some(close) => rest(&segment[close + 1..]),
            None => HINT
                .captures(inside)
                .and_then(|hint| hint.get(1))
                .map_or("", |hint| inside[hint.start()..].trim()),
        };
        return Some(with_rest(head.to_owned(), after, all));
    }
    None
}

/// The first line of a long error, or as much of it as one reads at a glance.
fn beginning(all: &str) -> String {
    let line = all.lines().map(str::trim).find(|line| !line.is_empty());
    let line = line.unwrap_or(all);
    if length(line) <= LONGEST_SUMMARY {
        return line.to_owned();
    }
    let cut = first(line, LONGEST_SUMMARY);
    if let Some(sentence) = SENTENCE.find(cut)
        && length(&cut[..sentence.start()]) >= 24
    {
        return cut[..=sentence.start()].to_owned();
    }
    let space = cut.rfind(' ').filter(|at| length(&cut[..*at]) >= 40);
    format!("{}…", space.map_or(cut, |at| &cut[..at]).trim_end())
}

/// An error in a summary, a hint and all of it. A short plain one is only its summary, as it came.
#[must_use]
pub fn parse(raw: &str) -> Readable {
    let all = raw.trim();
    let plain = || Readable {
        summary: raw.to_owned(),
        guidance: None,
        details: None,
    };
    if all.is_empty() {
        return plain();
    }
    if all.starts_with('{') && all.ends_with('}') {
        match fields(all) {
            Some((Some(message), _)) => {
                return Readable {
                    details: (all != message.trim()).then(|| all.to_owned()),
                    guidance: None,
                    summary: message,
                };
            }
            Some((None, Some(kind))) => return with_rest(kind, "", all),
            _ => {}
        }
    }
    if let Some(readable) = embedded(all).or_else(|| diagnosed(all)) {
        return readable;
    }
    if length(all) > LONG || all.split('\n').count() > MANY_LINES {
        let summary = beginning(all);
        if summary != all {
            return with_rest(summary, "", all);
        }
    }
    plain()
}

/// The summary of an error on one line.
#[must_use]
pub fn line(raw: &str) -> String {
    let summary = parse(raw).summary;
    let words = summary.trim().lines().map(str::trim);
    words.collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The web app's own answers; `tests/upstream/readable_error.mjs` writes them.
    #[test]
    fn errors_come_apart_as_in_the_web_app() {
        let expected = include_str!("../tests/upstream/expected/readable_error.json");
        let cases: Vec<(String, Value)> = serde_json::from_str(expected).expect("recorded");
        assert!(cases.len() > 80);
        for (raw, theirs) in cases {
            let ours = parse(&raw);
            assert_eq!(theirs["summary"], ours.summary, "{raw:?}");
            assert_eq!(
                theirs["guidance"].as_str(),
                ours.guidance.as_deref(),
                "{raw:?}"
            );
            assert_eq!(
                theirs["details"].as_str(),
                ours.details.as_deref(),
                "{raw:?}"
            );
        }
    }

    #[test]
    fn a_line_has_no_breaks() {
        assert_eq!(line(" two\r\n lines "), "two lines");
        assert_eq!(
            line(r#"529 {"error":{"message":"Overloaded"}}"#),
            "Overloaded"
        );
    }
}
