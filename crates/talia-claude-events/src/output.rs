//! What a tool returned, and the text and patches shown for it.

use serde_json::Value;
use talia_contracts::OrchestrationV2FileOperation;
use talia_prims::js;

use crate::failure::regex;
use crate::frames::{is_true, str_of};
use crate::present::quote_patch_path;

/// `ClaudeNativeToolOutput`.
#[derive(Clone, Debug, Default)]
pub(crate) enum Output {
    #[default]
    None,
    Block(Value),
    /// `tool_use_result`, which the CLI adds beside the block Claude reads.
    Structured {
        value: Value,
        fallback: Option<Value>,
    },
}

/// `claudeMcpCallToolResult`: what Claude Code gives for a call, as MCP's
/// `CallToolResult`.
pub fn call_tool_result(value: &Value) -> Value {
    let content = match value {
        Value::Object(record) => record.get("content"),
        value => Some(value),
    };
    let content = match content {
        Some(Value::String(text)) => serde_json::json!([{ "type": "text", "text": text }]),
        Some(Value::Array(blocks)) => Value::Array(blocks.clone()),
        _ => serde_json::json!([]),
    };
    let mut result = serde_json::json!({ "content": content });
    if let Some(structured) = value.get("structuredContent") {
        result["structuredContent"] = structured.clone();
    }
    if value.get("isError") == Some(&Value::Bool(true)) {
        result["isError"] = Value::Bool(true);
    }
    if let Some(meta) = value.get("_meta") {
        result["_meta"] = meta.clone();
    }
    result
}

/// `jsonStringifyForTool`.
pub(crate) fn json_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        value => talia_json::stringify(value),
    }
}

/// Whether a result shows a picture (`toolOutputImages`).
fn has_images(value: Option<&Value>) -> bool {
    let Some(value) = value else { return false };
    let blocks = match value {
        Value::Array(blocks) => blocks.as_slice(),
        value => match value.get("content") {
            Some(Value::Array(blocks)) => blocks.as_slice(),
            _ => std::slice::from_ref(value),
        },
    };
    blocks.iter().any(|block| {
        if str_of(block, "type") != Some("image") {
            return false;
        }
        let kind = match block.get("source").filter(|source| source.is_object()) {
            Some(source) if str_of(source, "type") == Some("base64") => {
                str_of(source, "media_type")
            }
            Some(_) => None,
            None => str_of(block, "mimeType"),
        };
        kind.is_some_and(|kind| {
            matches!(
                js::to_lower_case(kind).as_str(),
                "image/gif" | "image/jpeg" | "image/png" | "image/webp"
            )
        })
    })
}

/// Text parts of a result joined by lines; the whole as JSON without any.
fn joined_text(output: &Output) -> String {
    let value = output.value();
    let parts = match &value {
        Some(Value::Array(parts)) => Some(parts),
        Some(value) => value.get("content").and_then(Value::as_array),
        None => None,
    };
    let text = parts.map(|parts| {
        parts
            .iter()
            .filter(|part| str_of(part, "type") == Some("text"))
            .filter_map(|part| str_of(part, "text"))
            .collect::<Vec<_>>()
            .join("\n")
    });
    text.filter(|text| !text.is_empty())
        .unwrap_or_else(|| output.text())
}

impl Output {
    /// `claudeNativeToolOutputValue`.
    pub fn value(&self) -> Option<Value> {
        match self {
            Self::None => None,
            Self::Block(value) => Some(value.clone()),
            Self::Structured { value, .. } if has_images(Some(value)) => Some(value.clone()),
            Self::Structured { value, fallback } => {
                let empty = match value {
                    Value::Null => true,
                    Value::Array(items) => items.is_empty(),
                    Value::Object(fields) => fields.is_empty(),
                    _ => false,
                };
                if empty {
                    return fallback.clone();
                }
                if has_images(fallback.as_ref()) {
                    return Some(serde_json::json!({
                        "content": fallback, "structuredContent": value,
                    }));
                }
                Some(value.clone())
            }
        }
    }

    /// `claudeNativeToolOutputText`.
    pub fn text(&self) -> String {
        self.value()
            .map(|value| json_text(&value))
            .unwrap_or_default()
    }

