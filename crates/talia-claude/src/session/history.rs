//! Where a turn that was cut off is taken up again: what the query runner does
//! for `resume` before it opens a CLI (`ClaudeAdapter.ts:1791-1812`).

use std::collections::HashSet;
use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::Path;

use serde_json::Value;

const INTERRUPTED: &str = "[Request interrupted by user]";
const INTERRUPTED_FOR_TOOL: &str = "[Request interrupted by user for tool use]";
const REJECTED: &str = "The user doesn't want to proceed with this tool use.";

/// The saved conversation up to the message the thread is pinned to. One that
/// is not there leaves nothing.
pub(super) fn until<'a>(messages: &'a [Value], head: Option<&str>) -> &'a [Value] {
    let end = match head {
        None => messages.len(),
        Some(head) => messages
            .iter()
            .position(|message| message["uuid"] == head)
            .map_or(0, |at| at + 1),
    };
    &messages[..end]
}

/// `claudeHistoryEndsOnFailedRequest`: on the reply the CLI writes itself when a
/// request fails.
pub(super) fn ends_on_failed_request(messages: &[Value]) -> bool {
    messages.last().is_some_and(|last| {
        last["type"] == "assistant" && last["message"]["model"] == "<synthetic>"
    })
}

/// `claudeResumeSessionAt`: the message before the rows an interrupt left.
pub(super) fn resume_at(messages: &[Value]) -> Option<&str> {
    let mut end = before_trailing_aborts(messages);
    if end == messages.len() {
        return None;
    }
    // A steer taken during a turn is not a message the CLI can resume at.
    while end > 0 && messages[end - 1]["isQueuedCommand"] == true {
        end -= 1;
    }
    messages.get(end.checked_sub(1)?)?["uuid"].as_str()
}

/// `claudeTranscriptHasUnseenMessages`: whether a terminal's `claude --resume`
/// appended to the session since the process emitted its last message here.
/// Claude writes the file after streaming, so an emitted message may be missing
/// from it, and lines with none before them may all be older than the process:
/// then `None`.
pub(super) fn has_unseen<'a>(
    lines: impl Iterator<Item = &'a str>,
    emitted: &HashSet<String>,
) -> Option<bool> {
    let mut anchored = false;
    let mut unseen = Vec::new();
    for line in lines {
        let Ok(entry) = talia_json::parse(line) else {
            continue;
        };
        let content = &entry["message"]["content"];
        let speaks = match entry["type"].as_str() {
            Some("assistant") => content.is_array(),
            Some("user") => content.is_array() || content.is_string(),
            _ => false,
        };
        let Some(uuid) = entry["uuid"].as_str().filter(|_| speaks) else {
            continue;
        };
        if emitted.contains(uuid) {
            anchored = true;
            unseen.clear();
            continue;
        }
        let aside = ["isSidechain", "isMeta", "isCompactSummary"];
        if !aside.iter().any(|flag| entry[*flag] == true) {
            unseen.push(entry);
        }
    }
    anchored.then(|| before_trailing_aborts(&unseen) > 0)
}

/// How much of a transcript's end is looked at, and then more: a message read
/// whole resets the look, a line can pass 100 KB, and a long terminal exchange
/// pushes the anchor far back.
const TAILS: [u64; 3] = [16 * 1024, 2 * 1024 * 1024, 32 * 1024 * 1024];

/// [`has_unseen`] of the file at `path`. A file that cannot be read, or has no
/// anchor, has nothing unseen.
pub(super) fn missed_messages(path: &Path, emitted: &HashSet<String>) -> bool {
    for length in TAILS {
        let Ok((bytes, whole)) = tail(path, length) else {
            return false;
        };
        let text = String::from_utf8_lossy(&bytes);
        let mut lines: Vec<&str> = text.split('\n').collect();
        // The last piece is empty, or a line Claude is still writing.
        lines.pop();
        // A tail that was cut begins inside a line.
        let lines = lines.into_iter().skip(usize::from(!whole));
        if let Some(missed) = has_unseen(lines, emitted) {
            return missed;
        }
        if whole {
            break;
        }
    }
    false
}

/// The last `length` bytes, and whether they are the whole file.
fn tail(path: &Path, length: u64) -> std::io::Result<(Vec<u8>, bool)> {
    let mut file = File::open(path)?;
    let start = file.metadata()?.len().saturating_sub(length);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(length).read_to_end(&mut bytes)?;
    Ok((bytes, start == 0))
}

fn before_trailing_aborts(messages: &[Value]) -> usize {
    let mut end = messages.len();
    let mut tool_interrupted = false;
    while let Some(message) = end.checked_sub(1).and_then(|at| messages.get(at)) {
        if message["type"] != "user" {
            break;
        }
        let texts: Option<Vec<&str>> = match &message["message"]["content"] {
            Value::String(text) => Some(vec![text]),
            Value::Array(blocks) if !blocks.is_empty() => blocks
                .iter()
                .map(|block| block["text"].as_str().filter(|_| block["type"] == "text"))
                .collect(),
            _ => break,
        };
        let stop = texts.filter(|texts| {
            texts
                .iter()
                .all(|text| [INTERRUPTED, INTERRUPTED_FOR_TOOL].contains(text))
        });
        if let Some(texts) = stop {
            tool_interrupted |= texts.contains(&INTERRUPTED_FOR_TOOL);
        } else if !(tool_interrupted && only_rejected_tools(&message["message"]["content"])) {
            break;
        }
        end -= 1;
    }
    end
}

fn only_rejected_tools(content: &Value) -> bool {
    content.as_array().is_some_and(|blocks| {
        blocks.iter().all(|block| {
            block["type"] == "tool_result"
                && block["is_error"] == true
                && block["content"]
                    .as_str()
                    .is_some_and(|text| text.starts_with(REJECTED))
        })
    })
}
