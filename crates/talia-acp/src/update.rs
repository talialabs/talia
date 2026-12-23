//! What a `session/update` says: `parseSessionUpdateEvent`.

use serde_json::{Value, json};

use crate::js::{Object, filled, head, object, put, text, trimmed};
use crate::model::{CallStatus, MAX_CONTENT_TEXT, ToolCall, content_text, tool_call};
use crate::prompt::strip_instructions;

#[derive(Debug, Clone, PartialEq)]
pub enum Update {
    ModeChanged(String),
    ConfigOptions(Value),
    Commands(Vec<Value>),
    Plan {
        id: String,
        plan: Plan,
        /// A list of version 1's `plan`, which has no name: the turn's own.
        /// One with a `planId` is the session's (`emitPlan`).
        turns_own: bool,
    },
    ToolCall(Box<ToolCall>),
    /// One more piece of a call's content (version 2).
    Content {
        id: String,
        content: Value,
    },
    Text {
        message_id: Option<String>,
        text: String,
    },
    Thought {
        message_id: Option<String>,
        text: String,
    },
    /// A whole message of version 2, which replaces what its id has said.
    Message {
        speaker: Speaker,
        message_id: String,
        text: String,
    },
    /// `usedTokens`, `maxTokens` and `cost`.
    Usage(Object),
    SessionInfo(Object),
    Notice {
        severity: String,
        title: String,
        description: Option<String>,
    },
    Unknown(String),
}

/// Whose message an [`Update::Message`] is.
#[derive(Debug, Clone, PartialEq)]
pub enum Speaker {
    /// With the content as it came, which tells the echo of a prompt.
    User(Value),
    Agent,
    Thought,
}

/// What a whole message says. It says nothing without `content`; `null`
/// clears what was said.
fn whole_message(update: &Object, kind: &str) -> Option<Update> {
    let content = update.get("content")?;
    let message_id = text(update, "messageId")?.to_owned();
    let blocks = match content {
        Value::Null => &[][..],
        Value::Array(blocks) => blocks,
        _ => return None,
    };
    let shown = blocks.iter().filter_map(|block| {
        if kind != "user_message" {
            return content_text(block);
        }
        // Stripped before it is cut: the cut can drop the closing tag of the
        // instructions.
        let typed = object(Some(block)).filter(|block| text(block, "type") == Some("text"));
        let shown = match typed.and_then(|block| text(block, "text")) {
            Some(written) => head(strip_instructions(written), MAX_CONTENT_TEXT),
            None => strip_instructions(&content_text(block)?).to_owned(),
        };
        (!shown.is_empty()).then_some(shown)
    });
    let speaker = match kind {
        "user_message" => Speaker::User(content.clone()),
        "agent_message" => Speaker::Agent,
        _ => Speaker::Thought,
    };
    Some(Update::Message {
        speaker,
        message_id,
        text: shown.collect::<Vec<_>>().join("\n"),
    })
}

