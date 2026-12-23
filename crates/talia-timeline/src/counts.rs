//! What the redesigned web app is told about a tool call whose output and diff
//! it does not get (`wireProjection.ts` and `toolOutput.ts` of upstream's
//! redesign): the lines a file change added and removed, and how many tests a
//! failed test run counted.

use std::sync::LazyLock;

use regex::{Regex, RegexBuilder};
use serde_json::Value;
use talia_contracts::OrchestrationV2FileChangeDetail as Change;
use talia_prims::js::{slice, trim};

use crate::tool_output::SPACE;

/// How much of the end of a test run's output is searched for its summary.
const SUMMARY_UNITS: i64 = 32_768;

/// Additions and deletions.
pub(crate) type Counts = (u64, u64);

fn pattern(source: &str, ignore_case: bool) -> Option<Regex> {
    RegexBuilder::new(source)
        .case_insensitive(ignore_case)
        .unicode(false)
        // `^` and `$` also meet a carriage return, as in JavaScript.
        .multi_line(true)
        .crlf(true)
        .build()
        .ok()
}

/// JavaScript's `\S`.
const NOT_SPACE: &str = "(?u:[^\\t\\n\\x0B\\x0C\\r \\u{a0}\\u{1680}\\u{2000}-\\u{200a}\\u{2028}\\u{2029}\\u{202f}\\u{205f}\\u{3000}\\u{feff}])";

/// `TEST_COMMAND_PATTERN`.
static TEST_COMMAND: LazyLock<Option<Regex>> = LazyLock::new(|| {
    let source = format!(
        r"(?:\A|{SPACE}|[;&|(/])(?:vitest|jest|pytest|mocha|ava|rspec|phpunit|ctest|playwright{SPACE}+test|(?:bun|deno|go|cargo|dotnet|mix|swift|npm|pnpm|yarn|vp){SPACE}+(?:run{SPACE}+)?test(?::{NOT_SPACE}+)?|(?:npm|pnpm|yarn|bun){SPACE}+(?:run{SPACE}+)?t(?:est)?)(?:\z|{SPACE}|[;&|)])"
    );
    pattern(&source, true)
});

/// The summaries of the common runners, the first that matches decides.
static SUMMARIES: LazyLock<Option<[Regex; 4]>> = LazyLock::new(|| {
    Some([
        pattern(
            &format!(r"^{SPACE}*Tests?:?{SPACE}+([0-9]+){SPACE}+failed\b"),
            true,
        )?,
        pattern(&format!(r"^{SPACE}*([0-9]+){SPACE}+fail\b"), false)?,
        pattern(
            r"\btest result: FAILED\.(?u:[^\n])*?\b([0-9]+) failed\b",
            true,
        )?,
        pattern(
            &format!(r"^=+(?u:[^\n])*?\b([0-9]+) failed\b(?u:[^\n])*=+{SPACE}*$"),
            false,
        )?,
    ])
});

static GO_FAILURE: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(&format!(r"^{SPACE}*--- FAIL: "), false));

/// `countFailedTests` of a command that runs tests (`commandRunsTests`).
pub(crate) fn failed_tests(command: &str, output: &str) -> Option<u64> {
    if !TEST_COMMAND.as_ref()?.is_match(command) {
        return None;
    }
    let output = slice(output, -SUMMARY_UNITS, None);
    let summaries = SUMMARIES.as_ref()?;
    if let Some(found) = summaries.iter().find_map(|each| each.captures(&output)) {
        // JavaScript's safe integers end at 2^53.
        let count: u64 = found.get(1)?.as_str().parse().ok()?;
        return (count > 0 && count < 1 << 53).then_some(count);
    }
    let go = GO_FAILURE.as_ref()?.find_iter(&output).count() as u64;
    (go > 0).then_some(go)
}

/// `countTextLines`.
fn text_lines(text: &str) -> u64 {
    if text.is_empty() {
        return 0;
    }
    let lines = text.split('\n').count() as u64;
    lines - u64::from(text.ends_with('\n'))
}