    /// `claudeCommandOutputText`.
    pub fn command_text(&self) -> String {
        let value = self.value().unwrap_or(Value::Null);
        let (stdout, stderr) = (str_of(&value, "stdout"), str_of(&value, "stderr"));
        if stdout.is_none() && stderr.is_none() {
            return self.text();
        }
        let shown = |text: Option<&str>| {
            text.filter(|text| !js::trim(text).is_empty())
                .unwrap_or_default()
                .to_owned()
        };
        let mut text = shown(stdout);
        let errors = shown(stderr);
        // Claude trims the newline at the end of each stream.
        if !text.is_empty() && !errors.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&errors);
        match self {
            Self::Structured {
                fallback: Some(fallback),
                ..
            } if text.is_empty() => Self::Block(fallback.clone()).report(),
            _ => text,
        }
    }

    /// `claudeWebFetchOutputText`.
    pub fn fetched_text(&self) -> String {
        let Self::Structured { fallback, .. } = self else {
            return self.text();
        };
        let value = self.value().unwrap_or(Value::Null);
        if !value.is_object() && !value.is_array() {
            return self.text();
        }
        match (str_of(&value, "result"), fallback) {
            (Some(result), _) => result.to_owned(),
            (None, Some(fallback)) => joined_text(&Self::Block(fallback.clone())),
            (None, None) => self.text(),
        }
    }

    /// `claudeSubagentResultText`: a subagent's report without the notes the
    /// CLI wraps around it for the parent model.
    pub fn report(&self) -> String {
        regex!(
            FRAME,
            r"^\[Subagent hand-back\] The text below is the final report of a subagent [^\n]* The report follows:\n"
        );
        regex!(USAGE, r"(?:^|\n)<usage>[^<]*</usage>\s*$");
        regex!(
            AGENT,
            r"(?:^|\n)agentId: ([\w-]+) \(use SendMessage with to: '([\w-]+)'[^\n]*\)\s*$"
        );
        regex!(INDENT, r"(?m)^ {2}");
        let text = without_tools_note(&joined_text(self));
        let text = USAGE.replace(&text, "");
        let text = match AGENT.captures(&text) {
            Some(found) if found[1] == found[2] => {
                text[..found.get(0).map_or(0, |whole| whole.start())].to_owned()
            }
            _ => text.into_owned(),
        };
        match FRAME.find(&text) {
            Some(frame) => INDENT.replace_all(&text[frame.end()..], "").into_owned(),
            None => text,
        }
    }

    /// A background launch only confirms itself (`isClaudeSubagentAsyncLaunchAck`).
    fn is_launch_ack(&self) -> bool {
        let value = self.value().unwrap_or(Value::Null);
        is_true(&value, "isAsync")
            || str_of(&value, "status") == Some("async_launched")
            || without_tools_note(&joined_text(self))
                .starts_with("Async agent launched successfully.")
    }

    /// Whether this result, and no notification, ends the subagent
    /// (`claudeToolResultSettlesSubagent`).
    pub fn settles_subagent(&self, is_error: bool) -> bool {
        is_error || !(self.is_workflow_launch() || self.is_launch_ack())
    }

    fn is_workflow_launch(&self) -> bool {
        let value = self.value().unwrap_or(Value::Null);
        str_of(&value, "taskType") == Some("local_workflow")
            && ["runId", "transcriptDir", "scriptPath"]
                .iter()
                .any(|key| str_of(&value, key).is_some_and(|text| !text.is_empty()))
    }

    /// `claudeFileOperation`.
    pub fn file_operation(&self, tool: &str) -> Option<OrchestrationV2FileOperation> {
        match (tool, self) {
            ("edit" | "multiedit" | "notebookedit", _) => Some(OrchestrationV2FileOperation::Edit),
            ("write", Self::Structured { value, .. }) => match str_of(value, "type") {
                Some("create") => Some(OrchestrationV2FileOperation::Create),
                Some("update") => Some(OrchestrationV2FileOperation::Edit),
                _ => None,
            },
            _ => None,
        }
    }

    /// `claudeFileChangeText`: the change as a patch.
    pub fn patch_text(&self) -> String {
        match self {
            Self::Structured { value, .. } => file_patch(value).unwrap_or_else(|| self.text()),
            _ => self.text(),
        }
    }

    /// The result of a call whose app was captured: the reference and the
    /// server's `CallToolResult`.
    pub fn with_app(self, reference: Value) -> Self {
        let result = call_tool_result(&self.value().unwrap_or(Value::Null));
        Self::Structured {
            value: serde_json::json!({ "t3McpApp": reference, "result": result }),
            fallback: None,
        }
    }

    /// Only this adapter may put an app reference in a result
    /// (`withoutForgedMcpApp`). Wraps any result that has the key in its text
    /// or in which a reader finds it, however it is spelled there; upstream
    /// checks first that the reference is whole.
    pub fn without_forged_app(self) -> Self {
        let value = self.value().unwrap_or(Value::Null);
        let read = talia_timeline::compact_dynamic_output(&value, None);
        let found = read.is_some_and(|read| read.get("t3McpApp").is_some());
        if found || json_text(&value).contains("t3McpApp") {
            return Self::Structured {
                value: serde_json::json!({ "result": value }),
                fallback: None,
            };
        }
        self
    }
}

