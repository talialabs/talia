//! What is known of a tool call and how updates change it: the tool half of
//! `runtimeModel.ts`.

use serde_json::{Value, json};
use talia_prims::js::{slice, to_lower_case, trim, utf16_len};

use crate::activity;
use crate::js::{Object, filled, head, object, present, put, regex, tail, text, trimmed};
use talia_agent_names as names;

use crate::mcp::{is_own_server, own_tool};
use crate::policy::{ChangedPaths, changed_paths, merge_changed_paths};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallStatus {
    Pending,
    InProgress,
    RequiresAction,
    Completed,
    Failed,
}

impl CallStatus {
    fn of(value: Option<&Value>) -> Option<Self> {
        Some(match value?.as_str()? {
            "pending" => Self::Pending,
            "in_progress" | "inProgress" => Self::InProgress,
            "completed" => Self::Completed,
            "failed" | "cancelled" => Self::Failed,
            _ => return None,
        })
    }

    #[must_use]
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed)
    }
}

/// `AcpToolCallState`
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub kind: Option<String>,
    pub title: Option<String>,
    pub status: Option<CallStatus>,
    pub command: Option<String>,
    pub detail: Option<String>,
    pub data: Object,
    /// Every path any notification of this call named; it only grows.
    pub changed_paths: Option<ChangedPaths>,
    /// The whole command, for the card that asks for an approval.
    pub approval_command: Option<String>,
}

pub(crate) const MAX_CONTENT_TEXT: usize = 65_536;

/// `value.trim().slice(0, max)`
fn metadata(value: Option<&Value>, max: usize) -> String {
    head(trimmed(value).unwrap_or(""), max)
}

fn content_uri(value: Option<&Value>) -> String {
    let uri = metadata(value, 4096);
    if to_lower_case(&uri).starts_with("data:") {
        return String::new();
    }
    uri
}

/// `acpContentBlockDisplayText`
#[must_use]
pub fn content_text(content: &Value) -> Option<String> {
    let of = |key: &str| content.get(key);
    let or = |text: String, other: &str| {
        if text.is_empty() {
            other.to_owned()
        } else {
            text
        }
    };
    Some(match of("type")?.as_str()? {
        "text" => head(of("text")?.as_str()?, MAX_CONTENT_TEXT),
        "resource_link" => {
            let title = metadata(of("title"), 512);
            let label = or(or(title, &metadata(of("name"), 512)), "resource");
            let description = metadata(of("description"), 2048);
            let uri = content_uri(of("uri"));
            let label = if description.is_empty() {
                label
            } else {
                format!("{label}: {description}")
            };
            if uri.is_empty() {
                label
            } else {
                format!("{label}\n{uri}")
            }
        }
        "resource" => {
            let resource = of("resource")?;
            if let Some(text) = resource.get("text").and_then(Value::as_str) {
                return Some(head(text, MAX_CONTENT_TEXT));
            }
            let mime = metadata(resource.get("mimeType"), 256);
            let uri = content_uri(resource.get("uri"));
            let mime = if mime.is_empty() {
                mime
            } else {
                format!(" ({mime})")
            };
            let uri = if uri.is_empty() {
                uri
            } else {
                format!(": {uri}")
            };
            format!("[ACP binary resource{mime}{uri}]")
        }
        "image" => {
            let mime = or(metadata(of("mimeType"), 256), "unknown type");
            let uri = content_uri(of("uri"));
            let uri = if uri.is_empty() {
                uri
            } else {
                format!(": {uri}")
            };
            format!("[ACP image ({mime}){uri}]")
        }
        "audio" => format!(
            "[ACP audio ({})]",
            or(metadata(of("mimeType"), 256), "unknown type")
        ),
        other => {
            let name = or(metadata(Some(&json!(other)), 128), "unknown");
            format!("[Unsupported ACP content: {name}]")
        }
    })
}

