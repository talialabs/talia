//! What a tool call's output is reduced to on the wire (`toolOutput.ts`,
//! `mcpApp.ts`, `htmlRender.ts` in upstream's shared package).

use std::sync::LazyLock;

use regex::{Regex, RegexBuilder};
use serde_json::{Map, Value, json};
use talia_prims::js::{slice, trim, utf16_len};

const MAX_PARSED_BYTES: i64 = 16_384;
const MAX_THREAD_READ_BYTES: i64 = 128 * 1024;
const MAX_METADATA_BYTES: usize = 8_192;
const MAX_ID_LENGTH: usize = 256;
const MAX_THREADS: usize = 100;
const MAX_PULL_REQUEST_ITEMS: usize = 100;
const MAX_CONTENT_BLOCKS: usize = 32;
const MAX_ENVELOPE_DEPTH: u32 = 4;
const MAX_ENVELOPE_NODES: i64 = 128;
const SEND_TO_USER_MAX_LENGTH: usize = 4_000;
const TERMINAL_OUTPUT_MARKER: &str = "\nCommand output:\n";
pub(crate) const MCP_APP_OUTPUT_KEY: &str = "t3McpApp";

/// Upstream writes its patterns without the `u` flag: case folds and classes
/// are the ASCII ones.
fn pattern(source: &str) -> Option<Regex> {
    RegexBuilder::new(source)
        .case_insensitive(true)
        .unicode(false)
        .build()
        .ok()
}

/// JavaScript's `\s`, which byte mode's `\s` is not.
pub(crate) const SPACE: &str = "(?u:[\\t\\n\\x0B\\x0C\\r \\u{a0}\\u{1680}\\u{2000}-\\u{200a}\\u{2028}\\u{2029}\\u{202f}\\u{205f}\\u{3000}\\u{feff}])";

struct FailurePatterns {
    hint: Option<Regex>,
    plain: Option<Regex>,
    cannot_find: Option<Regex>,
    does_not_exist: Option<Regex>,
    unrecognized: Option<Regex>,
    the_term: Option<Regex>,
    exit_code: Option<Regex>,
    exit_line: Option<Regex>,
    exit_colon: Option<Regex>,
}

static FAILURE: LazyLock<FailurePatterns> = LazyLock::new(|| FailurePatterns {
    hint: pattern(
        "enoent|no such|no files found|not found|commandnotfound|not recognized|cannot (?:find path|be found)|exit",
    ),
    plain: pattern(
        "file not found|no files found|enoent|no such file|commandnotfoundexception|command not found|is not recognized as the name of a cmdlet|a parameter cannot be found that matches parameter name",
    ),
    cannot_find: pattern("cannot find path"),
    does_not_exist: pattern("because it does not exist"),
    unrecognized: pattern("is not recognized"),
    the_term: pattern("the term '"),
    exit_code: pattern(&format!("exit(?:ed)? with exit code{SPACE}+[1-9][0-9]*")),
    exit_line: pattern(
        r"(?m)^[ \t]*(?:(?:command|process)[ \t]+)?exit(?:ed)? with code[ \t]+[1-9][0-9]*\.?[ \t]*\r?$",
    ),
    exit_colon: pattern(&format!(
        r"exit code{SPACE}*(?::|{SPACE}){SPACE}*[1-9][0-9]*\b"
    )),
});

fn matches(pattern: &Option<Regex>, text: &str) -> bool {
    pattern
        .as_ref()
        .is_some_and(|pattern| pattern.is_match(text))
}

/// `toolOutputIndicatesFailure`.
pub fn output_indicates_failure(text: &str) -> bool {
    let failure = &*FAILURE;
    if !matches(&failure.hint, text) {
        return false;
    }
    matches(&failure.plain, text)
        || (matches(&failure.cannot_find, text) && matches(&failure.does_not_exist, text))
        || (matches(&failure.unrecognized, text) && matches(&failure.the_term, text))
        || matches(&failure.exit_code, text)
        // `$` in JavaScript also stops before the other line terminators.
        || matches(
            &failure.exit_line,
            &text.replace(['\r', '\u{2028}', '\u{2029}'], "\n"),
        )
        || matches(&failure.exit_colon, text)
}

/// The head and the tail of a command's output, where exit markers print.
pub fn command_output_indicates_failure(output: &str) -> bool {
    output_indicates_failure(&slice(output, 0, Some(32_768)))
        || (utf16_len(output) > 32_768 && output_indicates_failure(&slice(output, -32_768, None)))
}