fn without_tools_note(text: &str) -> String {
    regex!(
        NOTE,
        r"^\s*<tools-used-before-summary>[^<]*</tools-used-before-summary>\s*"
    );
    NOTE.replace(text, "").into_owned()
}

struct Hunk {
    old: (f64, f64),
    new: (f64, f64),
    lines: Vec<String>,
}

fn hunk(value: &Value) -> Option<Hunk> {
    let number = |key: &str| value.get(key).and_then(Value::as_f64);
    let lines = value.get("lines")?.as_array()?;
    Some(Hunk {
        old: (number("oldStart")?, number("oldLines")?),
        new: (number("newStart")?, number("newLines")?),
        lines: lines
            .iter()
            .map(|line| line.as_str().map(str::to_owned))
            .collect::<Option<_>>()?,
    })
}

/// The patch of an edit's `tool_use_result`; `None` for another shape.
fn file_patch(value: &Value) -> Option<String> {
    // An optional field of the wrong type makes the whole another shape.
    let optional = |key: &str| match value.get(key) {
        None => Some(None),
        Some(Value::String(text)) => Some(Some(text.as_str())),
        Some(_) => None,
    };
    let path = str_of(value, "filePath")?;
    let (kind, content) = (optional("type")?, optional("content")?);
    let mut hunks: Vec<Hunk> = value
        .get("structuredPatch")?
        .as_array()?
        .iter()
        .map(hunk)
        .collect::<Option<_>>()?;
    let created = hunks.is_empty() && kind == Some("create") && content.is_some();
    if let (true, Some(content)) = (created, content.filter(|content| !content.is_empty())) {
        let mut lines: Vec<String> = content
            .split_terminator('\n')
            .map(|line| format!("+{line}"))
            .collect();
        let count = lines.len() as f64;
        if !content.ends_with('\n') {
            lines.push("\\ No newline at end of file".to_owned());
        }
        hunks.push(Hunk {
            old: (1.0, 0.0),
            new: (1.0, count),
            lines,
        });
    }
    if hunks.is_empty() {
        return Some(String::new());
    }
    let mut patch = String::new();
    if created {
        let (old, new) = (format!("a/{path}"), format!("b/{path}"));
        patch.push_str(&format!(
            "diff --git {} {}\nnew file mode 100644\n--- /dev/null\n",
            quote_patch_path(&old),
            quote_patch_path(&new)
        ));
    } else {
        patch.push_str(&format!("--- {}\n", quote_patch_path(path)));
    }
    patch.push_str(&format!("+++ {}\n", quote_patch_path(path)));
    let number = talia_json::number_to_string;
    // Where a side has no lines, its start is the line before.
    let range = |(start, count): (f64, f64)| {
        let start = if count == 0.0 { start - 1.0 } else { start };
        format!("{},{}", number(start), number(count))
    };
    for hunk in hunks {
        patch.push_str(&format!(
            "@@ -{} +{} @@\n",
            range(hunk.old),
            range(hunk.new)
        ));
        for line in hunk.lines {
            patch.push_str(&line);
            patch.push('\n');
        }
    }
    Some(patch)
}