fn sanitize_content(content: &[Value]) -> Value {
    let entries = content.iter().map(|entry| {
        let mut kept = Object::new();
        let mut keep = |keys: &[&str]| {
            for key in keys {
                put(&mut kept, key, entry.get(*key).cloned());
            }
        };
        match entry.get("type").and_then(Value::as_str) {
            Some("content") => {
                let text = entry
                    .get("content")
                    .and_then(content_text)
                    .unwrap_or_default();
                return json!({"type": "content", "content": {"type": "text", "text": text}});
            }
            Some("diff") if entry.get("changes").is_some() => keep(&["type", "changes", "patch"]),
            Some("diff") => keep(&["type", "path", "oldText", "newText"]),
            Some("terminal") => keep(&["type", "terminalId"]),
            other => {
                let name = metadata(other.map(|name| json!(name)).as_ref(), 128);
                let name = if name.is_empty() {
                    "unknown".to_owned()
                } else {
                    name
                };
                return json!({"type": "_t3_unknown", "originalType": name, "raw": null});
            }
        }
        Value::Object(kept)
    });
    Value::Array(entries.collect())
}

regex!(IN_BACKTICKS, r"`([^`]+)`");

/// `normalizeCommandValue`; `verbatim` keeps the text as the agent sent it.
fn command_value(value: Option<&Value>, verbatim: bool) -> Option<String> {
    if !verbatim {
        return activity::command_text(value);
    }
    match value? {
        Value::String(text) => filled(text).map(|_| text.clone()),
        Value::Array(parts) => {
            let parts: Vec<&str> = parts
                .iter()
                .filter_map(Value::as_str)
                .filter(|part| filled(part).is_some())
                .collect();
            (!parts.is_empty()).then(|| parts.join(" "))
        }
        _ => None,
    }
}

/// `extractToolCallCommand`
pub(crate) fn command_of(
    raw_input: Option<&Value>,
    title: Option<&str>,
    kind: Option<&str>,
    verbatim: bool,
) -> Option<String> {
    if let Some(input) = object(raw_input) {
        if let Some(command) = command_value(input.get("command"), verbatim) {
            return Some(command);
        }
        if let Some(executable) = trimmed(input.get("executable")) {
            return Some(match command_value(input.get("args"), verbatim) {
                Some(args) => format!("{executable} {args}"),
                None => executable.to_owned(),
            });
        }
    }
    // Only commands may be read from a title.
    if kind != Some("execute") {
        return None;
    }
    let found = IN_BACKTICKS.captures(title?)?;
    let shown = filled(&found[1])?;
    Some(if verbatim {
        found[1].to_owned()
    } else {
        shown.to_owned()
    })
}

fn filled_path(value: Option<&Value>) -> Option<&str> {
    value?.as_str().filter(|path| filled(path).is_some())
}

fn locations_of(call: &Object) -> Option<Value> {
    let given = call.get("locations");
    if given.is_some_and(|given| given.is_null() || given.as_array().is_some_and(Vec::is_empty)) {
        return Some(json!([]));
    }
    let mut seen: Vec<String> = Vec::new();
    let mut locations: Vec<Value> = Vec::new();
    let mut push = |path: Option<&str>, whole: Option<&Value>| {
        if let Some(path) = path
            && !seen.iter().any(|known| known == path)
        {
            seen.push(path.to_owned());
            locations.push(whole.cloned().unwrap_or_else(|| json!({"path": path})));
        }
    };
    for location in given.and_then(Value::as_array).into_iter().flatten() {
        push(filled_path(location.get("path")), Some(location));
    }
    for entry in call
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if entry.get("type").and_then(Value::as_str) == Some("diff") {
            push(filled_path(entry.get("path")), None);
        }
    }
    for key in ["rawInput", "rawOutput"] {
        if let Some(record) = object(call.get(key)) {
            for key in ["path", "filePath", "file_path"] {
                push(filled_path(record.get(key)), None);
            }
        }
    }
    (!locations.is_empty()).then_some(Value::Array(locations))
}

const OUTPUT_MAX: usize = 8_000;
pub const TRUNCATED: &str = "[Earlier output truncated]\n\n";

