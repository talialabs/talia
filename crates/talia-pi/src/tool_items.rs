//! What a tool call of Pi's is shown as (`emitToolItem` and `piToolOutput` of
//! `adapter.ts`).

use std::borrow::Cow;

use serde_json::{Map, Value, json};
use talia_claude_events::shared::{is_own_server, is_own_tool, normalize, words};
use talia_prims::js;

/// The most bytes of structured output that are kept.
const MAX_STRUCTURED_BYTES: i64 = 64 * 1024;
const MAX_NODES: u32 = 4096;
const MAX_DEPTH: u32 = 32;

const OMITTED: &str = "Structured output omitted because it exceeds the stored result limit.";

/// The text blocks of a message's content.
pub fn content_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter(|block| block["type"] == "text")
            .filter_map(|block| block["text"].as_str())
            .collect(),
        _ => String::new(),
    }
}

struct Bound {
    bytes: i64,
    nodes: u32,
}

impl Bound {
    fn spend(&mut self, bytes: usize) {
        self.bytes -= i64::try_from(bytes).unwrap_or(i64::MAX / 2);
    }

    fn holds(&self, length: usize) -> bool {
        i64::try_from(length).is_ok_and(|length| length <= self.bytes)
    }

    fn visit(&mut self, value: &Value, depth: u32) -> bool {
        if depth > MAX_DEPTH || self.nodes == 0 || self.bytes < 0 {
            return false;
        }
        self.nodes -= 1;
        match value {
            Value::Array(items) => {
                self.spend(2 + items.len());
                items.iter().all(|item| self.visit(item, depth + 1))
            }
            Value::Object(fields) => {
                self.spend(2);
                for (key, entry) in fields {
                    if !self.holds(js::utf16_len(key)) {
                        return false;
                    }
                    self.spend(talia_json::stringify(&json!(key)).len() + 2);
                    if !self.visit(entry, depth + 1) {
                        return false;
                    }
                }
                self.bytes >= 0
            }
            other => {
                if let Value::String(text) = other
                    && !self.holds(js::utf16_len(text))
                {
                    return false;
                }
                self.spend(talia_json::stringify(other).len());
                self.bytes >= 0
            }
        }
    }
}

fn bounded(value: &Value) -> bool {
    Bound {
        bytes: MAX_STRUCTURED_BYTES,
        nodes: MAX_NODES,
    }
    .visit(value, 0)
}

/// A picture block: its type and its data.
fn image(block: &Value) -> Option<(String, Option<&str>)> {
    if block["type"] != "image" {
        return None;
    }
    let source = block.get("source").filter(|it| it.is_object());
    if source.is_some_and(|source| source["type"] != "base64") {
        return None;
    }
    let (mime, data) = match source {
        Some(source) => (&source["media_type"], &source["data"]),
        None => (&block["mimeType"], &block["data"]),
    };
    let mime = js::to_lower_case(mime.as_str()?);
    matches!(
        mime.as_str(),
        "image/png" | "image/jpeg" | "image/gif" | "image/webp"
    )
    .then(|| (mime, data.as_str()))
}

/// `piToolOutput`: what of a result is kept. `None`: nothing.
pub fn output(result: &Value, tool: &str) -> Option<Value> {
    let content: Vec<Value> = match &result["content"] {
        Value::Array(blocks) => blocks.clone(),
        Value::String(text) => vec![json!({ "type": "text", "text": text })],
        _ => Vec::new(),
    };
    let text = content_text(&Value::Array(content.clone()));
    let mut structured = result.get("structuredContent").cloned();
    let details = &result["details"];
    let is_mcp = tool.starts_with("mcp__")
        && details["server"].is_string()
        && details["tool"].is_string()
        && structured
            .as_ref()
            .is_some_and(|it| it["content"].is_array());
    if is_mcp {
        structured = structured.and_then(|it| it.get("structuredContent").cloned());
    }
    if structured.as_ref().and_then(Value::as_str) == Some(text.as_str()) {
        structured = None;
    }
    // Pi's own read mirrors a picture and its note there.
    if tool == "read"
        && let Some(fields) = structured.as_ref().and_then(Value::as_object)
        && let Some(shown) = structured.as_ref().and_then(image)
    {
        let note = content
            .iter()
            .find(|block| block["type"] == "text")
            .and_then(|block| block["text"].as_str())
            .unwrap_or_default();
        let mirrors = fields
            .keys()
            .all(|key| ["type", "data", "mimeType", "note"].contains(&key.as_str()))
            && fields.get("note").and_then(Value::as_str) == Some(note)
            && content
                .iter()
                .any(|block| image(block) == Some(shown.clone()));
        if mirrors {
            structured = None;
        }
    }
    if structured.as_ref().is_some_and(|it| !bounded(it)) {
        let mut content = content;
        content.push(json!({ "type": "text", "text": OMITTED }));
        return Some(json!({ "content": content }));
    }
    if !is_mcp && structured.is_none() && content.iter().all(|block| block["type"] == "text") {
        return (!text.is_empty()).then(|| text.into());
    }
    let mut out = json!({ "content": content });
    if let Some(structured) = structured {
        out["structuredContent"] = structured;
    }
    Some(out)
}

