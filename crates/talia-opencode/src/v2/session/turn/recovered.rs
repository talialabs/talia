//! What this server's own tools showed from inside a Code Mode script
//! (`openCodeCodeModeHtmlRenders`, `openCodeCodeModeSentMessages` and
//! `stripOpenCodeReturnedSentMessage`). The script reports each call with its
//! input and no result, so a page or a sent message is found by that input.

use std::collections::HashSet;

use serde_json::{Map, Value, json};
use talia_timeline::{compact_dynamic_output, compact_own_output, tool_attachment_id};

use super::Turn;
use crate::session::Out;

const HTML_RENDER: &str = "html_render";
const SEND_TO_USER: &str = "send_to_user";

/// The script's calls of `tool` that completed, each with its place.
fn calls<'a>(
    metadata: &'a Value,
    server: &str,
    tool: &str,
) -> Vec<(usize, &'a Map<String, Value>)> {
    let wanted = format!("{server}.{tool}");
    let all = metadata["toolCalls"].as_array().into_iter().flatten();
    all.enumerate()
        .filter(|(_, call)| call["tool"] == wanted.as_str() && call["status"] == "completed")
        .filter_map(|(index, call)| Some((index, call["input"].as_object()?)))
        .collect()
}

/// What a call recovered, shown as an item of its own.
struct Recovered {
    index: usize,
    id: String,
    tool: &'static str,
    input: Value,
    output: Value,
}

/// What one call's result brings out of it.
#[derive(Default)]
pub(super) struct Shown {
    server: String,
    messages: Vec<Recovered>,
    sent: HashSet<String>,
}

impl Turn {
    /// The messages the script sent the user, found before its own item is
    /// made: that one must not repeat them.
    pub(super) fn sent_messages(&mut self, id: &str, result: &Value) -> Shown {
        let mut shown = Shown {
            server: crate::v2::rules::mcp_server_name(self.tools_thread.as_str()),
            ..Shown::default()
        };
        for (index, input) in calls(&result["metadata"], &shown.server, SEND_TO_USER) {
            let message = format!("{id}:{SEND_TO_USER}:{index}");
            let found = match self.taken_messages.get(&message) {
                Some(taken) => taken.clone(),
                None => {
                    let taken = self
                        .mcp
                        .take_tool_result(&self.tools_thread, SEND_TO_USER, input, None)
                        .and_then(|output| compact_own_output(&output, SEND_TO_USER))
                        .filter(|output| output.get("isError").is_none())
                        .and_then(|output| output["sentMessage"].as_str().map(str::to_owned));
                    self.taken_messages.insert(message.clone(), taken.clone());
                    taken
                }
            };
            if let Some(text) = found {
                shown.sent.insert(text.clone());
                shown.messages.push(Recovered {
                    index,
                    id: message,
                    tool: SEND_TO_USER,
                    input: json!({ "message": text }),
                    output: json!({ "sentMessage": text }),
                });
            }
        }
        shown
    }

    /// The pages the script published, and then everything recovered from it
    /// in the order it was called. `item` is the script's own.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn recovered(
        &mut self,
        out: &mut Out,
        id: &str,
        item: &Map<String, Value>,
        result: &Value,
        shown: Shown,
        started: talia_model::Timestamp,
    ) {
        let returned = (item.get("type") == Some(&json!("dynamic_tool")))
            .then(|| {
                let name = item.get("toolName").and_then(Value::as_str);
                tool_attachment_id(name, item.get("output"))
            })
            .flatten();
        let mut all = shown.messages;
        for (index, input) in calls(&result["metadata"], &shown.server, HTML_RENDER) {
            let call = format!("{id}:{HTML_RENDER}:{index}");
            if !self.taken_pages.insert(call.clone()) {
                continue;
            }
            let Some(page) = self.mcp.take_html_render(&self.tools_thread, input, None) else {
                continue;
            };
            if page["attachmentId"].as_str() == returned.as_deref() {
                continue;
            }
            let mut input = Map::new();
            for key in ["title", "height"] {
                if let Some(value) = page.get(key) {
                    input.insert(key.to_owned(), value.clone());
                }
            }
            all.push(Recovered {
                index,
                id: call,
                tool: HTML_RENDER,
                input: Value::Object(input),
                output: json!({ "htmlRender": page }),
            });
        }
        all.sort_by_key(|found| found.index);
        for found in all {
            let now = out.now;
            self.node(out, &found.id, "tool_call", "completed", started, Some(now));
            let mut item = self.base(out, &found.id, "completed", started, Some(now));
            item.insert("type".to_owned(), json!("dynamic_tool"));
            item.insert(
                "toolName".to_owned(),
                json!(format!("t3-code.{}", found.tool)),
            );
            item.insert("input".to_owned(), found.input);
            item.insert("output".to_owned(), found.output);
            out.item(Value::Object(item));
        }
    }
}

