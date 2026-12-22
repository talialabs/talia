//! The answers of the server's own tools, for an agent that reports only a
//! summary of them (the MCP part of `emitTool` in `adapter.ts`). The MCP
//! endpoint keeps what each tool answered; here a call takes its own.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::{Map, Value, json};
use talia_model::ThreadId;
use talia_provider::McpSessions;
use talia_timeline::{compact_dynamic_output, compact_own_output};

use crate::item::mcp_output;
use crate::model::{McpIdentity, ToolCall, is_own_identity, own_known};

const PAGE_TOOL: &str = "html_render";
/// `MAX_RECOVERED_IMAGE_CHARS_PER_TURN`: past this, recovered screenshots
/// keep their details only.
const MAX_IMAGE_CHARS: usize = 32 * 1024 * 1024;

/// What a call is being shown as.
pub(super) struct Shown<'a> {
    pub call: &'a ToolCall,
    /// The call as it was before this update.
    pub previous: Option<&'a ToolCall>,
    pub status: &'a str,
    /// The agent said so, and the turn's end did not.
    pub from_agent: bool,
}

/// An output to show in place of the agent's.
pub(super) struct Replaced {
    pub output: Value,
    /// Later updates of the call are compared with it.
    pub keep: bool,
}

/// What one turn took.
pub(super) struct Recovery {
    mcp: Arc<McpSessions>,
    thread_id: ThreadId,
    /// What a call was found to have answered, by call, tool and input.
    claimed: HashMap<String, Value>,
    taken: HashSet<String>,
    /// Calls that failed: they take nothing by their input alone.
    blocked: HashSet<String>,
    asked: HashSet<String>,
    image_chars: usize,
}

fn failed(output: Option<&Value>) -> bool {
    let compact = output.and_then(|output| compact_dynamic_output(output, None));
    compact.is_some_and(|compact| compact["isError"] == true)
}

fn page_of(output: Option<&Value>) -> Option<Value> {
    let compact = compact_dynamic_output(output?, None)?;
    if compact["isError"] == true {
        return None;
    }
    compact.get("htmlRender").cloned()
}

/// An error with the flag an unwrapped result would lose.
fn as_error(output: Option<Value>) -> Value {
    match output {
        None => json!({ "isError": true }),
        Some(Value::Array(content)) => json!({ "isError": true, "content": content }),
        Some(Value::Object(mut fields)) => {
            fields.insert("isError".to_owned(), Value::Bool(true));
            Value::Object(fields)
        }
        Some(Value::Null) => {
            json!({ "isError": true, "content": [{ "type": "text", "text": "null" }] })
        }
        Some(Value::String(text)) => {
            json!({ "isError": true, "content": [{ "type": "text", "text": text }] })
        }
        Some(other) => {
            let text = talia_json::stringify(&other);
            json!({ "isError": true, "content": [{ "type": "text", "text": text }] })
        }
    }
}

impl Recovery {
    pub fn new(mcp: Arc<McpSessions>, thread_id: ThreadId) -> Self {
        Self {
            mcp,
            thread_id,
            claimed: HashMap::new(),
            taken: HashSet::new(),
            blocked: HashSet::new(),
            asked: HashSet::new(),
            image_chars: 0,
        }
    }