/// The end to keep of an output that is too long.
fn retained_tail(text: &str) -> Option<String> {
    let length = utf16_len(text);
    if length <= OUTPUT_MAX
        || (text.starts_with(TRUNCATED) && length <= OUTPUT_MAX + TRUNCATED.len())
    {
        return None;
    }
    Some(
        tail(text, OUTPUT_MAX)
            .trim_start_matches('\u{fffd}')
            .to_owned(),
    )
}

fn bound(text: &str) -> String {
    retained_tail(text).map_or_else(|| text.to_owned(), |tail| format!("{TRUNCATED}{tail}"))
}

const RAW_OUTPUT_TEXT: [&str; 4] = ["content", "stdout", "stderr", "output"];

fn bound_raw_output(output: &Value) -> Value {
    let mut bounded = output.clone();
    if let Value::Object(record) = &mut bounded {
        for field in RAW_OUTPUT_TEXT {
            if let Some(Value::String(text)) = record.get_mut(field)
                && utf16_len(text) > OUTPUT_MAX
            {
                *text = bound(text);
            }
        }
    }
    bounded
}

/// The text of an entry of a tool call's content.
fn entry_text(entry: &Value) -> Option<&str> {
    let content = entry.get("content")?;
    if entry.get("type")? != "content" || content.get("type")? != "text" {
        return None;
    }
    content.get("text")?.as_str()
}

fn text_entry(text: &str) -> Value {
    json!({"type": "content", "content": {"type": "text", "text": text}})
}

/// The text of a tool call's content, and the content with no more text in it
/// than is kept.
fn extract_content(content: &[Value]) -> (Option<String>, Vec<Value>) {
    let shown = |entry: &Value| entry_text(entry).and_then(filled).map(str::to_owned);
    let chunks: Vec<Option<String>> = content.iter().map(shown).collect();
    let joined = chunks
        .iter()
        .flatten()
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    let Some(tail) = retained_tail(&joined) else {
        let bounded = content.iter().map(|entry| match entry_text(entry) {
            Some(text) if utf16_len(text) > OUTPUT_MAX => {
                text_entry(&bound(filled(text).unwrap_or(text)))
            }
            _ => entry.clone(),
        });
        return ((!joined.is_empty()).then_some(joined), bounded.collect());
    };
    // Hand the kept end back to the entries it came from.
    let start = utf16_len(&joined) - utf16_len(&tail);
    let (mut offset, mut seen, mut marked) = (0, false, false);
    let mut kept = Vec::new();
    for (entry, chunk) in content.iter().zip(&chunks) {
        if entry_text(entry).is_none() {
            kept.push(entry.clone());
            continue;
        }
        let Some(chunk) = chunk else { continue };
        offset += usize::from(std::mem::replace(&mut seen, true));
        let from = offset;
        offset += utf16_len(chunk);
        if offset <= start {
            continue;
        }
        let cut = i64::try_from(start.saturating_sub(from)).unwrap_or(0);
        let piece = slice(chunk, cut, None);
        kept.push(if std::mem::replace(&mut marked, true) {
            text_entry(&piece)
        } else {
            text_entry(&format!("{TRUNCATED}{piece}"))
        });
    }
    (Some(format!("{TRUNCATED}{tail}")), kept)
}

fn item_type(kind: Option<&str>) -> &'static str {
    match kind {
        Some("execute") => "command_execution",
        Some("edit" | "delete" | "move") => "file_change",
        Some("search" | "fetch") => "web_search",
        _ => "dynamic_tool_call",
    }
}

const FALLBACK_SUMMARY: &str = "Tool";

