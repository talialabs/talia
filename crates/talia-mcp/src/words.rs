//! What the agent of a thread here reads in an answer: talia's name and its
//! tools' (`talia-agent-names`). The tools answer in upstream's names, which
//! linked environments, command lines and the adapters go by; this is the last
//! step before the answer leaves.
//!
//! Only the server's own words change. What a person or an agent wrote, a file,
//! a diff or a page stays as it is, whatever it says.

use serde_json::Value;
use talia_agent_names::{shown_call, text, texts};

use crate::methods::{CallResult, Refused};

/// The fields of an answer that hold a sentence of the server's.
const OWN_WORDS: [&str; 13] = [
    "detail",
    "next",
    "note",
    "notListed",
    "notes",
    "hint",
    "guide",
    "guidance",
    "instructions",
    "placement",
    "usage",
    "warning",
    "warnings",
];

/// The tools that show what others wrote: a field of theirs may have any name,
/// so only what comes next is the server's.
const SHOWS_OTHERS: [&str; 17] = [
    "t3_thread_read",
    "t3_thread_search",
    "t3_thread_list",
    "t3_thread_wait",
    "t3_pending_request",
    "t3_queue",
    "t3_workflow",
    "task_status",
    "read_issue",
    "list_issues",
    "pull_request_read",
    "pull_request_list",
    "ci_logs",
    "list_scheduled_tasks",
    "preview_snapshot",
    "preview_evaluate",
    "device_screenshot",
];

/// The answer to a call of `tool`, by upstream's name.
pub(crate) fn for_agent(
    tool: &str,
    answered: Result<CallResult, Refused>,
) -> Result<CallResult, Refused> {
    // It speaks of the real T3 Code.
    if tool == "talia_import" {
        return answered;
    }
    let mut result = match answered {
        Ok(result) => result,
        Err(Refused::Unknown(message)) => return Err(Refused::Unknown(owned(&message))),
        Err(Refused::InvalidArguments(message)) => {
            return Err(Refused::InvalidArguments(owned(&message)));
        }
    };
    let change = |value: &mut Value| match result.is_error {
        true => texts(value),
        false => own_words(value, SHOWS_OTHERS.contains(&tool)),
    };
    if let Some(structured) = &mut result.structured {
        change(structured);
    }
    for block in &mut result.content {
        let Some(Value::String(said)) = block.get_mut("text") else {
            continue;
        };
        // Most answers are JSON, also written as text.
        let new = match serde_json::from_str::<Value>(said) {
            Ok(mut value @ (Value::Object(_) | Value::Array(_))) => {
                change(&mut value);
                talia_json::stringify(&value)
            }
            _ if result.is_error => owned(said),
            _ => continue,
        };
        *said = new;
    }
    Ok(result)
}

fn owned(words: &str) -> String {
    text(words).into_owned()
}

fn own_words(value: &mut Value, shows_others: bool) {
    match value {
        Value::Array(values) => values
            .iter_mut()
            .for_each(|value| own_words(value, shows_others)),
        Value::Object(fields) => {
            for (key, value) in fields {
                match value {
                    // How a call of another agent is named, or of its own. Work
                    // in the background without words of its own has it too.
                    Value::String(name) if key == "toolName" || key == "description" => {
                        *name = shown_call(name).into_owned();
                    }
                    Value::String(_) | Value::Array(_)
                        if key == "next" || !shows_others && OWN_WORDS.contains(&key.as_str()) =>
                    {
                        texts(value);
                    }
                    _ => own_words(value, shows_others),
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn what_others_wrote_stays() {
        let mut read = json!({
            "items": [
                {"toolName": "mcp__t3-code__t3_thread_send", "text": "T3 Code and t3_thread_send"},
                {"toolName": "Bash", "note": "in T3 Code"},
                {"toolName": "t3_thread_wait"},
                {"description": "t3_thread_wait"},
                {"description": "use t3_thread_wait"},
            ],
            "next": "Call t3_thread_wait again; T3 wakes you.",
        });
        own_words(&mut read, true);
        assert_eq!(
            read,
            json!({
                "items": [
                    {"toolName": "mcp__talia__thread_send", "text": "T3 Code and t3_thread_send"},
                    {"toolName": "Bash", "note": "in T3 Code"},
                    {"toolName": "thread_wait"},
                    {"description": "thread_wait"},
                    {"description": "use t3_thread_wait"},
                ],
                "next": "Call thread_wait again; talia wakes you.",
            })
        );
    }
}