    pub fn output(&mut self, identity: &McpIdentity, shown: &Shown<'_>) -> Option<Replaced> {
        let tool = is_own_identity(identity)
            .then(|| own_known(&identity.tool))
            .flatten()?;
        let data = &shown.call.data;
        let raw_input = data.get("rawInput").and_then(Value::as_object);
        let input: Map<String, Value> = identity
            .input
            .as_ref()
            .or_else(|| raw_input?.get("arguments")?.as_object())
            .or(raw_input)
            .cloned()
            .unwrap_or_default();
        let raw = data.get("rawOutput");
        let output = raw.map(mcp_output);
        let result = raw.and_then(|raw| raw.get("result"));
        let is_error = failed(output.as_ref()) || failed(result);
        let completed = shown.status == "completed";
        if tool == PAGE_TOOL {
            return self.page(&input, output, is_error, shown);
        }
        let key = format!(
            "{}\0{tool}\0{}",
            shown.call.id,
            talia_json::stringify(&Value::Object(input.clone()))
        );
        if completed && is_error {
            let output = if failed(output.as_ref()) {
                output.unwrap_or(Value::Null)
            } else if let Some(result) =
                result.filter(|result| result.is_object() && failed(Some(result)))
            {
                result.clone()
            } else {
                as_error(output)
            };
            self.blocked.insert(key.clone());
            self.claimed.insert(key.clone(), output.clone());
            self.drain(&key, tool, &input, Some(&output));
            return Some(Replaced {
                output,
                keep: false,
            });
        }
        if shown.status == "failed" {
            // It may have finished on the server before the agent lost the
            // answer.
            self.blocked.insert(key.clone());
            self.drain(&key, tool, &input, output.as_ref());
            return None;
        }
        if !completed {
            return None;
        }
        let reported = output
            .as_ref()
            .and_then(|output| compact_own_output(output, tool));
        if let Some(reported) = reported {
            self.claimed.insert(key.clone(), reported.clone());
            if !self.taken.contains(&key) {
                let thread = &self.thread_id;
                if self
                    .mcp
                    .take_tool_result(thread, tool, &input, Some(&reported))
                    .is_some()
                {
                    self.taken.insert(key);
                }
            }
            return None;
        }
        let mut found = self.claimed.get(&key).cloned();
        if found.is_none()
            && shown.from_agent
            && !self.blocked.contains(&key)
            && self.asked.insert(key.clone())
        {
            let thread = &self.thread_id;
            let taken = self.mcp.take_tool_result(thread, tool, &input, None);
            if let Some(taken) = taken {
                self.taken.insert(key.clone());
                found = Some(self.within_image_budget(taken));
            }
        }
        let output = found?;
        self.claimed.insert(key, output.clone());
        Some(Replaced {
            output,
            keep: false,
        })
    }

    /// Takes the kept answer of a failed call. Only a call that says what
    /// failed takes one, so that a bare failure does not take a sibling's.
    fn drain(&mut self, key: &str, tool: &str, input: &Map<String, Value>, output: Option<&Value>) {
        if self.taken.contains(key) {
            return;
        }
        let Some(error) = output.and_then(|output| compact_own_output(output, tool)) else {
            return;
        };
        let thread = &self.thread_id;
        if self
            .mcp
            .take_tool_result(thread, tool, input, Some(&error))
            .is_some()
        {
            self.taken.insert(key.to_owned());
        }
    }

    /// The page of an `html_render` call, which some agents replace with a
    /// summary, also when they say again that it is done.
    fn page(
        &mut self,
        input: &Map<String, Value>,
        output: Option<Value>,
        is_error: bool,
        shown: &Shown<'_>,
    ) -> Option<Replaced> {
        let before = shown.previous.and_then(|call| call.status);
        let over = before.is_some_and(|status| {
            matches!(
                super::turn::status_name(Some(status)),
                "completed" | "failed"
            )
        });
        if shown.status == "failed" || (shown.status == "completed" && is_error) {
            if !over {
                let page = page_of(output.as_ref());
                let thread = &self.thread_id;
                self.mcp.take_html_render(thread, input, page.as_ref());
            }
            return None;
        }
        if shown.status != "completed" {
            return None;
        }
        let thread = &self.thread_id;
        if let Some(page) = page_of(output.as_ref()) {
            self.mcp.take_html_render(thread, input, Some(&page));
            return None;
        }
        let previous = shown.previous.and_then(|call| {
            let output = call.data.get("rawOutput").filter(|value| !value.is_null());
            let output = output.or_else(|| call.data.get("content"));
            page_of(output.map(mcp_output).as_ref())
        });
        let page = previous.or_else(|| self.mcp.take_html_render(thread, input, None))?;
        Some(Replaced {
            output: json!({ "htmlRender": page }),
            keep: true,
        })
    }

    fn within_image_budget(&mut self, mut output: Value) -> Value {
        let Some(blocks) = output.get_mut("content").and_then(Value::as_array_mut) else {
            return output;
        };
        let images = |block: &Value| {
            let data = (block["type"] == "image").then(|| block["data"].as_str());
            data.flatten().map_or(0, str::len)
        };
        let chars: usize = blocks.iter().map(images).sum();
        if self.image_chars + chars <= MAX_IMAGE_CHARS {
            self.image_chars += chars;
            return output;
        }
        for block in blocks {
            if images(block) > 0
                && let Some(block) = block.as_object_mut()
            {
                block.shift_remove("data");
            }
        }
        output
    }
}