#[derive(Debug, Clone, PartialEq)]
pub enum Plan {
    Items(Vec<(String, &'static str)>),
    Markdown(String),
    File(String),
    Unknown(String),
    Removed,
}

fn plan_status(status: Option<&Value>) -> &'static str {
    match status.and_then(Value::as_str) {
        Some("completed") => "completed",
        Some("cancelled") => "cancelled",
        Some("in_progress" | "inProgress") => "inProgress",
        _ => "pending",
    }
}

fn plan_items(entries: &[Value]) -> Plan {
    let steps = entries.iter().enumerate().filter_map(|(index, entry)| {
        let content = entry.get("content")?.as_str()?;
        let step = filled(content).map_or_else(|| format!("Step {}", index + 1), str::to_owned);
        Some((step, plan_status(entry.get("status"))))
    });
    Plan::Items(steps.collect())
}

fn plan_of(plan: &Object) -> Plan {
    match text(plan, "type") {
        Some("items") if plan.get("entries").is_some_and(Value::is_array) => {
            let entries = plan.get("entries").and_then(Value::as_array);
            plan_items(entries.map_or(&[], Vec::as_slice))
        }
        Some("markdown") if text(plan, "content").is_some() => {
            Plan::Markdown(text(plan, "content").unwrap_or("").to_owned())
        }
        Some("file") if text(plan, "uri").is_some() => {
            Plan::File(text(plan, "uri").unwrap_or("").to_owned())
        }
        other => Plan::Unknown(other.unwrap_or("").to_owned()),
    }
}

/// The current mode in a list of config options.
#[must_use]
pub fn mode_of_config(options: &Value) -> Option<String> {
    let option = options
        .as_array()?
        .iter()
        .find(|option| option["category"] == "mode" && option["type"] == "select")?;
    let listed = option["options"].as_array()?.iter().any(|entry| {
        let options = entry["options"].as_array();
        options.map_or_else(|| usable(entry), |options| options.iter().any(usable))
    });
    filled(option["currentValue"].as_str()?)
        .filter(|_| listed)
        .map(str::to_owned)
}

fn usable(option: &Value) -> bool {
    trimmed(option.get("value")).is_some() && trimmed(option.get("name")).is_some()
}

fn compaction(update: &Object, status: &str, raw_output: Option<Value>) -> Option<ToolCall> {
    let id = text(update, "compactionId")?;
    let mut call = Object::new();
    call.insert(
        "toolCallId".to_owned(),
        json!(format!("acp-compaction:{id}")),
    );
    call.insert("title".to_owned(), json!("Compact context"));
    call.insert("kind".to_owned(), json!("think"));
    call.insert("status".to_owned(), json!(status));
    put(&mut call, "rawOutput", raw_output);
    put(&mut call, "_meta", update.get("_meta").cloned());
    tool_call(&call, None)
}

/// What one notification says.
#[must_use]
pub fn parse(params: &Object) -> Vec<Update> {
    let Some(update) = object(params.get("update")) else {
        return Vec::new();
    };
    let kind = text(update, "sessionUpdate").unwrap_or("");
    let one = |event: Option<Update>| event.into_iter().collect();
    let boxed = |call: Option<ToolCall>| call.map(|call| Update::ToolCall(Box::new(call)));
    match kind {
        "config_option_update" => {
            let options = update.get("configOptions").cloned().unwrap_or(json!([]));
            let mode = mode_of_config(&options).map(Update::ModeChanged);
            mode.into_iter()
                .chain([Update::ConfigOptions(options)])
                .collect()
        }
        "available_commands_update" => {
            let commands = update.get("availableCommands").and_then(Value::as_array);
            vec![Update::Commands(commands.cloned().unwrap_or_default())]
        }
        "current_mode_update" => {
            let mode = trimmed(update.get("currentModeId"));
            one(mode.map(|mode| Update::ModeChanged(mode.to_owned())))
        }
        "plan" => {
            let entries = update.get("entries").and_then(Value::as_array);
            let plan = plan_items(entries.map_or(&[], Vec::as_slice));
            vec![Update::Plan {
                id: "legacy".to_owned(),
                plan,
                turns_own: true,
            }]
        }
        "plan_update" => one(object(update.get("plan")).and_then(|plan| {
            let id = trimmed(plan.get("planId"))?.to_owned();
            Some(Update::Plan {
                id,
                plan: plan_of(plan),
                turns_own: false,
            })
        })),
        "plan_removed" => one(trimmed(update.get("planId")).map(|id| Update::Plan {
            id: id.to_owned(),
            plan: Plan::Removed,
            turns_own: false,
        })),
        "tool_call" => one(boxed(tool_call(update, Some(CallStatus::Pending)))),
        "tool_call_update" => one(boxed(tool_call(update, None))),
        kind @ ("agent_message_chunk" | "agent_thought_chunk") => {
            let shown = update.get("content").and_then(content_text);
            one(shown.filter(|shown| !shown.is_empty()).map(|shown| {
                let message_id = self::text(update, "messageId")
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned);
                match kind {
                    "agent_message_chunk" => Update::Text {
                        message_id,
                        text: shown,
                    },
                    _ => Update::Thought {
                        message_id,
                        text: shown,
                    },
                }
            }))
        }
        "compaction_update" => {
            let status = match text(update, "status") {
                Some("completed") => "completed",
                Some("failed" | "cancelled") => "failed",
                _ => "inProgress",
            };
            let summary = update.get("summary").map(|summary| {
                let blocks = summary.as_array().map_or(&[][..], Vec::as_slice);
                let texts = blocks.iter().filter_map(content_text);
                let texts: Vec<String> = texts.filter(|text| !text.is_empty()).collect();
                let joined = texts.join("\n");
                if joined.is_empty() {
                    Value::Null
                } else {
                    json!(joined)
                }
            });
            let call = compaction(update, status, summary).map(|mut call| {
                put(
                    &mut call.data,
                    "compactionError",
                    update.get("error").cloned(),
                );
                call
            });
            one(boxed(call))
        }
        "compaction_summary_chunk" => {
            let text = update
                .get("content")
                .and_then(content_text)
                .map(Value::from);
            one(boxed(compaction(update, "inProgress", text)))
        }
        "usage_update" => {
            let mut usage = Object::new();
            put(&mut usage, "usedTokens", update.get("used").cloned());
            let size = update.get("size").filter(|size| size.as_f64() > Some(0.0));
            put(&mut usage, "maxTokens", size.cloned());
            if let Some(cost) = object(update.get("cost")) {
                let currency = head(trimmed(cost.get("currency")).unwrap_or(""), 32);
                if !currency.is_empty() {
                    let amount = cost.get("amount").cloned().unwrap_or(Value::Null);
                    usage.insert(
                        "cost".to_owned(),
                        json!({"amount": amount, "currency": currency}),
                    );
                }
            }
            vec![Update::Usage(usage)]
        }
        "session_info_update" => {
            let mut info = Object::new();
            for (key, max) in [("title", 1024), ("updatedAt", 128)] {
                match update.get(key) {
                    Some(Value::Null) => {
                        info.insert(key.to_owned(), Value::Null);
                    }
                    value => put(&mut info, key, trimmed(value).map(|text| head(text, max))),
                }
            }
            vec![Update::SessionInfo(info)]
        }
        "notice" => one(trimmed(update.get("title")).map(|title| {
            let limited = |key: &str, max| trimmed(update.get(key)).map(|text| head(text, max));
            Update::Notice {
                severity: limited("severity", 64).unwrap_or_else(|| "info".to_owned()),
                title: head(title, 1024),
                description: limited("description", 4096),
            }
        })),
        kind @ ("user_message" | "agent_message" | "agent_thought") => {
            one(whole_message(update, kind))
        }
        "tool_call_content_chunk" => one(text(update, "toolCallId").and_then(|id| {
            let content = update.get("content")?.clone();
            let id = id.to_owned();
            Some(Update::Content { id, content })
        })),
        "user_message_chunk"
        | "state_update"
        | "terminal_update"
        | "terminal_output_chunk"
        | "prompt_suggestions_update" => Vec::new(),
        other => {
            let name = head(filled(other).unwrap_or("unknown"), 128);
            vec![Update::Unknown(name)]
        }
    }
}