/// Whether a tool name is this server's `t3_thread_read`.
fn is_thread_read(name: &str) -> bool {
    resolves_to(name, "t3_thread_read")
}

/// The file of the thread that a tool call of this server stored, which lives
/// as long as the thread: a page shown with `html_render`, an MCP app, or a
/// preview recording (`threadHtmlRenderAttachmentIds`).
pub fn tool_attachment_id(tool_name: Option<&str>, output: Option<&Value>) -> Option<String> {
    let (name, output) = (tool_name?, output?);
    let compact = || compact_dynamic_output(output, None);
    // OpenCode 2 reports a script's nested tool calls as one item.
    if name == "execute" || resolves_to(name, "html_render") {
        let compact = compact().filter(|compact| compact.get("isError").is_none());
        let page = compact
            .as_ref()
            .and_then(|compact| compact["htmlRender"]["attachmentId"].as_str());
        if let Some(id) = page {
            return Some(id.to_owned());
        }
    }
    if name.contains('.') || name.starts_with("mcp__") {
        let compact = compact();
        let app = compact.as_ref().map(|compact| &compact[MCP_APP_OUTPUT_KEY]);
        if let Some(app) = app
            && let Some(id) = app["attachmentId"].as_str()
            && let (Some(server), Some(tool)) = (app["server"].as_str(), app["tool"].as_str())
            && (name == format!("{server}.{tool}") || name == claude_tool_name(server, tool))
        {
            return Some(id.to_owned());
        }
    }
    if resolves_to(name, "preview_recording_stop") {
        return recording_id(output);
    }
    None
}

/// The page a tool call shows (`htmlRenderFromToolItem`): the id of its file
/// and its title.
pub fn html_page_of_tool(tool_name: Option<&str>, output: &Value) -> Option<(String, String)> {
    let name = tool_name?;
    if name != "execute" && !resolves_to(name, "html_render") {
        return None;
    }
    let compact = compact_dynamic_output(output, None)?;
    if compact.get("isError").is_some() {
        return None;
    }
    let page = compact.get("htmlRender")?;
    let text = |key: &str| page[key].as_str().map(str::to_owned);
    Some((text("attachmentId")?, text("title")?))
}

/// `previewRecordingIdFromToolItem`
fn recording_id(output: &Value) -> Option<String> {
    let mut budget = Budget {
        bytes: MAX_PARSED_BYTES,
        nodes: MAX_ENVELOPE_NODES,
        exceeded: false,
    };
    let result = read_result(output, &mut budget, 0);
    if result.failed || budget.exceeded {
        return None;
    }
    bounded_id(result.data.as_ref()?.get("id")).map(str::to_owned)
}

/// The compact form of what one of this server's own tools answered
/// (`compactT3McpToolOutput`); `tool` is its own name.
pub fn compact_own_output(value: &Value, tool: &str) -> Option<Value> {
    let mut compact = compact_dynamic_output(value, Some(tool));
    let failed = compact
        .as_ref()
        .is_some_and(|compact| compact.get("isError").is_some());
    if tool == "preview_recording_stop"
        && !failed
        && let Some(id) = recording_id(value)
        && let Some(fields) = compact.get_or_insert_with(|| json!({})).as_object_mut()
    {
        fields.insert("id".to_owned(), json!(id));
    }
    compact
}

/// The app a tool call shows (`mcpAppFromToolItem`): its reference, when the
/// tool's name is that of the server and tool the reference names.
pub fn mcp_app_of_tool(tool_name: Option<&str>, output: &Value) -> Option<Value> {
    let name = tool_name.filter(|name| name.contains('.') || name.starts_with("mcp__"))?;
    let mut compact = compact_dynamic_output(output, None)?;
    let app = compact.as_object_mut()?.remove(MCP_APP_OUTPUT_KEY)?;
    let text = |key: &str| app.get(key).and_then(Value::as_str);
    let (server, tool) = (text("server")?, text("tool")?);
    let named = name == format!("{server}.{tool}") || name == claude_tool_name(server, tool);
    named.then_some(app)
}

