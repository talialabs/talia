//! "Add to chat": the record of a selection in a terminal, and the link that stands for it in the
//! message (`terminalContext.ts`, `terminalContextRecord` and `terminalSelectionLineRange` of the web
//! app). `tests/upstream/terminal.mjs` records what those make.

use crate::outside::link::visible;
use serde_json::{Value, json};

use crate::quotes::space;

/// `COMPOSER_CONTEXT_LABEL_MAX_CHARS` and `COMPOSER_CONTEXT_TERMINAL_TEXT_MAX_CHARS`, in UTF-16
/// units.
const LONGEST_LABEL: usize = 200;
const LONGEST_TEXT: usize = 64_000;
const CUT: &str = "\n\u{2026} truncated \u{2026}";

/// What was selected in a terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    /// The words, soft-wrapped rows joined.
    pub text: String,
    /// The first selected row, counted from the oldest line the terminal keeps, from 0.
    pub row: usize,
    /// The selected words with one line for each row.
    pub rows: String,
}

/// The longest start of `text` of at most `most` units.
fn cut(text: &str, most: usize) -> &str {
    let mut units = 0;
    for (at, letter) in text.char_indices() {
        units += letter.len_utf16();
        if units > most {
            return &text[..at];
        }
    }
    text
}

/// Without the empty lines at the ends; none when nothing is left.
fn words(text: &str) -> Option<String> {
    let text = text.replace("\r\n", "\n");
    let text = text.trim_matches('\n');
    (!text.is_empty()).then(|| text.to_owned())
}

/// The first and last line that holds something, from 1.
fn lines(selection: &Selection) -> (usize, usize) {
    let rows = selection.rows.replace("\r\n", "\n");
    let full = |line: &str| !line.is_empty();
    let first = rows.split('\n').position(full);
    let last = rows.split('\n').collect::<Vec<_>>();
    let last = last.iter().rposition(|line| full(line));
    let at = |row: Option<usize>| selection.row + 1 + row.unwrap_or(0);
    (at(first), at(last))
}

fn label(terminal: &str, (start, end): (usize, usize)) -> String {
    let range = if start == end {
        format!("line {start}")
    } else {
        format!("lines {start}-{end}")
    };
    let label = format!("{terminal} {range}").replace(['[', ']', '\\', '\r', '\n'], " ");
    let words: Vec<&str> = label.split(space).filter(|one| !one.is_empty()).collect();
    let label = words.join(" ");
    cut(&label, LONGEST_LABEL).trim_end().to_owned()
}

/// The record of a selection and the link that goes into the message; none for a selection of
/// blank lines. `id` is new and random.
#[must_use]
pub fn record(
    terminal: &str,
    name: &str,
    selection: &Selection,
    id: &str,
) -> Option<(String, Value)> {
    let text = words(&selection.text)?;
    let (start, end) = lines(selection);
    // A terminal can be named for what a program in it runs.
    let name = &visible(name);
    let label = label(name, (start, end));
    let context = format!("terminal_{id}");
    let link = format!("[{label}](t3-context://v1/terminal/{context})");
    let text = if text.encode_utf16().count() > LONGEST_TEXT {
        let kept = cut(&text, LONGEST_TEXT - CUT.encode_utf16().count());
        format!("{kept}{CUT}")
    } else {
        text
    };
    let record = json!({
        "version": 1,
        "contextId": context,
        "kind": "terminal",
        "label": label,
        "terminalId": terminal,
        "terminalLabel": name,
        "lineStart": start,
        "lineEnd": end,
        "text": text,
    });
    Some((link, record))
}

#[cfg(test)]
mod tests;