/// Reads a `tool_call` or `tool_call_update` (`makeToolCallState`).
#[must_use]
pub fn tool_call(call: &Object, fallback: Option<CallStatus>) -> Option<ToolCall> {
    let id = trimmed(call.get("toolCallId"))?;
    let title = trimmed(call.get("title"));
    let kind = trimmed(call.get("kind"));
    let command = command_of(call.get("rawInput"), title, kind, false);
    let content = call.get("content").and_then(Value::as_array);
    let (content_text, content) = match content {
        Some(content) => {
            let (text, content) = extract_content(content);
            (text, Some(content))
        }
        None => (None, None),
    };
    let named =
        title.filter(|title| !matches!(to_lower_case(title).as_str(), "terminal" | "tool call"));
    let mut data = Object::new();
    data.insert("toolCallId".to_owned(), json!(id));
    // A field sent as `null` is cleared; `merge_tool_call` reads these marks.
    for (key, given) in [
        ("name", "name"),
        ("title", "title"),
        ("kind", "kind"),
        ("status", "status"),
        ("content", "content"),
        ("rawInput", "rawInput"),
        ("meta", "_meta"),
    ] {
        if call.get(given).is_some_and(Value::is_null) {
            data.insert(key.to_owned(), Value::Null);
        }
    }
    put(&mut data, "name", present(call, "name").cloned());
    put(&mut data, "kind", kind);
    put(&mut data, "title", title);
    put(&mut data, "command", command.clone());
    put(&mut data, "rawInput", call.get("rawInput").cloned());
    put(&mut data, "meta", object(call.get("_meta")).cloned());
    put(
        &mut data,
        "rawOutput",
        call.get("rawOutput").map(bound_raw_output),
    );
    put(
        &mut data,
        "content",
        content.map(|content| sanitize_content(&content)),
    );
    put(&mut data, "locations", locations_of(call));
    let seeded = title.is_some() || kind.is_some() || command.is_some() || content_text.is_some();
    let detail = command.as_deref().or(named).or(content_text.as_deref());
    let shown = seeded.then(|| {
        let fallback = title.unwrap_or(FALLBACK_SUMMARY);
        activity::presentation(item_type(kind), title, detail, &data, fallback)
    });
    let (summary, detail) = shown.unzip();
    let changed = changed_paths(call);
    Some(ToolCall {
        id: id.to_owned(),
        kind: kind.map(str::to_owned),
        // An update leaves out a title that did not change.
        title: summary.filter(|summary| {
            !summary.is_empty() && (title.is_some() || summary != FALLBACK_SUMMARY)
        }),
        status: CallStatus::of(call.get("status")).or(fallback),
        command,
        detail: detail.flatten().filter(|detail| !detail.is_empty()),
        data,
        changed_paths: some_paths(changed),
        approval_command: None,
    })
}

fn some_paths(paths: ChangedPaths) -> Option<ChangedPaths> {
    (paths != ChangedPaths::default()).then_some(paths)
}

fn is_empty_record(value: Option<&Value>) -> bool {
    object(value).is_some_and(Object::is_empty)
}

/// `mergeToolCallState`
#[must_use]
pub fn merge_tool_call(previous: Option<&ToolCall>, next: &ToolCall) -> ToolCall {
    let cleared = |key: &str| next.data.get(key).is_some_and(Value::is_null);
    let of = |field: fn(&ToolCall) -> Option<String>| previous.and_then(field);
    let or_previous = |own: Option<String>, key: &str, field: fn(&ToolCall) -> Option<String>| {
        if cleared(key) {
            own
        } else {
            own.or_else(|| of(field))
        }
    };
    let own_kind = next
        .kind
        .clone()
        .or_else(|| text(&next.data, "kind").map(str::to_owned));
    let input = next.data.get("rawInput");
    let new_input = input.is_some() && !is_empty_record(input);
    let approval = next.approval_command.clone();
    ToolCall {
        id: next.id.clone(),
        kind: or_previous(own_kind, "kind", |call| call.kind.clone()),
        title: or_previous(next.title.clone(), "title", |call| call.title.clone()),
        status: if cleared("status") {
            next.status
        } else {
            next.status
                .or_else(|| previous.and_then(|call| call.status))
        },
        command: next
            .command
            .clone()
            .or_else(|| of(|call| call.command.clone())),
        detail: next
            .detail
            .clone()
            .or_else(|| of(|call| call.detail.clone())),
        approval_command: if new_input {
            approval
        } else {
            approval.or_else(|| of(|call| call.approval_command.clone()))
        },
        data: activity::merge_data(previous.map(|call| &call.data), &next.data),
        changed_paths: some_paths(merge_changed_paths(
            previous.and_then(|call| call.changed_paths.as_ref()),
            next.changed_paths.as_ref(),
        )),
    }
}