/// How Claude Code names an MCP tool (`claudeMcpToolName`).
pub fn claude_tool_name(server: &str, tool: &str) -> String {
    // One `_` per UTF-16 unit, as JavaScript replaces them.
    let part = |name: &str| -> String {
        let mut out = String::new();
        for c in name.chars() {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                out.push(c);
            } else {
                out.extend(std::iter::repeat_n('_', c.len_utf16()));
            }
        }
        out
    };
    let mut prefix = part(server);
    if server.starts_with("claude.ai ") {
        let mut collapsed = String::new();
        for c in prefix.chars() {
            if !(c == '_' && collapsed.ends_with('_')) {
                collapsed.push(c);
            }
        }
        prefix = collapsed.strip_prefix('_').unwrap_or(&collapsed).to_owned();
        prefix = prefix.strip_suffix('_').unwrap_or(&prefix).to_owned();
    }
    format!("mcp__{prefix}__{}", part(tool))
}

/// Whether a tool name is this server's `tool` under any of the spellings
/// providers give it (`resolveT3McpToolId`).
fn resolves_to(name: &str, tool_name: &str) -> bool {
    static SUFFIX: LazyLock<Option<Regex>> =
        LazyLock::new(|| pattern(&format!("{SPACE}+(?:complete|completed){SPACE}*$")));
    static MCP: LazyLock<Option<Regex>> = LazyLock::new(|| pattern("^mcp__((?u:.+?))__((?u:.+))$"));
    static NAMESPACE: LazyLock<Option<Regex>> = LazyLock::new(|| {
        pattern(&format!(
            "^(?:t3[-_]code[-_]direct|t3-code|t3_code|t3code)(?:[.:/]|{SPACE}*(?u:·){SPACE}*)((?u:.+))$"
        ))
    });
    static PREFIXED: LazyLock<Option<Regex>> =
        LazyLock::new(|| pattern("^(?:mcp[-_]{1,2})?t3[-_ ]?code(?:__|[-_.:/ ])((?u:.+))$"));
    // Nothing else can resolve to it.
    if !name.to_ascii_lowercase().contains(tool_name) {
        return false;
    }
    let label = match SUFFIX.as_ref() {
        // Only the end of the name counts: JavaScript's `$` here has no `m`.
        Some(suffix) => match suffix.find_iter(name).last() {
            Some(found) if found.end() == name.len() => &name[..found.start()],
            _ => name,
        },
        None => name,
    };
    let label = trim(label);
    let group = |pattern: &Option<Regex>, index: usize| {
        pattern
            .as_ref()
            .and_then(|pattern| pattern.captures(label))
            .and_then(|captures| captures.get(index))
            .map(|found| found.as_str())
    };
    if let (Some(server), Some(tool)) = (group(&MCP, 1), group(&MCP, 2)) {
        let alias = [
            "t3-code",
            "t3_code",
            "t3code",
            "t3-code-direct",
            "t3_code_direct",
        ]
        .iter()
        .any(|alias| server.eq_ignore_ascii_case(alias));
        return alias && tool == tool_name;
    }
    if let Some(tool) = group(&NAMESPACE, 1) {
        return tool == tool_name;
    }
    let candidate = group(&PREFIXED, 1).unwrap_or(label);
    candidate == tool_name
        || (label.to_ascii_lowercase().starts_with("t3-code-")
            && label.ends_with(&format!("_{tool_name}")))
}

/// The budget a result is read within.
struct Budget {
    bytes: i64,
    nodes: i64,
    exceeded: bool,
}

#[derive(Default)]
struct Envelope {
    data: Option<Map<String, Value>>,
    failed: bool,
}