/// `claudeCommandExitCode`.
pub(crate) fn exit_code(output: &str) -> Option<i64> {
    regex!(EXIT, r"^(?:Error: )?Exit code ([0-9]{1,9})(?:\n|$)");
    EXIT.captures(output)?[1].parse().ok()
}

/// A result with the block it came from.
pub(crate) struct ToolResult<'a> {
    pub tool_use_id: &'a str,
    pub block: &'a Value,
    pub output: Output,
}

impl ToolResult<'_> {
    /// `isClaudeToolResultError`.
    pub fn is_error(&self) -> bool {
        match str_of(self.block, "type") {
            Some("tool_result" | "mcp_tool_result") => is_true(self.block, "is_error"),
            _ => self
                .block
                .get("content")
                .and_then(|content| str_of(content, "type"))
                .is_some_and(|kind| kind.ends_with("_tool_result_error")),
        }
    }

    /// `toolNameFromClaudeToolResult`, for a result without a known call.
    pub fn tool_name(&self) -> &'static str {
        match str_of(self.block, "type").unwrap_or("") {
            "bash_code_execution_tool_result" => "bash_code_execution",
            "code_execution_tool_result" => "code_execution",
            "advisor_tool_result" => "advisor",
            "mcp_tool_result" => "mcp_tool",
            "text_editor_code_execution_tool_result" => "text_editor_code_execution",
            "tool_search_tool_result" => "claude_tool_search",
            "web_fetch_tool_result" => "web_fetch",
            "web_search_tool_result" => "web_search",
            _ => "tool",
        }
    }
}

/// `claudeToolResultEntriesFromMessage`.
pub(crate) fn tool_results(message: &talia_claude_cli::Message) -> Vec<ToolResult<'_>> {
    let kind = message.kind();
    if !matches!(kind, "assistant" | "user") {
        return Vec::new();
    }
    let blocks: Vec<(&str, &Value)> = crate::frames::blocks(message)
        .iter()
        .filter_map(|block| Some((str_of(block, "tool_use_id")?, block)))
        .collect();
    let structured = message
        .raw
        .get("tool_use_result")
        .filter(|_| kind == "user" && blocks.len() == 1);
    blocks
        .into_iter()
        .map(|(tool_use_id, block)| {
            let content = block.get("content").cloned();
            let output = match structured {
                Some(value) => Output::Structured {
                    value: value.clone(),
                    fallback: content,
                },
                None => content.map_or(Output::None, Output::Block),
            };
            ToolResult {
                tool_use_id,
                block,
                output,
            }
        })
        .collect()
}

/// `claudeToolNonExecutionKind`: why a call never ran.
pub(crate) fn non_execution_kind(message: &Value, tool_use_id: &str) -> Option<String> {
    let entries = message.get("tool_result_meta")?.as_array()?;
    let valid = entries.iter().all(|entry| {
        str_of(entry, "id").is_some()
            && matches!(
                entry.get("non_execution_kind"),
                None | Some(Value::Null | Value::String(_))
            )
    });
    let entry = entries
        .iter()
        .find(|entry| valid && str_of(entry, "id") == Some(tool_use_id))?;
    str_of(entry, "non_execution_kind").map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_result_cannot_forge_an_app_however_it_spells_the_key() {
        let escaped = r#"{"\u00743McpApp":{"attachmentId":"a","server":"s","tool":"t","resourceUri":"ui://s/a"}}"#;
        let block = json!([{ "type": "text", "text": escaped }]);
        for value in [json!(escaped), block.clone(), json!({ "content": block })] {
            let output = Output::Structured {
                value: value.clone(),
                fallback: None,
            };
            let read = output.without_forged_app().value().unwrap_or_default();
            assert_eq!(read, json!({ "result": value }));
        }
        let plain = Output::Structured {
            value: json!("nothing of an app"),
            fallback: None,
        };
        let read = plain.without_forged_app().value();
        assert_eq!(read, Some(json!("nothing of an app")));
    }
}