/// The name and source an MCP server's tool is shown with
/// (`mcpToolPresentation`); Pi names them `mcp__server__tool`.
fn presentation(tool: &str) -> Map<String, Value> {
    let mut fields = Map::new();
    let qualified = tool
        .get(..5)
        .filter(|head| head.eq_ignore_ascii_case("mcp__"))
        .and_then(|_| {
            let rest = &tool[5..];
            let at = rest.get(1..)?.find("__")? + 1;
            (at + 2 < rest.len()).then(|| (&rest[..at], &rest[at + 2..]))
        });
    let server = qualified.and_then(|(server, _)| normalize(server, 160));
    let name = normalize(qualified.map_or(tool, |(_, name)| name), 160);
    if let (Some(server), Some(name)) = (&server, &name)
        && is_own_tool(server, name)
    {
        return fields;
    }
    let title = server.as_ref().and(name.as_deref()).and_then(words);
    if let Some(title) = title {
        fields.insert("title".to_owned(), title.into());
    }
    if let Some(server) = server.filter(|server| !is_own_server(server)) {
        let shown = words(&server).unwrap_or_else(|| server.clone());
        let key = format!("mcp:{}", js::to_lower_case(&server));
        fields.insert(
            "toolSource".to_owned(),
            json!({ "key": key, "name": shown, "kind": "integration" }),
        );
    }
    fields
}

/// The path of a picture the model looked at (`viewedImagePreviewPath`).
fn viewed_image(path: &str) -> Option<&str> {
    regex!(SCHEME, r"(?i)^[a-z][a-z\d+.-]+://");
    const IMAGES: [&str; 15] = [
        ".apng", ".avif", ".bmp", ".gif", ".ico", ".heic", ".heif", ".jfif", ".jpeg", ".jpg",
        ".png", ".svg", ".tif", ".tiff", ".webp",
    ];
    let lower = js::to_lower_case(path);
    (js::utf16_len(path) <= 4096
        && !path.contains(['\r', '\n'])
        && (lower.starts_with("file://") || !SCHEME.is_match(path))
        && IMAGES.iter().any(|image| lower.ends_with(image)))
    .then_some(path)
}

/// One call as far as it is known.
pub struct Call<'a> {
    pub name: &'a str,
    pub args: &'a Value,
    /// `result` when the call ended, `partialResult` while it runs.
    pub result: &'a Value,
    pub failed: bool,
    /// The arguments are still being written.
    pub streamed: bool,
}

fn string<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// The `type` of the call's item and what comes with it.
pub fn describe(item: &mut Map<String, Value>, call: &Call<'_>) {
    let Call {
        name,
        args,
        result,
        failed,
        streamed,
    } = *call;
    let text = content_text(&result["content"]);
    let mut set = |key: &str, value: Value| {
        item.insert(key.to_owned(), value);
    };
    if name == "bash" || name == "powershell" {
        let exit = result["structuredContent"]["exit_code"]
            .as_number()
            .or_else(|| result["details"]["exitCode"].as_number());
        set("title", name.into());
        set("type", "command_execution".into());
        set("input", string(args, "command").unwrap_or_default().into());
        if let Some(description) =
            string(args, "description").filter(|text| !js::trim(text).is_empty())
        {
            set("description", description.into());
        }
        if !text.is_empty() {
            set("output", text.into());
        }
        if let Some(exit) = exit {
            set("exitCode", Value::Number(exit.clone()));
        }
        return;
    }
    let raw = string(args, "path").or_else(|| string(args, "file_path"));
    if name == "edit" || name == "write" {
        // Pi drops one leading @ before it opens the file, and names it so in
        // the headers of its patch.
        let stripped = raw.map(|path| path.strip_prefix('@').unwrap_or(path));
        let file = match stripped {
            Some(path) if !js::trim(path).is_empty() => Some(path),
            _ => streamed.then_some("file"),
        };
        if let Some(file) = file {
            set("title", name.into());
            set("type", "file_change".into());
            if name == "edit" {
                set("operation", "edit".into());
            }
            set("fileName", file.into());
            let patch = string(&result["details"], "patch");
            let header = raw
                .filter(|raw| *raw != file)
                .map(|raw| format!("--- {raw}\n+++ {raw}\n"));
            let diff = match (&header, patch) {
                (Some(header), Some(patch)) if patch.starts_with(header.as_str()) => Some(format!(
                    "--- {file}\n+++ {file}\n{}",
                    &patch[header.len()..]
                )),
                _ => patch
                    .map(str::to_owned)
                    .or_else(|| (failed && !js::trim(&text).is_empty()).then(|| text.clone())),
            };
            if let Some(diff) = diff {
                set("diffStr", diff.into());
            }
            if name == "write"
                && let Some(content) = string(args, "content")
            {
                set("newStr", content.into());
            }
            return;
        }
    }
    let image = (name == "read")
        .then(|| raw.map(|path| js::trim(path.strip_prefix('@').unwrap_or(path))))
        .flatten()
        .and_then(viewed_image);
    set("title", name.into());
    set("type", "dynamic_tool".into());
    for (key, value) in presentation(name) {
        set(&key, value);
    }
    set("toolName", name.into());
    set(
        "input",
        if args.is_null() {
            json!({})
        } else {
            args.clone()
        },
    );
    if let Some(output) = output(result, name) {
        set("output", output);
    }
    if let Some(image) = image {
        set("viewedImagePath", image.into());
    }
}

/// The question of the extension, with the tool's name as it is stored.
pub fn asked_title(title: &str) -> Cow<'_, str> {
    let tool = title
        .strip_prefix("Allow ")
        .and_then(|rest| rest.strip_suffix('?'));
    match tool.map(talia_agent_names::stored_call) {
        Some(Cow::Owned(tool)) => Cow::Owned(format!("Allow {tool}?")),
        _ => Cow::Borrowed(title),
    }
}

/// `piApprovalRequestKind`: what a `confirm` of the extension asks for.
pub fn approval_kind(title: &str) -> &'static str {
    let tool = title
        .strip_prefix("Allow ")
        .and_then(|rest| rest.strip_suffix('?'));
    match tool {
        Some("edit" | "write") => "file-change",
        _ => "command",
    }
}