/// The first object a result wraps, through JSON text, content blocks and
/// terminal output (`readResult`).
fn read_result(value: &Value, budget: &mut Budget, depth: u32) -> Envelope {
    let exhausted = depth > MAX_ENVELOPE_DEPTH || budget.nodes <= 0;
    budget.nodes -= 1;
    if exhausted {
        budget.exceeded = true;
        return Envelope::default();
    }
    match value {
        Value::String(text) => {
            let bytes = i64::try_from(text.len()).unwrap_or(i64::MAX);
            if bytes > budget.bytes {
                budget.exceeded = true;
                return Envelope::default();
            }
            budget.bytes -= bytes;
            let start = text.trim_start_matches(['\t', '\n', '\r', ' ']);
            if !start.starts_with(['{', '[', '"']) {
                return Envelope::default();
            }
            match talia_json::from_str::<Value>(text) {
                Ok(parsed) => read_result(&parsed, budget, depth + 1),
                Err(_) => Envelope::default(),
            }
        }
        Value::Array(blocks) => {
            if blocks.len() > MAX_CONTENT_BLOCKS {
                budget.exceeded = true;
                return Envelope::default();
            }
            let mut envelope = Envelope::default();
            for block in blocks {
                let text = block.as_object().and_then(|block| block.get("text"));
                let inner = match text {
                    Some(Value::Object(object)) => {
                        match object.get("text").filter(|inner| !inner.is_null()) {
                            Some(inner) => inner,
                            None => text.unwrap_or(&Value::Null),
                        }
                    }
                    Some(text) => text,
                    None => &Value::Null,
                };
                let result = read_result(inner, budget, depth + 1);
                envelope.data = envelope.data.or(result.data);
                envelope.failed |= result.failed;
                if budget.exceeded {
                    break;
                }
            }
            envelope
        }
        Value::Object(object) => {
            let present = |key: &str| object.get(key).filter(|value| !value.is_null());
            let failed = object.get("isError") == Some(&Value::Bool(true))
                || object.get("is_error") == Some(&Value::Bool(true))
                || object.get("_tag").and_then(Value::as_str) == Some("OrchestratorMcpFailure")
                || present("error").is_some();
            let terminal = object.get("output").and_then(Value::as_str).unwrap_or("");
            let after_marker;
            let content = match present("structuredContent").or_else(|| present("content")) {
                Some(content) => Some(content),
                None => {
                    after_marker = terminal.find(TERMINAL_OUTPUT_MARKER).map(|at| {
                        Value::String(terminal[at + TERMINAL_OUTPUT_MARKER.len()..].to_owned())
                    });
                    after_marker.as_ref()
                }
            };
            match content {
                Some(content) => {
                    let mut nested = read_result(content, budget, depth + 1);
                    nested.failed |= failed;
                    nested
                }
                None => Envelope {
                    data: Some(object.clone()),
                    failed,
                },
            }
        }
        _ => Envelope::default(),
    }
}

fn bounded_id(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .filter(|id| utf16_len(id) <= MAX_ID_LENGTH && !trim(id).is_empty())
}

/// All or nothing: a partial list would make a summary report wrong counts.
fn read_entries(
    value: Option<&Value>,
    read: impl Fn(&Map<String, Value>) -> Option<Value>,
) -> Option<Value> {
    let entries = value?.as_array()?;
    if entries.len() > MAX_PULL_REQUEST_ITEMS {
        return None;
    }
    entries
        .iter()
        .map(|entry| entry.as_object().and_then(&read))
        .collect::<Option<Vec<_>>>()
        .map(Value::Array)
}

/// A JSON number that is a whole number JavaScript holds exactly.
fn safe_integer(value: &Value) -> Option<i64> {
    let number = value.as_f64()?;
    (number.fract() == 0.0 && number.abs() <= 9_007_199_254_740_991.0).then_some(number as i64)
}

/// `Math.min(max, Math.max(80, Math.round(height)))`.
fn clamp_height(height: f64) -> i64 {
    (height + 0.5).floor().clamp(80.0, 2000.0) as i64
}

fn html_render_reference(value: &Value) -> Option<Value> {
    let object = value.as_object()?;
    let attachment = object.get("attachmentId").and_then(Value::as_str)?;
    let title = object.get("title").and_then(Value::as_str)?;
    let height = object.get("height").and_then(Value::as_f64)?;
    if attachment.is_empty() || utf16_len(attachment) > 256 {
        return None;
    }
    let title = slice(trim(title), 0, Some(200));
    let mut reference = Map::new();
    reference.insert("attachmentId".into(), attachment.into());
    reference.insert(
        "title".into(),
        if title.is_empty() {
            "HTML".into()
        } else {
            title.into_owned().into()
        },
    );
    reference.insert("height".into(), clamp_height(height).into());
    if let Some(heights) = measured_heights(object.get("heights")) {
        reference.insert("heights".into(), heights);
    }
    Some(reference.into())
}

fn measured_heights(value: Option<&Value>) -> Option<Value> {
    let entries = value?.as_array()?;
    if entries.is_empty() || entries.len() > 24 {
        return None;
    }
    let mut heights = entries
        .iter()
        .map(|entry| {
            let [width, height] = entry.as_array()?.as_slice() else {
                return None;
            };
            let width = safe_integer(width).filter(|width| (1..=10_000).contains(width))?;
            Some((width, clamp_height(height.as_f64()?)))
        })
        .collect::<Option<Vec<_>>>()?;
    heights.sort_by_key(|(width, _)| *width);
    Some(
        heights
            .into_iter()
            .map(|(width, height)| json!([width, height]))
            .collect(),
    )
}

