//! The part of a dead process's stderr that says why (`_internal/stdio.ts`).

use std::sync::LazyLock;

use regex::Regex;
use talia_prims::js;

const TAIL_MAX: usize = 8_192;
const EXCERPT_MAX: usize = 512;

fn pattern(text: &str) -> Regex {
    Regex::new(text).expect("a pattern")
}

/// Keeps the last 8192 UTF-16 units.
pub fn append(tail: &mut String, chunk: &str) {
    tail.push_str(chunk);
    let excess = js::utf16_len(tail).saturating_sub(TAIL_MAX);
    if excess == 0 {
        return;
    }
    let mut dropped = 0;
    let cut = tail
        .char_indices()
        .find(|(_, c)| {
            let done = dropped >= excess;
            dropped += c.len_utf16();
            done
        })
        .map_or(tail.len(), |(at, _)| at);
    tail.drain(..cut);
}

/// Without colour codes and other terminal control sequences
/// (`util.stripVTControlCharacters`).
fn strip_controls(text: &str) -> String {
    static CONTROLS: LazyLock<Regex> = LazyLock::new(|| {
        pattern(
            "[\u{1b}\u{9b}][\\[\\]()#;?]*(?:(?:(?:(?:;[-a-zA-Z\\d/#&.:=?%@~_]+)*|[a-zA-Z\\d]+(?:;[-a-zA-Z\\d/#&.:=?%@~_]*)*)?(?:\u{7}|\u{1b}\\\\|\u{9c}))|(?:(?:\\d{1,4}(?:;\\d{0,4})*)?[\\dA-PR-TZcf-nq-uy=><~]))",
        )
    });
    CONTROLS.replace_all(text, "").into_owned()
}

/// Node launchers print the error between a source excerpt and stack frames, so
/// the last line that names an error counts more than the last line.
pub fn excerpt(tail: &str) -> Option<String> {
    static ERROR: LazyLock<Regex> =
        LazyLock::new(|| pattern(r"(?i)^(?:[a-z]*error|fatal)(?: ?\[[^\]]+\])?:\s*\S"));
    static SUMMARY: LazyLock<Regex> = LazyLock::new(|| {
        pattern(r"(?i)(?-u:\b)(?:exit status|exit code|exited with code)\s+[0-9]+\.?$")
    });
    static NOTE: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)^note:\s"));

    let stripped = strip_controls(tail);
    let lines: Vec<String> = stripped
        .split('\n')
        .map(|line| {
            let words = line.split(js::is_js_whitespace);
            let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
            words.join(" ")
        })
        .filter(|line| !line.is_empty())
        .collect();
    let last = lines.len().checked_sub(1)?;
    let error = lines.iter().rposition(|line| ERROR.is_match(line));
    // A Rust panic ends with a note after its cause.
    let cause = lines.iter().rposition(|line| !NOTE.is_match(line));
    let before_note = cause.filter(|cause| *cause < last);
    let at = match error {
        Some(error) if !SUMMARY.is_match(&lines[last]) => error,
        _ => before_note.unwrap_or(last),
    };
    let line = &lines[at];
    // A wrapper prints the failure before its own summary, and a panic prints
    // where it happened on the line before its message.
    let context = if SUMMARY.is_match(line) {
        2
    } else {
        usize::from(before_note == Some(at))
    };
    let excerpt = lines[at.saturating_sub(context)..=at].join(" | ");
    let length = js::utf16_len(&excerpt);
    if length <= EXCERPT_MAX {
        return Some(excerpt);
    }
    let units = i64::try_from(EXCERPT_MAX).unwrap_or(i64::MAX) - 1;
    Some(if excerpt == *line {
        format!("{}…", whole(&excerpt, 0, units))
    } else {
        let start = i64::try_from(length).unwrap_or(i64::MAX) - units;
        format!("…{}", whole(&excerpt, start, i64::MAX))
    })
}

/// The characters that lie wholly between two UTF-16 positions.
fn whole(text: &str, start: i64, end: i64) -> String {
    let mut at = 0_i64;
    text.chars()
        .filter(|c| {
            let from = at;
            at += i64::try_from(c.len_utf16()).unwrap_or(1);
            from >= start && at <= end
        })
        .collect()
}