/// How much output a call has shown so far (`toolCallProgressLength`).
#[must_use]
pub fn progress_length(call: &ToolCall) -> usize {
    let content = call.data.get("content").and_then(Value::as_array);
    let content = content
        .into_iter()
        .flatten()
        .filter_map(entry_text)
        .map(utf16_len)
        .sum();
    let raw = object(call.data.get("rawOutput")).map_or(0, |raw| {
        let texts = RAW_OUTPUT_TEXT.iter().filter_map(|field| text(raw, field));
        texts.map(utf16_len).sum()
    });
    call.detail
        .as_deref()
        .map_or(0, utf16_len)
        .max(content)
        .max(raw)
}

fn content_texts(call: &ToolCall) -> Vec<&str> {
    let content = call.data.get("content").and_then(Value::as_array);
    let content = content.into_iter().flatten();
    content
        .map(|entry| entry_text(entry).unwrap_or(""))
        .collect()
}

/// `toolCallVisibleOutputChanged`
#[must_use]
pub fn visible_output_changed(previous: &ToolCall, next: &ToolCall) -> bool {
    previous.detail != next.detail
        || previous.data.get("locations") != next.data.get("locations")
        || content_texts(previous) != content_texts(next)
        || previous.data.get("rawOutput") != next.data.get("rawOutput")
}

/// The MCP server and tool a call goes to, and its input when it is not the
/// call's own.
#[derive(Debug, Clone, PartialEq)]
pub struct McpIdentity {
    pub server: String,
    pub tool: String,
    pub input: Option<Object>,
}

regex!(
    TITLE_CALL,
    r"(?i)^(?:@|mcp[-_]{1,2})?(?:t3[-_ ]?code|talia)[-_.:/ ]{1,3}([A-Za-z0-9][A-Za-z0-9_.-]*)(?::.*)?$"
);
regex!(
    TITLE_SUFFIX_CALL,
    r"(?i)^([A-Za-z0-9][A-Za-z0-9_.-]*?)(?: \((?:t3[-_ ]?code|talia) MCP Server\)(?::|$)|[-_.](?:t3[-_ ]?code|talia)$)"
);
regex!(BARE_TITLE_CALL, r"^([A-Za-z0-9_]+)(?::\s*\{|$)");
regex!(RUNNING_TITLE, r"^Run(?:ning)? ([^\s?]+)\??$");
regex!(QUALIFIED, r"(?i)^mcp__(.+?)__(.+)$");
regex!(OWN_SERVER, r"(?i)^(?:t3[-_ ]?code|talia)$");
// Upstream's two have a look around, which `fallback_call` does by hand.
regex!(
    FALLBACK_CALL,
    r#"(?:^|[\s"'=])acp-mcp-call[\s"']+([A-Za-z0-9_.-]+)"#
);
regex!(HEREDOC_START, r#"<<-?\s*['"\\]?([^\s'"\\<>;&|()]+)"#);
regex!(STDIN_ARGUMENT, r"^\s+-(?:\s|$)");
// A tool run as a program named after it, and the proxy's arguments after that.
regex!(COMMAND_CALL, r"^\s*(mcp__[A-Za-z0-9_.-]+)((?:\s[\s\S]*)?)$");
regex!(
    PROXY_ARGUMENTS,
    r"^\s+([A-Za-z0-9_.-]+)(?:\s+--arguments(?:=|\s+)([\s\S]*))?$"
);
regex!(HELP, r"^\s*(?:--help|-h)\s*$");
// What Hermes renames this server to: a hash of the session ends it.
regex!(HERMES_SERVER, r"^editor_(?:t3_?code|talia)_[0-9a-f]{8}$");

const OWN: &str = "t3-code";
const PROXY: &str = "tool_call";

/// A call through this server's `tool_call` tool is a call of the tool it names.
fn unwrap_proxy(identity: McpIdentity, raw: Option<&Object>) -> McpIdentity {
    if !OWN_SERVER.is_match(&identity.server) || identity.tool != PROXY {
        return identity;
    }
    let Some(raw) = raw else { return identity };
    let inner = if text(raw, "name").is_some() {
        Some(raw)
    } else {
        object(raw.get("arguments")).or_else(|| object(raw.get("tool_input")))
    };
    let name = inner.and_then(|inner| trimmed(inner.get("name")));
    match name {
        Some(name) if name != PROXY && name != "tool_search" => McpIdentity {
            server: OWN.to_owned(),
            tool: name.to_owned(),
            input: Some(
                inner
                    .and_then(|inner| object(inner.get("arguments")))
                    .cloned()
                    .unwrap_or_default(),
            ),
        },
        _ => identity,
    }
}

pub(crate) fn own_known(tool: &str) -> Option<&'static str> {
    own_tool(tool).filter(|known| *known == names::stored(tool))
}