fn mcp_app_csp(value: &Value) -> Option<Value> {
    static DOMAIN: LazyLock<Option<Regex>> = LazyLock::new(|| {
        pattern(r"^(?:https?|wss?)://(?:\*\.)?[a-z0-9-]+(?:\.[a-z0-9-]+)*(?::[0-9]{1,5})?$")
    });
    let object = value.as_object()?;
    let mut csp = Map::new();
    for key in [
        "connectDomains",
        "resourceDomains",
        "frameDomains",
        "baseUriDomains",
    ] {
        let Some(domains) = object.get(key).and_then(Value::as_array) else {
            continue;
        };
        let domains: Vec<Value> = domains
            .iter()
            .filter(|domain| {
                domain.as_str().is_some_and(|domain| {
                    utf16_len(domain) <= 256
                        && !domain.contains(['\n', '\r'])
                        && matches(&DOMAIN, domain)
                })
            })
            .take(32)
            .cloned()
            .collect();
        if !domains.is_empty() {
            csp.insert(key.into(), domains.into());
        }
    }
    (!csp.is_empty()).then(|| csp.into())
}

fn mcp_app_permissions(value: &Value) -> Option<Value> {
    let object = value.as_object()?;
    let permissions: Map<String, Value> = ["camera", "microphone", "geolocation", "clipboardWrite"]
        .into_iter()
        .filter(|key| object.get(*key).is_some_and(Value::is_object))
        .map(|key| (key.to_owned(), json!({})))
        .collect();
    (!permissions.is_empty()).then(|| permissions.into())
}

/// `readMcpAppReference`.
pub(crate) fn mcp_app_reference(value: &Value) -> Option<Value> {
    let object = value.as_object()?;
    let name = |key: &str| {
        object
            .get(key)
            .and_then(Value::as_str)
            .filter(|name| !trim(name).is_empty() && utf16_len(name) <= 256)
    };
    let (attachment, server, tool) = (name("attachmentId")?, name("server")?, name("tool")?);
    let uri = object
        .get("resourceUri")
        .and_then(Value::as_str)
        .filter(|uri| utf16_len(uri) <= 4096 && uri.starts_with("ui://"))?;
    let mut reference = Map::new();
    reference.insert("attachmentId".into(), attachment.into());
    reference.insert("server".into(), server.into());
    reference.insert("tool".into(), tool.into());
    reference.insert("resourceUri".into(), uri.into());
    if let Some(csp) = object.get("csp").and_then(mcp_app_csp) {
        reference.insert("csp".into(), csp);
    }
    if let Some(permissions) = object.get("permissions").and_then(mcp_app_permissions) {
        reference.insert("permissions".into(), permissions);
    }
    if let Some(border @ Value::Bool(_)) = object.get("prefersBorder") {
        reference.insert("prefersBorder".into(), border.clone());
    }
    Some(reference.into())
}

/// The most images of one output a client can ask for (`MAX_TOOL_OUTPUT_IMAGES`).
const MAX_IMAGES: usize = 8;

/// `readToolOutputImage`: the block's type in lower case, and whether it
/// carries the image's bytes.
pub(crate) fn output_image(block: &Value) -> Option<(String, bool)> {
    let block = block.as_object()?;
    if block.get("type").and_then(Value::as_str) != Some("image") {
        return None;
    }
    let source = block.get("source").and_then(Value::as_object);
    let (mime_type, data) = match source {
        Some(source) if source.get("type").and_then(Value::as_str) != Some("base64") => {
            return None;
        }
        Some(source) => (source.get("media_type"), source.get("data")),
        None => (block.get("mimeType"), block.get("data")),
    };
    // Raster types only, so that an agent's SVG or HTML is never served inline.
    let mime_type = mime_type?.as_str()?.to_lowercase();
    matches!(
        mime_type.as_str(),
        "image/gif" | "image/jpeg" | "image/png" | "image/webp"
    )
    .then(|| (mime_type, data.is_some_and(Value::is_string)))
}