/// The script's output without the messages that show as items of their own.
pub(super) fn without_sent(name: &str, output: &str, shown: &Shown) -> Option<String> {
    let whole = || Some(output.to_owned());
    if shown.sent.is_empty() || name != "execute" && !name.ends_with(SEND_TO_USER) {
        return whole();
    }
    let returned = compact_dynamic_output(&json!(output), None)
        .filter(|compact| compact.get("isError").is_none())
        .and_then(|compact| compact["sentMessage"].as_str().map(str::to_owned));
    if returned.is_none_or(|text| !shown.sent.contains(&text)) {
        return whole();
    }
    match strip_text(output, &shown.sent, 0) {
        Some(stripped) => stripped,
        None => whole(),
    }
}

/// `stripSentMessageFromJsonText`. `None`: nothing to change; `Some(None)`:
/// nothing is left.
fn strip_text(text: &str, sent: &HashSet<String>, depth: u8) -> Option<Option<String>> {
    let trimmed = talia_prims::js::trim(text);
    if depth >= 4 || !trimmed.starts_with(['{', '[', '"']) {
        return None;
    }
    match serde_json::from_str::<Value>(trimmed).ok()? {
        Value::String(inner) => {
            let inner = strip_text(&inner, sent, depth + 1)?;
            Some(inner.map(|inner| talia_json::stringify(&Value::String(inner))))
        }
        parsed => {
            let stripped = strip_value(&parsed, sent, depth + 1)?;
            Some(stripped.map(|value| talia_json::stringify(&value)))
        }
    }
}

/// `stripSentMessageFromValue`, answering as [`strip_text`] does.
fn strip_value(value: &Value, sent: &HashSet<String>, depth: u8) -> Option<Option<Value>> {
    let fields = match value {
        Value::Array(entries) => {
            let mut changed = false;
            let next: Vec<Value> = entries
                .iter()
                .filter_map(|entry| match strip_value(entry, sent, depth) {
                    Some(stripped) => {
                        changed = true;
                        stripped
                    }
                    None => Some(entry.clone()),
                })
                .collect();
            return changed.then(|| (!next.is_empty()).then_some(Value::Array(next)));
        }
        Value::Object(fields) => fields,
        _ => return None,
    };
    if fields.get("type") == Some(&json!("text"))
        && let Some(text) = fields.get("text").and_then(Value::as_str)
    {
        let stripped = strip_text(text, sent, depth)?;
        let others = fields.keys().any(|key| key != "type" && key != "text");
        if stripped.is_none() && !others {
            return Some(None);
        }
        let mut fields = fields.clone();
        fields.insert("text".to_owned(), stripped.unwrap_or_default().into());
        return Some(Some(Value::Object(fields)));
    }
    let mut changed = false;
    let mut kept = Map::new();
    for (key, entry) in fields {
        if key == "sentMessage" && entry.as_str().is_some_and(|text| sent.contains(text)) {
            changed = true;
            continue;
        }
        let envelope = ["structuredContent", "result", "content"].contains(&key.as_str());
        let stripped = envelope
            .then(|| match entry.as_str() {
                Some(text) => strip_text(text, sent, depth + 1).map(|it| it.map(Value::String)),
                None => strip_value(entry, sent, depth),
            })
            .flatten();
        match stripped {
            Some(stripped) => {
                changed = true;
                if let Some(stripped) = stripped {
                    kept.insert(key.clone(), stripped);
                }
            }
            None => {
                kept.insert(key.clone(), entry.clone());
            }
        }
    }
    changed.then(|| (!kept.is_empty()).then_some(Value::Object(kept)))
}