/// `acpMcpFallbackInput`: the JSON object a command line gives, if it can be told.
fn fallback_input(value: &str) -> Option<Object> {
    let value = trim(value);
    let unquoted = value
        .strip_prefix('\'')
        .and_then(|value| value.strip_suffix('\''));
    std::iter::once(value)
        .chain(unquoted)
        .find_map(|candidate| {
            let mut parsed: Value = talia_json::from_str(candidate).ok()?;
            if let Value::String(inner) = &parsed {
                parsed = talia_json::from_str(inner).ok()?;
            }
            match parsed {
                Value::Object(object) => Some(object),
                _ => None,
            }
        })
}

/// The first `acp-mcp-call <tool of this server>` that a command runs. Heredoc
/// bodies and comment lines are text to the shell, and another name is only a
/// mention.
fn fallback_call(command: &str) -> Option<McpIdentity> {
    let mut heredoc: Option<&str> = None;
    let mut next = 0;
    for line in command.split('\n') {
        let offset = next;
        next += line.len() + 1;
        if let Some(end) = heredoc {
            if trim(line) == end {
                heredoc = None;
            }
            continue;
        }
        if trim(line).starts_with('#') {
            continue;
        }
        heredoc = HEREDOC_START
            .captures_iter(line)
            .find(|found| {
                found
                    .get(0)
                    .is_some_and(|all| !line[..all.start()].ends_with(['<', '\'', '"']))
            })
            .and_then(|found| found.get(1))
            .map(|end| end.as_str());
        for found in FALLBACK_CALL.captures_iter(line) {
            let (Some(all), Some(tool)) = (found.get(0), found.get(1)) else {
                continue;
            };
            let tool = tool.as_str();
            let glued = line[all.end()..]
                .chars()
                .next()
                .is_some_and(|ch| !ch.is_whitespace());
            if glued || (tool != PROXY && own_known(tool).is_none()) {
                continue;
            }
            // The arguments may span lines, end with the line, or come on
            // standard input from a heredoc.
            let args = &command[offset + all.end()..];
            let stdin = match heredoc {
                Some(end) if STDIN_ARGUMENT.is_match(args) => command
                    .get(next..)
                    .unwrap_or("")
                    .split('\n')
                    .take_while(|line| trim(line) != end)
                    .collect::<Vec<_>>()
                    .join("\n"),
                _ => String::new(),
            };
            let input = fallback_input(args)
                .or_else(|| fallback_input(args.split('\n').next().unwrap_or("")))
                .or_else(|| fallback_input(&stdin));
            return Some(McpIdentity {
                server: OWN.to_owned(),
                tool: tool.to_owned(),
                input,
            });
        }
    }
    None
}