/// The types of an output's images, in the order their asset index counts
/// (`toolOutputImages`).
pub(crate) fn output_images(output: &Value) -> Vec<String> {
    let blocks = match output {
        Value::Array(blocks) => blocks.as_slice(),
        Value::Object(object) => match object.get("content") {
            Some(Value::Array(blocks)) => blocks.as_slice(),
            _ => std::slice::from_ref(output),
        },
        other => std::slice::from_ref(other),
    };
    blocks
        .iter()
        .filter_map(output_image)
        .map(|(mime_type, _)| mime_type)
        .take(MAX_IMAGES)
        .collect()
}

/// `omitToolOutputImageData`: an image block with bytes keeps only its type.
pub(crate) fn omit_image_data(output: Value) -> Value {
    fn omit(block: Value) -> Value {
        match output_image(&block) {
            Some((mime_type, true)) => json!({ "type": "image", "mimeType": mime_type }),
            _ => block,
        }
    }
    match output {
        Value::Array(blocks) => blocks.into_iter().map(omit).collect(),
        Value::Object(mut object) if object.get("content").is_some_and(Value::is_array) => {
            if let Some(Value::Array(blocks)) = object.get_mut("content") {
                for block in blocks {
                    *block = omit(block.take());
                }
            }
            Value::Object(object)
        }
        other => omit(other),
    }
}

/// The list of threads a batch reported, when every entry is readable.
fn compact_threads(threads: &[Value]) -> Option<Value> {
    if threads.len() > MAX_THREADS {
        return None;
    }
    threads
        .iter()
        .map(|entry| {
            let entry = entry.as_object()?;
            let thread_id = bounded_id(entry.get("threadId"));
            let rolled_back = entry.get("status").and_then(Value::as_str) == Some("rolled_back");
            if thread_id.is_none() && !rolled_back {
                return None;
            }
            let mut compact = Map::new();
            if let Some(thread_id) = thread_id {
                compact.insert("threadId".into(), thread_id.into());
            }
            if rolled_back {
                compact.insert("status".into(), "rolled_back".into());
            }
            Some(Value::Object(compact))
        })
        .collect::<Option<Vec<_>>>()
        .map(Value::Array)
}

/// What the wire keeps of a tool's output (`compactDynamicToolOutput`): the
/// ids, counts and references clients read.
pub fn compact_dynamic_output(value: &Value, tool_name: Option<&str>) -> Option<Value> {
    let reads_thread = tool_name.is_some_and(is_thread_read);
    let mut budget = Budget {
        bytes: if reads_thread {
            MAX_THREAD_READ_BYTES
        } else {
            MAX_PARSED_BYTES
        },
        nodes: MAX_ENVELOPE_NODES,
        exceeded: false,
    };
    let result = read_result(value, &mut budget, 0);
    let mut output = Map::new();
    if result.failed {
        output.insert("isError".into(), true.into());
    }
    if let Some(data) = result.data.as_ref().filter(|_| !budget.exceeded) {
        for key in ["threadId", "messageId", "taskId", "scheduledTaskId"] {
            if let Some(id) = bounded_id(data.get(key)) {
                output.insert(key.into(), id.into());
            }
        }
        if data.get("status").and_then(Value::as_str) == Some("rolled_back") {
            output.insert("status".into(), "rolled_back".into());
        }
        for key in ["linkedCount", "unlinkedCount"] {
            if let Some(count) = data.get(key).and_then(safe_integer) {
                output.insert(key.into(), count.into());
            }
        }
        if let Some(created @ Value::Bool(_)) = data.get("created") {
            output.insert("created".into(), created.clone());
        }
        if let Some(state @ ("open" | "closed" | "merged")) =
            data.get("state").and_then(Value::as_str)
        {
            output.insert("state".into(), state.into());
        }
        if let Some(guides) = read_entries(data.get("guides"), |entry| {
            match entry.get("outcome").and_then(Value::as_str) {
                Some(outcome @ ("started" | "running" | "failed")) => {
                    Some(json!({ "outcome": outcome }))
                }
                _ => None,
            }
        }) {
            output.insert("guides".into(), guides);
        }
        if let Some(checks) = read_entries(data.get("checks"), |entry| {
            entry
                .get("rerun")
                .and_then(Value::as_bool)
                .map(|rerun| json!({ "rerun": rerun }))
        }) {
            output.insert("checks".into(), checks);
        }
        if let Some(message) = data.get("sentMessage").and_then(Value::as_str)
            && !trim(message).is_empty()
            && utf16_len(message) <= SEND_TO_USER_MAX_LENGTH
        {
            output.insert("sentMessage".into(), message.into());
        }
        // The wire carries this compact form, which clients compact again.
        let widget = match data.get("widget").and_then(Value::as_object) {
            Some(widget) => widget.get("id"),
            None => data.get("homeWidgetId"),
        };
        if let Some(widget) = bounded_id(widget) {
            output.insert("homeWidgetId".into(), widget.into());
        }
        if let Some(reference) = data.get("htmlRender").and_then(html_render_reference) {
            output.insert("htmlRender".into(), reference);
        }
        if let Some(reference) = data.get(MCP_APP_OUTPUT_KEY).and_then(mcp_app_reference) {
            output.insert(MCP_APP_OUTPUT_KEY.into(), reference);
        }
        let thread = data.get("thread").and_then(Value::as_object);
        if let Some(thread_id) = bounded_id(thread.and_then(|thread| thread.get("threadId"))) {
            let mut compact = Map::new();
            compact.insert("threadId".into(), thread_id.into());
            if reads_thread
                && !result.failed
                && let Some(thread) = thread
            {
                let title = thread.get("title").and_then(Value::as_str).map(trim);
                if let Some(title) = title.filter(|title| (1..=1024).contains(&utf16_len(title))) {
                    compact.insert("title".into(), title.into());
                }
                let link = thread.get("link").and_then(Value::as_str);
                if let Some(link) = link.filter(|link| utf16_len(link) <= 2048) {
                    compact.insert("link".into(), link.into());
                }
            }
            output.insert("thread".into(), compact.into());
        }
        if let Some(threads) = data.get("threads").and_then(Value::as_array) {
            match compact_threads(threads) {
                Some(threads) => {
                    output.insert("threads".into(), threads);
                }
                // A partial batch or a top-level id would report a false
                // number of threads.
                None => {
                    output.shift_remove("threadId");
                    output.shift_remove("status");
                }
            }
        }
    }
    within_metadata_bytes(output, reads_thread)
}

