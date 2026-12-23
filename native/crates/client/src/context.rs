//! What a message takes along without it being copied into its words: each thing a record beside
//! the words, which point at it with a link that the field shows as a chip
//! (`composerContextRecords.ts`, `composerContextReferences.ts`, `terminalContext.ts`).
//! `tests/upstream/context.mjs` records the web app's answers.
//!
//! Lines of a diff and of a file are the records of [`crate::review`].

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::review::{RECORDS_MAX, clamped, one_line};

/// `COMPOSER_CONTEXT_TERMINAL_TEXT_MAX_CHARS`.
const TERMINAL_MAX: usize = 64_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub version: u32,
    pub context_id: String,
    pub label: String,
    #[serde(flatten)]
    pub of: Of,
}

/// What a record stands for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum Of {
    Terminal {
        terminal_id: String,
        terminal_label: String,
        line_start: u64,
        line_end: u64,
        text: String,
    },
}

impl Record {
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self.of {
            Of::Terminal { .. } => "terminal",
        }
    }

    /// Where its link leads (`formatComposerContextHref`).
    #[must_use]
    pub fn href(&self) -> String {
        format!("t3-context://v1/{}/{}", self.kind(), self.context_id)
    }

    /// The link that stands for it in the words of a message.
    #[must_use]
    pub fn link(&self) -> String {
        format!("[{}]({})", self.label, self.href())
    }

    /// Whether two stand for the same thing, so that a message takes it once
    /// (`terminalContextDedupKey`).
    #[must_use]
    pub fn same(&self, other: &Self) -> bool {
        self.of == other.of
    }
}

/// `fnv1a64`: two 32-bit sums, one from each end, over the UTF-16 units.
fn digest(value: &str) -> String {
    let units: Vec<u16> = value.encode_utf16().collect();
    let sum = |seed: u32, unit: &u16| (seed ^ u32::from(*unit)).wrapping_mul(0x0100_0193);
    let forward = units.iter().fold(0x811c_9dc5, sum);
    let reverse = units.iter().rev().fold(0x9dc5_811c, sum);
    format!("{forward:08x}{reverse:08x}")
}

/// The id of a record of this kind about what `producer` names (`toKindScopedComposerContextId`).
#[must_use]
pub fn context_id(kind: &str, producer: &str) -> String {
    let id = format!("{kind}_{producer}");
    let fits = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    if id.len() <= 128 && id.chars().all(fits) {
        return id;
    }
    let mut slug = String::new();
    let mut gap = false;
    for c in id.chars() {
        if fits(c) {
            slug.push(c);
        } else if !gap {
            slug.push('-');
        }
        gap = !fits(c);
    }
    let slug = slug.trim_matches('-');
    let slug = &slug[..slug.len().min(48)];
    let slug = if slug.is_empty() { "ctx" } else { slug };
    format!("{slug}-{}", digest(&id))
}

/// The numbers of the first and the last row of a selection that hold text, counted from 1
/// (`terminalSelectionLineRange`). `first` is the selection's first row, counted from 0 at the
/// oldest line the terminal keeps. Blank rows that were dragged over add only line breaks.
#[must_use]
pub fn line_range<'a>(first: u64, rows: impl IntoIterator<Item = &'a str>) -> (u64, u64) {
    let mut held = (0u64..).zip(rows).filter(|(_, row)| !row.is_empty());
    let start = held.next().map_or(0, |(at, _)| at);
    let end = held.last().map_or(start, |(at, _)| at);
    (first + 1 + start, first + 1 + end)
}

/// Selected output of a terminal (`terminalContextRecord`). `id` is one of its own. None when
/// there is no text to take.
#[must_use]
pub fn terminal(
    id: &str,
    terminal_id: &str,
    terminal_label: &str,
    (start, end): (u64, u64),
    text: &str,
) -> Option<Record> {
    let text = text.replace("\r\n", "\n");
    let text = text.trim_matches('\n');
    let (terminal_id, terminal_label) = (terminal_id.trim(), terminal_label.trim());
    if text.is_empty() || terminal_id.is_empty() || terminal_label.is_empty() {
        return None;
    }
    let start = start.max(1);
    let end = end.max(start);
    let lines = if start == end {
        format!("line {start}")
    } else {
        format!("lines {start}-{end}")
    };
    Some(Record {
        version: 1,
        context_id: context_id("terminal", id),
        label: one_line(&format!("{terminal_label} {lines}"), "terminal"),
        of: Of::Terminal {
            terminal_id: terminal_id.to_owned(),
            terminal_label: terminal_label.to_owned(),
            line_start: start,
            line_end: end,
            text: clamped(text, TERMINAL_MAX),
        },
    })
}