/// Whether a line starts a hunk (`/^@@ /m`).
fn has_hunk(text: &str) -> bool {
    text.split(['\n', '\r', '\u{2028}', '\u{2029}'])
        .any(|line| line.starts_with("@@ "))
}

/// `countPatchLines`: the `+` and `-` lines of a unified diff.
fn patch_lines(diff: &str) -> Counts {
    let (mut added, mut removed, mut in_hunk) = (0, 0, false);
    for line in diff.split('\n') {
        if line.starts_with("diff ") {
            in_hunk = false;
        } else if line.starts_with("@@") {
            in_hunk = true;
        } else if !in_hunk && (line.starts_with("+++") || line.starts_with("---")) {
        } else if line.starts_with('+') {
            added += 1;
        } else if line.starts_with('-') {
            removed += 1;
        }
    }
    (added, removed)
}

/// `countStructuredPatchLines`: the hunks' `lines` of the JSON Claude answers
/// an edit with, found without reading the whole original file it also holds.
fn structured_lines(json: &str) -> Option<Counts> {
    let key = json.find("\"structuredPatch\":")?;
    let start = key + json[key..].find('[')?;
    let bytes = json.as_bytes();
    let (mut added, mut removed, mut lines, mut depth) = (0, 0, 0u64, 0i64);
    let mut at = start;
    while at < bytes.len() {
        match bytes[at] {
            b'"' => {
                // Strings at depth 3 are the elements of a hunk's `lines`.
                if depth == 3 {
                    match bytes.get(at + 1) {
                        Some(b'+') => added += 1,
                        Some(b'-') => removed += 1,
                        _ => {}
                    }
                    lines += 1;
                }
                at += 1;
                while at < bytes.len() && bytes[at] != b'"' {
                    at += if bytes[at] == b'\\' { 2 } else { 1 };
                }
            }
            b'[' | b'{' => depth += 1,
            b']' | b'}' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
        at += 1;
    }
    (lines > 0).then_some((added, removed))
}

/// The lines of a text; none of an empty one.
fn split(text: &str) -> Vec<&str> {
    match text.is_empty() {
        true => Vec::new(),
        false => text.split('\n').collect(),
    }
}

/// `countReplacementLines`: the lines outside the unchanged head and tail.
fn replacement_lines(old: &str, new: &str) -> Counts {
    let (before, after) = (split(old), split(new));
    let head = before
        .iter()
        .zip(&after)
        .take_while(|(a, b)| a == b)
        .count();
    let tail = before[head..]
        .iter()
        .rev()
        .zip(after[head..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    (
        (after.len() - head - tail) as u64,
        (before.len() - head - tail) as u64,
    )
}

/// `fileChangeLineCounts`, for a provider that gives a diff without counts.
pub(crate) fn file_change(
    diff: Option<&str>,
    old: Option<&str>,
    new: Option<&str>,
    changes: Option<&[Change]>,
) -> Option<Counts> {
    // Codex reports the contents of an added or deleted file as they are.
    if let Some(text) = diff
        && let Some([only]) = changes
        && !has_hunk(text)
    {
        match only.operation.as_str() {
            "add" => return Some((text_lines(text), 0)),
            "delete" => return Some((0, text_lines(text))),
            _ => {}
        }
    }
    if let Some(diff) = diff.map(trim).filter(|diff| !diff.is_empty()) {
        if !diff.starts_with('{') {
            return has_hunk(diff).then(|| patch_lines(diff));
        }
        if let Some(counts) = structured_lines(diff) {
            return Some(counts);
        }
        if !diff.starts_with("{\"type\":\"create\"") {
            return None;
        }
        let parsed: Value = serde_json::from_str(diff).ok()?;
        return Some((text_lines(parsed["content"].as_str()?), 0));
    }
    (old.is_some() || new.is_some())
        .then(|| replacement_lines(old.unwrap_or_default(), new.unwrap_or_default()))
}