fn within_metadata_bytes(mut output: Map<String, Value>, reads_thread: bool) -> Option<Value> {
    if output.is_empty() {
        return None;
    }
    let oversized = |output: &Map<String, Value>| {
        talia_json::to_string(output).map_or(true, |text| text.len() > MAX_METADATA_BYTES)
    };
    if !oversized(&output) {
        return Some(output.into());
    }
    for key in ["threads", "threadId", "status", "guides", "checks"] {
        output.shift_remove(key);
    }
    if output
        .get(MCP_APP_OUTPUT_KEY)
        .is_some_and(|app| app.get("csp").is_some())
        && oversized(&output)
        && let Some(Value::Object(app)) = output.get_mut(MCP_APP_OUTPUT_KEY)
    {
        app.shift_remove("csp");
    }
    if oversized(&output) {
        output.shift_remove(MCP_APP_OUTPUT_KEY);
    }
    if reads_thread
        && oversized(&output)
        && let Some(Value::Object(thread)) = output.get_mut("thread")
    {
        thread.retain(|key, _| key == "threadId");
    }
    (!output.is_empty()).then(|| output.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_failure_pattern_compiles() {
        let failure = &*FAILURE;
        for pattern in [
            &failure.hint,
            &failure.plain,
            &failure.cannot_find,
            &failure.does_not_exist,
            &failure.unrecognized,
            &failure.the_term,
            &failure.exit_code,
            &failure.exit_line,
            &failure.exit_colon,
        ] {
            assert!(pattern.is_some());
        }
    }

    #[test]
    fn exit_lines_and_codes_mean_failure() {
        assert!(output_indicates_failure(
            "ok\r\nProcess exited with code 2\r\n"
        ));
        assert!(output_indicates_failure("Exit Code: 1"));
        assert!(!output_indicates_failure("Exit Code: 0"));
        assert!(!output_indicates_failure("exited with code 2 of 3 retries"));
    }

    #[test]
    fn thread_read_is_known_by_every_spelling() {
        for name in [
            "t3_thread_read",
            "mcp__t3-code__t3_thread_read",
            "t3-code.t3_thread_read",
            "t3_code_t3_thread_read completed",
        ] {
            assert!(is_thread_read(name), "{name}");
        }
        assert!(!is_thread_read("mcp__other__t3_thread_read"));
    }
}
