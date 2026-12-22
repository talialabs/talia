//! Where a turn that was cut off is taken up again: what the query runner does
//! for `resume` before it opens a CLI (`ClaudeAdapter.ts:1791-1812`).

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
