//! What a tool answered, kept for adapters whose agents report only a summary
//! of it (`withToolResultCapture` in `McpHttpServer.ts`, and the recording in
//! `HtmlRender.ts`). Every tool's answer passes here.

use std::sync::Arc;

use serde_json::{Map, Value, json};
use talia_provider::{McpSessions, ToolAnswer};

use crate::caller::{Caller, Who};
use crate::registry::Grant;
use crate::tool::ToolOutput;

const HTML_RENDER: &str = "html_render";
/// The tools whose images an adapter may show from the kept answer.
const SCREENSHOTS: [&str; 3] = ["preview_snapshot", "device_screenshot", "html_preview"];
/// `MAX_TOOL_OUTPUT_IMAGES`
const MAX_IMAGES: usize = 8;
/// `MAX_TOOL_OUTPUT_IMAGE_BASE64_LENGTH`: an image of 10 MiB.
const MAX_IMAGE_BASE64: usize = (10 * 1024 * 1024_usize).div_ceil(3) * 4;

/// A call of a thread's agent that is running.
pub(crate) struct Call<'a> {
    sessions: &'a McpSessions,
    grant: Arc<Grant>,
    epoch: u64,
    input: Map<String, Value>,
}

impl<'a> Call<'a> {
    /// `None` for a caller outside a thread.
    pub fn begin(
        sessions: &'a McpSessions,
        caller: &Caller,
        arguments: &Map<String, Value>,
    ) -> Option<Self> {
        let Who::Agent(grant) = &caller.who else {
            return None;
        };
        Some(Self {
            epoch: sessions.tool_result_epoch(&grant.thread_id),
            sessions,
            grant: Arc::clone(grant),
            input: arguments.clone(),
        })
    }

    /// The arguments did not fit: the call failed before the tool.
    pub fn refused(&self, tool: &str) {
        if tool != HTML_RENDER {
            self.record(tool, json!({ "isError": true }));
        }
    }

    fn record(&self, tool: &str, output: Value) {
        self.sessions.record_tool_result(ToolAnswer {
            thread_id: &self.grant.thread_id,
            credential_id: &self.grant.credential_id,
            epoch: self.epoch,
            tool,
            input: &self.input,
            output,
        });
    }

    /// `checked` are the arguments the tool was given, and `answer` what the
    /// agent gets; `None` for a call that failed without one.
    pub fn answered(
        self,
        tool: &str,
        checked: Option<&Map<String, Value>>,
        answer: Option<(&ToolOutput, bool)>,
    ) {
        let thread_id = &self.grant.thread_id;
        let failed = answer.is_none_or(|(_, failed)| failed);
        let structured = answer.and_then(|(output, _)| output.structured.as_ref());
        // Its page is what is asked for again, and only when there is one.
        if tool == HTML_RENDER {
            let page = structured.and_then(|result| result.get("htmlRender"));
            if let (false, Some(page), Some(checked)) = (failed, page, checked) {
                self.sessions
                    .record_html_render(thread_id, checked, page.clone());
            }
            return;
        }
        let images = !failed
            && SCREENSHOTS.contains(&tool)
            && self
                .sessions
                .are_tool_result_images_recovered(&self.grant.instance_id);
        let screenshot = answer
            .filter(|_| images)
            .and_then(|(output, _)| screenshot(output));
        if let Some(output) = screenshot.or_else(|| compact(tool, answer)) {
            self.record(tool, output);
        }
    }
}

/// `compactT3McpToolOutput` of the result as the agent gets it.
fn compact(tool: &str, answer: Option<(&ToolOutput, bool)>) -> Option<Value> {
    let Some((output, failed)) = answer else {
        return Some(json!({ "isError": true }));
    };
    let mut result = Map::new();
    result.insert("content".to_owned(), Value::Array(output.content.clone()));
    if let Some(structured) = &output.structured {
        result.insert("structuredContent".to_owned(), structured.clone());
    }
    result.insert("isError".to_owned(), Value::Bool(failed));
    talia_timeline::compact_own_output(&Value::Object(result), tool)
}

/// `screenshotToolOutput`: the images and details, in the shape an MCP result
/// takes on a tool item.
fn screenshot(output: &ToolOutput) -> Option<Value> {
    let images: Vec<Value> = output
        .content
        .iter()
        .filter(|block| block["type"] == "image")
        .filter(|block| {
            let data = block["data"].as_str();
            data.is_some_and(|data| data.len() <= MAX_IMAGE_BASE64)
        })
        .map(|block| {
            json!({ "type": "image", "mimeType": block["mimeType"], "data": block["data"] })
        })
        .take(MAX_IMAGES)
        .collect();
    let details = output.structured.clone().filter(Value::is_object);
    if images.is_empty() {
        return details;
    }
    let mut result = json!({ "content": images });
    if let Some(details) = details {
        result["structuredContent"] = details;
    }
    Some(result)
}