/// The `context` of a message with these words: `context`, which holds what it already takes
/// along, and of `records` those the words point at.
#[must_use]
pub fn with<'a>(
    context: Option<Value>,
    words: &str,
    records: impl IntoIterator<Item = &'a Record>,
) -> Option<Value> {
    let mut all = context.unwrap_or_else(|| serde_json::json!({"version": 1, "records": []}));
    let list = all["records"].as_array_mut()?;
    let named = { records.into_iter() }.filter(|one| words.contains(&format!("]({})", one.href())));
    for record in named {
        if list.len() == RECORDS_MAX {
            break;
        }
        list.extend(serde_json::to_value(record));
    }
    (!list.is_empty()).then_some(all)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn expected() -> Value {
        let recorded = include_str!("../tests/upstream/expected/context.json");
        serde_json::from_str(recorded).expect("recorded")
    }

    fn word(value: &Value) -> &str {
        value.as_str().expect("words")
    }

    #[test]
    fn ids_are_those_of_the_web_app() {
        for case in expected()["ids"].as_array().expect("ids") {
            let got = context_id(word(&case["kind"]), word(&case["producer"]));
            assert_eq!(got, word(&case["id"]), "{case}");
        }
    }

    #[test]
    fn a_terminal_record_is_the_web_apps() {
        let expected = expected();
        for case in expected["terminals"].as_array().expect("terminals") {
            let input = &case["input"];
            let number = |key: &str| input[key].as_u64().expect("a line");
            let got = terminal(
                word(&input["id"]),
                word(&input["terminalId"]),
                word(&input["terminalLabel"]),
                (number("lineStart"), number("lineEnd")),
                word(&input["text"]),
            )
            .expect("a record");
            assert_eq!(serde_json::to_value(&got).expect("json"), case["record"]);
            assert_eq!(got.link(), word(&case["link"]));
            let read = Record::deserialize(&case["record"]).expect("read");
            assert_eq!(read, got);
        }
    }

    #[test]
    fn a_long_output_is_cut_as_the_web_app_cuts_it() {
        for case in expected()["long"].as_array().expect("long") {
            let units = case["units"].as_u64().expect("units");
            let output = "a".repeat(usize::try_from(units).expect("units"));
            let record = terminal("a", "t", "Terminal 1", (1, 1), &output).expect("a record");
            let Of::Terminal { text, .. } = record.of;
            assert_eq!(
                text.encode_utf16().count() as u64,
                case["length"].as_u64().expect("a length")
            );
            assert!(text.ends_with(word(&case["end"])), "{case}");
        }
    }

    #[test]
    fn the_rows_that_hold_text_give_the_lines() {
        for case in expected()["ranges"].as_array().expect("ranges") {
            let rows = word(&case["rows"]).replace("\r\n", "\n");
            let start = case["start"].as_u64().expect("a row");
            let got = line_range(start, rows.split('\n'));
            assert_eq!(json!({"lineStart": got.0, "lineEnd": got.1}), case["range"]);
        }
    }

    #[test]
    fn no_text_makes_no_record() {
        assert_eq!(terminal("a", "t", "Terminal 1", (1, 1), "\n\r\n"), None);
        assert_eq!(terminal("a", "t", " ", (1, 1), "x"), None);
    }

    #[test]
    fn a_message_takes_what_its_words_point_at() {
        let one = terminal("a", "t", "Terminal 1", (1, 1), "x").expect("a record");
        let other = terminal("b", "t", "Terminal 1", (2, 2), "y").expect("a record");
        let words = format!("see {}", one.link());
        let got = with(None, &words, [&one, &other]).expect("a context");
        assert_eq!(got["records"], json!([one]));
        assert_eq!(with(None, "see", [&one]), None);
        let kept = json!({"version": 1, "records": [{"contextId": "c"}]});
        let got = with(Some(kept), &words, [&one]).expect("a context");
        assert_eq!(got["records"], json!([{"contextId": "c"}, one]));
    }
}