/// `extractMcpToolCallIdentity`. A call of this server has the names that it is
/// stored with, whatever the agent was given.
#[must_use]
pub fn mcp_identity(call: &ToolCall) -> Option<McpIdentity> {
    let found = named_identity(call)?;
    if !OWN_SERVER.is_match(&found.server) {
        return Some(found);
    }
    Some(McpIdentity {
        server: names::stored_server(&found.server.to_ascii_lowercase()).to_owned(),
        tool: names::stored(&found.tool).to_owned(),
        input: found.input,
    })
}

fn named_identity(call: &ToolCall) -> Option<McpIdentity> {
    let raw = object(call.data.get("rawInput"));
    let meta = object(call.data.get("meta"));
    let of = |record: Option<&Object>, key: &str| {
        trimmed(record.and_then(|record| record.get(key))).map(str::to_owned)
    };
    let own = |tool: &str| McpIdentity {
        server: OWN.to_owned(),
        tool: tool.to_owned(),
        input: None,
    };
    let marked = meta.and_then(|meta| meta.get("is_mcp_tool_call")) == Some(&Value::Bool(true));
    if let (true, Some(server), Some(tool)) = (marked, of(raw, "server"), of(raw, "tool")) {
        return Some(unwrap_proxy(
            McpIdentity {
                server,
                tool,
                input: None,
            },
            raw,
        ));
    }
    // Antigravity's own way to MCP tools that it did not list to the model.
    if let (Some(server), Some(tool)) = (of(raw, "ServerName"), of(raw, "ToolName")) {
        let input = object(raw.and_then(|raw| raw.get("Arguments")));
        let identity = McpIdentity {
            server,
            tool,
            input: input.cloned(),
        };
        return Some(unwrap_proxy(identity, input));
    }
    // Kiro names the server in its `_meta` and the call as `<server>::<tool>`.
    let kiro = object(meta.and_then(|meta| meta.get("kiro")));
    let kiro = kiro.and_then(|kiro| text(kiro, "serverName"));
    if let (Some(server), Some(id)) = (kiro.filter(|it| !it.is_empty()), of(raw, "tool_id")) {
        let tool = id.strip_prefix(server).and_then(|it| it.strip_prefix("::"));
        if let Some(tool) = tool.filter(|it| !it.is_empty()) {
            return Some(McpIdentity {
                server: server.to_owned(),
                tool: tool.to_owned(),
                input: None,
            });
        }
    }
    let claude = object(meta.and_then(|meta| meta.get("claudeCode")));
    let goose = object(meta.and_then(|meta| meta.get("goose")));
    let goose = object(goose.and_then(|goose| goose.get("toolCall")));
    let server = of(meta, "serverId");
    let tool = of(meta, "toolName");
    match (&server, &tool) {
        (Some(server), Some(tool)) if OWN_SERVER.is_match(server) => {
            let ends = |known: &str| {
                tool.strip_suffix(known).is_some_and(|rest| {
                    rest.is_empty() || !rest.ends_with(|ch: char| ch.is_ascii_alphanumeric())
                })
            };
            if ends(PROXY) {
                return Some(unwrap_proxy(own(PROXY), raw));
            }
            let known = tool
                .char_indices()
                .filter_map(|(at, _)| own_known(&tool[at..]))
                .find(|known| ends(known));
            if let Some(known) = known {
                return Some(own(known));
            }
        }
        _ => {}
    }
    // Goose names built-ins this way too, so only a foreign origin counts.
    let foreign = |name: &String| !OWN_SERVER.is_match(name);
    let extension = of(goose, "extensionName");
    if server.as_ref().is_some_and(foreign) || extension.as_ref().is_some_and(foreign) {
        let (server, tool) = (server?, tool?);
        let prefixed = [format!("mcp__{server}__"), format!("mcp::{server}::")];
        let stripped = prefixed.iter().find_map(|prefix| tool.strip_prefix(prefix));
        let tool = stripped.unwrap_or(&tool).to_owned();
        return (!tool.is_empty()).then_some(McpIdentity {
            server,
            tool,
            input: None,
        });
    }
    // OMP calls a tool by writing its arguments to a device named after it.
    let device = raw.and_then(|raw| text(raw, "path"));
    if let (Some(device), Some(content)) = (
        device.and_then(|path| path.strip_prefix("xd://")),
        raw.and_then(|raw| text(raw, "content")),
    ) {
        let tool = TITLE_CALL.captures(device);
        if let Some(known) = tool.and_then(|found| own_known(&found[1])) {
            return Some(McpIdentity {
                input: fallback_input(content),
                ..own(known)
            });
        }
    }
    // Before the titles, so that a `__` in an argument names no other server.
    if let Some(found) = call
        .command
        .as_deref()
        .and_then(|it| COMMAND_CALL.captures(it))
        && !HELP.is_match(&found[2])
    {
        let tool = TITLE_CALL.captures(&found[1]);
        let tool = tool
            .as_ref()
            .and_then(|tool| tool.get(1))
            .map(|it| it.as_str());
        if tool == Some(PROXY) {
            let proxied = PROXY_ARGUMENTS.captures(&found[2]);
            let mut inner = Object::new();
            if let Some(proxied) = &proxied {
                inner.insert("name".to_owned(), proxied[1].into());
                let arguments = proxied.get(2).and_then(|it| fallback_input(it.as_str()));
                if let Some(arguments) = arguments {
                    inner.insert("arguments".to_owned(), arguments.into());
                }
            }
            return Some(unwrap_proxy(own(PROXY), Some(&inner)));
        }
        if let Some(known) = tool.and_then(own_known) {
            return Some(own(known));
        }
    }
    let candidates = [
        trimmed(call.data.get("name")),
        trimmed(meta.and_then(|meta| meta.get("toolName"))),
        trimmed(claude.and_then(|claude| claude.get("toolName"))),
        trimmed(goose.and_then(|goose| goose.get("toolName"))),
        trimmed(call.data.get("title")),
    ];
    for name in candidates.into_iter().flatten() {
        let qualified = QUALIFIED.captures(name);
        if let Some(found) = &qualified
            && HERMES_SERVER.is_match(&found[1])
            && let Some(known) = own_known(&found[2])
        {
            return Some(own(known));
        }
        if let Some(found) = qualified
            && !OWN_SERVER.is_match(&found[1])
        {
            return Some(McpIdentity {
                server: found[1].to_owned(),
                tool: found[2].to_owned(),
                input: None,
            });
        }
        let running = RUNNING_TITLE.captures(name);
        let name = running
            .as_ref()
            .map_or(name, |found| found.get(1).map_or("", |m| m.as_str()));
        let qualified = TITLE_CALL
            .captures(name)
            .or_else(|| TITLE_SUFFIX_CALL.captures(name));
        if qualified.as_ref().is_some_and(|found| &found[1] == PROXY) {
            return Some(unwrap_proxy(own(PROXY), raw));
        }
        let found = qualified.or_else(|| BARE_TITLE_CALL.captures(name));
        if let Some(known) = found.and_then(|found| own_known(&found[1])) {
            return Some(own(known));
        }
    }
    // An agent without MCP runs `acp-mcp-call` in its shell. pi-acp reports the
    // command line only as the title.
    let title = call.data.get("title").and_then(Value::as_str);
    [call.command.as_deref(), title]
        .into_iter()
        .flatten()
        .find_map(command_identity)
}

/// The tool of this server that a command line calls with `acp-mcp-call`.
pub(crate) fn command_identity(line: &str) -> Option<McpIdentity> {
    let identity = fallback_call(line)?;
    let input = identity.input.clone();
    let mut identity = unwrap_proxy(identity, input.as_ref());
    identity.tool = names::stored(&identity.tool).to_owned();
    Some(identity)
}

/// Whether a server name is this server's own.
#[must_use]
pub fn is_own_identity(identity: &McpIdentity) -> bool {
    is_own_server(trim(&identity.server))
}
