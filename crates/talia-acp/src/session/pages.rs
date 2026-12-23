//! Giving a call of `html_render` its page back when the agent left it out of
//! what it reports (`AcpAdapterV2`): Antigravity puts a summary where the
//! tool's result was. The server kept the page, by what the call was given.

use serde_json::{Value, json};
use talia_timeline::compact_dynamic_output;

use super::turn::{Turn, status_name};
use crate::item;
use crate::js::Object;
use crate::mcp::own_tool;
use crate::model::ToolCall;

/// What the wire keeps of a failed output says so.
fn is_error(output: &Value) -> bool {
    compact_dynamic_output(output, None).is_some_and(|kept| kept["isError"] == true)
}

/// The page a result names (`htmlRenderFromToolItem`).
fn page_in(output: &Value) -> Option<Value> {
    let kept = compact_dynamic_output(output, None)?;
    if kept["isError"] == true {
        return None;
    }
    kept.get("htmlRender").cloned()
}

impl Turn {
    /// Looks after the page of `call`, whose item has the `fields` and the
    /// state `status`. `before` is the call as it was known until this update.
    pub(super) fn keep_page(
        &mut self,
        fields: &mut Object,
        call: &ToolCall,
        before: Option<&ToolCall>,
        status: &str,
    ) {
        let Some(pages) = &self.pages else { return };
        let tool = fields.get("toolName").and_then(Value::as_str);
        if tool.and_then(own_tool) != Some("html_render") {
            return;
        }
        if status != "completed" && status != "failed" {
            return;
        }
        let thread = &self.input.thread_id;
        let input = fields.get("input").and_then(Value::as_object);
        let input = input.cloned().unwrap_or_default();
        let output = fields.get("output");
        let inner = call.data.get("rawOutput").and_then(|raw| raw.get("result"));
        let errored = [output, inner].into_iter().flatten().any(is_error);
        let reported = output.and_then(page_in);
        if status == "failed" || errored {
            // The page may have been shown and its result lost on the way.
            let over = before
                .is_some_and(|call| matches!(status_name(call.status), "completed" | "failed"));
            if !over {
                pages.take_page(thread, &input, reported.as_ref());
            }
            return;
        }
        if let Some(reported) = reported {
            pages.take_page(thread, &input, Some(&reported));
            return;
        }
        // An agent may report a call as completed more than once.
        let had = before.and_then(|call| {
            let data = &call.data;
            let output = data.get("rawOutput").or_else(|| data.get("content"))?;
            page_in(&item::mcp_output(output))
        });
        let Some(page) = had.or_else(|| pages.take_page(thread, &input, None)) else {
            return;
        };
        let output = json!({ "htmlRender": page });
        if let Some(known) = self.tools.get_mut(&call.id) {
            known.data.insert("rawOutput".to_owned(), output.clone());
        }
        fields.insert("output".to_owned(), output);
    }
}
