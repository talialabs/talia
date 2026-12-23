//! An app of an MCP server in the answer: which tool call shows one, and what the app and its host
//! say to each other (`packages/client-runtime/src/mcpApps/host.ts`, ported message by message).
//!
//! The app is a page somebody else wrote. Everything it says comes through [`Host::receive`], which
//! decides what it may ask for; what only a person may allow is allowed by the caller, before the
//! call named in [`Ask`] is made.

use std::collections::HashMap;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value, json};

pub const PROTOCOL: &str = "2026-01-26";
/// How tall an app may make itself, and how tall it stands before it says.
pub const HEIGHTS: (u32, u32) = (80, 2000);
pub const DEFAULT_HEIGHT: u32 = 320;
/// The longest message an app may send.
pub const MAX_MESSAGE: usize = 256 * 1024;
const MAX_PENDING: usize = 16;
const MAX_NAME: usize = 256;
const MAX_URI: usize = 4096;
const MAX_DOWNLOAD_NAME: usize = 200;

/// The app a tool call shows (`McpAppReference`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    pub attachment: String,
    pub server: String,
    pub tool: String,
    pub uri: String,
    /// The origins the server declared, which its document may reach. Told back to the app.
    pub csp: Option<Value>,
    pub border: Option<bool>,
    /// The server declared that it writes the clipboard (`permissions.clipboardWrite`). A camera,
    /// a microphone and a place are not given whatever it declared: the app runs on the server,
    /// whose devices they would be.
    pub copies: bool,
}

fn bounded(value: &Value) -> Option<String> {
    let text = value.as_str()?;
    (!trimmed(text).is_empty() && text.encode_utf16().count() <= MAX_NAME).then(|| text.to_owned())
}

/// `claudeMcpToolName`: how Claude Code names a tool of a server.
fn claude_name(server: &str, tool: &str) -> String {
    let part = |name: &str| -> String {
        (name.chars())
            .flat_map(|c| match c {
                c if c.is_ascii_alphanumeric() || c == '_' || c == '-' => vec![c],
                c => vec!['_'; c.len_utf16()],
            })
            .collect()
    };
    let mut prefix = part(server);
    if server.starts_with("claude.ai ") {
        while prefix.contains("__") {
            prefix = prefix.replace("__", "_");
        }
        prefix = prefix.strip_prefix('_').unwrap_or(&prefix).to_owned();
        prefix = prefix.strip_suffix('_').unwrap_or(&prefix).to_owned();
    }
    format!("mcp__{prefix}__{}", part(tool))
}

/// An app in a thread: which call shows it, for what is asked of the server about it.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub app: App,
    /// The thread the call is of; a fork shows its source's.
    pub thread: String,
    pub item: String,
    /// The side chat it is shown in, set where it is drawn.
    pub side: Option<String>,
}

/// The app a tool call shows, if it shows one (`mcpAppFromToolItem`): its output names one, and the
/// call was to the tool it names.
#[must_use]
pub fn of(name: &str, output: &Value) -> Option<App> {
    if !name.contains('.') && !name.starts_with("mcp__") {
        return None;
    }
    let said = &output["t3McpApp"];
    let attachment = bounded(&said["attachmentId"])?;
    let server = bounded(&said["server"])?;
    let tool = bounded(&said["tool"])?;
    let uri = said["resourceUri"].as_str()?;
    if uri.encode_utf16().count() > MAX_URI || !uri.starts_with("ui://") {
        return None;
    }
    if name != format!("{server}.{tool}") && name != claude_name(&server, &tool) {
        return None;
    }
    Some(App {
        csp: csp(&said["csp"]),
        border: said["prefersBorder"].as_bool(),
        copies: said["permissions"]["clipboardWrite"].is_object(),
        uri: uri.to_owned(),
        attachment,
        server,
        tool,
    })
}

/// `readMcpAppCsp`: only origins with a scheme, so that nothing widens the policy.
fn csp(value: &Value) -> Option<Value> {
    let origin = |text: &str| {
        let Some((scheme, rest)) = text.split_once("://") else {
            return false;
        };
        let scheme = scheme.to_ascii_lowercase();
        if !["http", "https", "ws", "wss"].contains(&scheme.as_str()) {
            return false;
        }
        let rest = rest.strip_prefix("*.").unwrap_or(rest);
        let (host, port) = rest
            .split_once(':')
            .map_or((rest, None), |(h, p)| (h, Some(p)));
        let label = |label: &str| {
            !label.is_empty()
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        };
        let port = port.is_none_or(|port| {
            (1..=5).contains(&port.len()) && port.bytes().all(|b| b.is_ascii_digit())
        });
        host.split('.').all(label) && port
    };
    let mut kept = Map::new();
    for key in [
        "connectDomains",
        "resourceDomains",
        "frameDomains",
        "baseUriDomains",
    ] {
        let domains: Vec<&str> = (value[key].as_array().into_iter().flatten())
            .filter_map(Value::as_str)
            .filter(|domain| domain.len() <= 256 && origin(domain))
            .take(32)
            .collect();
        if !domains.is_empty() {
            kept.insert(key.to_owned(), json!(domains));
        }
    }
    (!kept.is_empty()).then_some(Value::Object(kept))
}

/// `clampMcpAppHeight`.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped first"
)]
pub fn height(said: f64) -> u32 {
    if !said.is_finite() {
        return DEFAULT_HEIGHT;
    }
    said.clamp(f64::from(HEIGHTS.0), f64::from(HEIGHTS.1))
        .round() as u32
}

/// `mcpAppStyleVariables`: the theme of this app under the names the protocol gives them.
#[must_use]
pub fn style_variables(theme: impl Fn(&str) -> Option<String>) -> Value {
    const PAIRS: [(&str, &str); 22] = [
        ("--color-background-primary", "--background"),
        ("--color-background-secondary", "--card"),
        ("--color-background-tertiary", "--muted"),
        ("--color-background-inverse", "--foreground"),
        ("--color-background-info", "--info"),
        ("--color-background-danger", "--destructive-surface"),
        ("--color-background-warning", "--warning-surface"),
        ("--color-text-primary", "--foreground"),
        ("--color-text-secondary", "--muted-foreground"),
        ("--color-text-tertiary", "--muted-foreground"),
        ("--color-text-inverse", "--background"),
        ("--color-text-info", "--info-foreground"),
        ("--color-text-danger", "--destructive-foreground"),
        ("--color-text-success", "--success-foreground"),
        ("--color-text-warning", "--warning-foreground"),
        ("--color-border-primary", "--border"),
        ("--color-border-secondary", "--input"),
        ("--color-border-danger", "--destructive"),
        ("--color-ring-primary", "--ring"),
        ("--font-sans", "--font-sans"),
        ("--font-mono", "--font-mono"),
        ("--border-radius-md", "--radius"),
    ];
    let variables = PAIRS.iter().filter_map(|(name, from)| {
        let value = theme(from).filter(|value| !value.is_empty())?;
        Some(((*name).to_owned(), Value::String(value)))
    });
    Value::Object(variables.collect())
}

/// A file an app asks to have saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Download {
    Bytes {
        name: String,
        mime: String,
        bytes: Vec<u8>,
    },
    /// To be read from the app's server first.
    Link {
        name: String,
        uri: String,
        mime: Option<String>,
    },
}

impl Download {
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Bytes { name, .. } | Self::Link { name, .. } => name,
        }
    }
}

/// `mcpResourceBytes`: what a resource holds, as text or as base64.
#[must_use]
pub fn resource_bytes(content: &Value) -> Option<Vec<u8>> {
    if let Some(text) = content["text"].as_str() {
        return Some(text.as_bytes().to_vec());
    }
    let blob: String = (content["blob"].as_str()?.chars())
        .filter(|c| *c != '\r' && *c != '\n')
        .collect();
    STANDARD.decode(blob).ok()
}

fn download_name(uri: &Value, name: &Value) -> String {
    let named = name.as_str().filter(|name| !trimmed(name).is_empty());
    let raw = named.unwrap_or_else(|| {
        let Some(uri) = uri.as_str() else {
            return "download";
        };
        let path = uri.split(['?', '#']).next().unwrap_or_default();
        path.split('/')
            .rfind(|part| !part.is_empty())
            .unwrap_or("download")
    });
    let mut safe = String::new();
    let mut length = 0;
    for c in raw.chars() {
        let next = match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
            c if u32::from(c) < 32 => '-',
            c => c,
        };
        length += next.len_utf16();
        if length > MAX_DOWNLOAD_NAME {
            break;
        }
        safe.push(next);
    }
    if safe.is_empty() {
        "download".to_owned()
    } else {
        safe
    }
}

fn downloads(contents: &Value) -> Option<Vec<Download>> {
    let contents = contents.as_array().filter(|list| !list.is_empty())?;
    contents
        .iter()
        .map(|entry| {
            let kind = entry["type"].as_str()?;
            if kind == "resource" && entry["resource"].is_object() {
                let resource = &entry["resource"];
                Some(Download::Bytes {
                    bytes: resource_bytes(resource)?,
                    name: download_name(&resource["uri"], &resource["name"]),
                    mime: (resource["mimeType"].as_str())
                        .unwrap_or("application/octet-stream")
                        .to_owned(),
                })
            } else if kind == "resource_link" {
                let uri = entry["uri"].as_str()?;
                Some(Download::Link {
                    name: download_name(&entry["uri"], &entry["name"]),
                    uri: uri.to_owned(),
                    mime: entry["mimeType"].as_str().map(str::to_owned),
                })
            } else {
                None
            }
        })
        .collect()
}

/// Whether the MCP SDK takes this content block; it refuses a whole message over one it does not.
fn is_block(block: &Value) -> bool {
    let text = |value: &Value, keys: &[&str]| keys.iter().all(|key| value[*key].is_string());
    match block["type"].as_str() {
        Some("resource") => {
            let resource = &block["resource"];
            resource["uri"].is_string()
                && (resource["text"].is_string() || resource["blob"].is_string())
        }
        Some("text") => text(block, &["text"]),
        Some("image" | "audio") => text(block, &["data", "mimeType"]),
        Some("resource_link") => text(block, &["uri", "name"]),
        _ => false,
    }
}

/// `normalizeMcpAppToolResult`.
#[must_use]
pub fn tool_result(result: &Value) -> Value {
    let content = result["content"].as_array();
    let content: Vec<&Value> = content
        .into_iter()
        .flatten()
        .filter(|b| is_block(b))
        .collect();
    let mut kept = json!({ "content": content });
    if result["structuredContent"].is_object() {
        kept["structuredContent"] = result["structuredContent"].clone();
    }
    if result["isError"] == true {
        kept["isError"] = Value::Bool(true);
    }
    if result["_meta"].is_object() {
        kept["_meta"] = result["_meta"].clone();
    }
    kept
}

/// What an app asked for that the caller has to do. Each is answered with [`Host::answered`].
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    /// Only a tool its server lets an app call; a person allows one that changes something.
    CallTool {
        name: String,
        arguments: Value,
    },
    ReadResource {
        uri: String,
    },
    /// An `http(s)` address. Only after a press in the app.
    OpenLink {
        url: String,
    },
    /// A person allows it, and sees the words.
    SendMessage {
        text: String,
    },
    UpdateContext {
        content: Option<Value>,
        structured: Option<Value>,
    },
    Fullscreen {
        on: bool,
    },
    /// A person allows it.
    Download(Vec<Download>),
}

/// What comes of one message.
#[derive(Clone, Debug, PartialEq)]
pub enum Out {
    /// To the app.
    Post(Value),
    Ask(u32, Ask),
    /// The app says how tall it is.
    Height(f64),
    /// The app asks to be closed.
    Close,
}

/// Why a call an app asked for gave nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// This app would not (`McpAppHostRefusal`): a person said no, or it may not be done.
    Host(String),
    /// It was tried and did not work.
    Failed(String),
}

/// What the app is told of a call the server turned down. `McpAppRequestError.message` of the web
/// is made from the reason and is not on the wire; the cause stays with us, as it does there.
#[must_use]
pub fn server_words(tag: &str, text: &str) -> String {
    if tag != "McpAppRequestError" {
        return text.to_owned();
    }
    let error: Value = serde_json::from_str(text).unwrap_or_default();
    match error["reason"].as_str() {
        Some("not-an-app") => "This tool call has no MCP app.",
        Some("provider-unsupported") => "This thread's provider cannot run MCP app requests.",
        Some("session-stopped") => {
            "The app's thread is not running. Send a message in the thread that created it to use \
             the app again."
        }
        Some("tool-not-callable") => "This app cannot call that tool.",
        Some("unsupported-content") => "Only text and structured content are supported.",
        Some("request-failed") => "The app's MCP server request failed.",
        _ => "Request failed.",
    }
    .to_owned()
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Tool,
    Resource,
    Mode,
    Download,
    Other,
}

/// `String.prototype.trim`.
fn trimmed(text: &str) -> &str {
    text.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}')
}

struct ToolCall {
    arguments: Value,
    result: Option<Value>,
}

/// One document of an app and its conversation with this host.
pub struct Host {
    csp: Option<Value>,
    copies: bool,
    version: String,
    initialized: bool,
    tool_call: Option<ToolCall>,
    sent: bool,
    sent_context: Option<Value>,
    modes: Option<Vec<String>>,
    next: u32,
    /// The requests a call is being made for.
    waiting: HashMap<u32, (Value, Kind)>,
}

fn notify(method: &str, params: &Value) -> Out {
    Out::Post(json!({ "jsonrpc": "2.0", "method": method, "params": params }))
}

fn respond(id: &Value, result: &Value) -> Out {
    Out::Post(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn fail(id: &Value, code: i32, message: &str) -> Out {
    let error = json!({ "code": code, "message": message });
    Out::Post(json!({ "jsonrpc": "2.0", "id": id, "error": error }))
}

fn is_id(value: &Value) -> bool {
    value.is_string() || value.is_number()
}

impl Host {
    /// `version` is this app's own.
    #[must_use]
    pub fn new(app: &App, version: &str) -> Self {
        Self {
            csp: app.csp.clone(),
            copies: app.copies,
            version: version.to_owned(),
            initialized: false,
            tool_call: None,
            sent: false,
            sent_context: None,
            modes: None,
            next: 0,
            waiting: HashMap::new(),
        }
    }

    /// Something the app asked for is not answered yet.
    #[must_use]
    pub fn busy(&self) -> bool {
        !self.waiting.is_empty()
    }

    /// One message the app posted. `context` is what the host is now (`McpAppHostContext`).
    pub fn receive(&mut self, data: &Value, context: &Value) -> Vec<Out> {
        if data["jsonrpc"] != "2.0" {
            return Vec::new();
        }
        let request = is_id(&data["id"]) && data["method"].is_string();
        if data.to_string().len() > MAX_MESSAGE {
            return match request {
                true => vec![fail(&data["id"], -32600, "Message too large.")],
                false => Vec::new(),
            };
        }
        // An answer of the app's to something of the host's: nothing here asks it anything.
        let Some(method) = data["method"].as_str() else {
            return Vec::new();
        };
        let params = &data["params"];
        if is_id(&data["id"]) {
            self.request(&data["id"], method, params, context)
        } else {
            self.notified(method, params, context)
        }
    }

    fn ask(&mut self, id: &Value, ask: Ask) -> Vec<Out> {
        if self.waiting.len() >= MAX_PENDING {
            return vec![fail(id, -32000, "Too many requests in flight.")];
        }
        self.next += 1;
        let kind = match ask {
            Ask::CallTool { .. } => Kind::Tool,
            Ask::ReadResource { .. } => Kind::Resource,
            Ask::Fullscreen { .. } => Kind::Mode,
            Ask::Download(_) => Kind::Download,
            _ => Kind::Other,
        };
        self.waiting.insert(self.next, (id.clone(), kind));
        vec![Out::Ask(self.next, ask)]
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one arm for each method of the protocol"
    )]
    fn request(&mut self, id: &Value, method: &str, params: &Value, context: &Value) -> Vec<Out> {
        match method {
            "ui/initialize" => {
                let declared = params["appCapabilities"]["availableDisplayModes"].as_array();
                self.modes = declared.map(|list| {
                    let modes = list.iter().filter_map(Value::as_str);
                    modes.map(str::to_owned).collect()
                });
                self.sent_context = Some(context.clone());
                let mut sandbox = Map::new();
                if let Some(csp) = &self.csp {
                    sandbox.insert("csp".to_owned(), csp.clone());
                }
                if self.copies {
                    let permissions = json!({ "clipboardWrite": {} });
                    sandbox.insert("permissions".to_owned(), permissions);
                }
                // A camera, a microphone and a place are not given, and not said to be.
                let capabilities = json!({
                    "openLinks": {},
                    "serverTools": {},
                    "serverResources": {},
                    "logging": {},
                    "message": { "text": {} },
                    "updateModelContext": { "text": {}, "structuredContent": {} },
                    "downloadFile": {},
                    "sandbox": sandbox,
                });
                let result = json!({
                    "protocolVersion": PROTOCOL,
                    "hostInfo": { "name": "t3-code", "version": self.version },
                    "hostCapabilities": capabilities,
                    "hostContext": context,
                });
                vec![respond(id, &result)]
            }
            "ping" => vec![respond(id, &json!({}))],
            "tools/call" => {
                let arguments = match &params["arguments"] {
                    Value::Null => json!({}),
                    other => other.clone(),
                };
                match params["name"].as_str() {
                    Some(name) if !trimmed(name).is_empty() && arguments.is_object() => {
                        let name = name.to_owned();
                        self.ask(id, Ask::CallTool { name, arguments })
                    }
                    _ => vec![fail(
                        id,
                        -32602,
                        "tools/call needs a tool name and object arguments.",
                    )],
                }
            }
            "resources/read" => match params["uri"].as_str() {
                Some(uri) if !trimmed(uri).is_empty() => {
                    let uri = uri.to_owned();
                    self.ask(id, Ask::ReadResource { uri })
                }
                _ => vec![fail(id, -32602, "resources/read needs a uri.")],
            },
            "ui/open-link" => {
                let url = params["url"].as_str().filter(|url| {
                    let lower = url.to_ascii_lowercase();
                    lower.starts_with("http://") || lower.starts_with("https://")
                });
                match url {
                    Some(url) => {
                        let url = url.to_owned();
                        self.ask(id, Ask::OpenLink { url })
                    }
                    None => vec![fail(id, -32602, "Only http(s) links can be opened.")],
                }
            }
            "ui/message" => {
                let content = &params["content"];
                let blocks = content
                    .as_array()
                    .cloned()
                    .unwrap_or_else(|| vec![content.clone()]);
                let texts: Option<Vec<&str>> = blocks
                    .iter()
                    .map(|block| block["text"].as_str().filter(|_| block["type"] == "text"))
                    .collect();
                let Some(texts) = texts.filter(|t| params["role"] == "user" && !t.is_empty())
                else {
                    let why = "Only text messages from the user role are supported.";
                    return vec![fail(id, -32602, why)];
                };
                let text = trimmed(&texts.join("\n")).to_owned();
                if text.is_empty() {
                    return vec![fail(id, -32602, "ui/message needs non-empty text.")];
                }
                self.ask(id, Ask::SendMessage { text })
            }
            "ui/request-display-mode" => {
                let current = context["displayMode"].clone();
                let mode = params["mode"].as_str();
                let offered = |mode: &str| {
                    let has = context["availableDisplayModes"].as_array();
                    has.is_some_and(|list| list.iter().any(|one| one == mode))
                        && (self.modes.as_ref())
                            .is_none_or(|modes| modes.iter().any(|one| one == mode))
                };
                match mode {
                    Some(mode) if offered(mode) && current != mode => {
                        let on = mode == "fullscreen";
                        self.ask(id, Ask::Fullscreen { on })
                    }
                    _ => vec![respond(id, &json!({ "mode": current }))],
                }
            }
            "ui/update-model-context" => {
                let content = params.get("content");
                let structured = params.get("structuredContent");
                if content.is_some_and(|c| !c.is_array())
                    || structured.is_some_and(|s| !s.is_object())
                {
                    let why =
                        "Model context needs content blocks or an object of structured content.";
                    return vec![fail(id, -32602, why)];
                }
                let (content, structured) = (content.cloned(), structured.cloned());
                self.ask(
                    id,
                    Ask::UpdateContext {
                        content,
                        structured,
                    },
                )
            }
            "ui/download-file" => match downloads(&params["contents"]) {
                Some(files) => self.ask(id, Ask::Download(files)),
                None => vec![fail(
                    id,
                    -32602,
                    "ui/download-file needs embedded resources or resource links.",
                )],
            },
            _ => vec![fail(id, -32601, &format!("Method not found: {method}"))],
        }
    }

    fn notified(&mut self, method: &str, params: &Value, context: &Value) -> Vec<Out> {
        match method {
            "ui/notifications/initialized" if !self.initialized => {
                self.initialized = true;
                let mut out = self.send_tool_call();
                out.extend(self.context_changed(context));
                out
            }
            "ui/notifications/size-changed" => params["height"]
                .as_f64()
                .map(Out::Height)
                .into_iter()
                .collect(),
            "ui/notifications/request-teardown" => vec![Out::Close],
            _ => Vec::new(),
        }
    }

    /// What the call made for a request gave, or why not. For [`Ask::Fullscreen`] the answer is
    /// the mode the app now stands in, as a string.
    pub fn answered(&mut self, token: u32, answer: Result<Value, Refusal>) -> Vec<Out> {
        let Some((id, kind)) = self.waiting.remove(&token) else {
            return Vec::new();
        };
        let why = match answer {
            Ok(value) => {
                let result = match kind {
                    Kind::Tool => tool_result(&value),
                    Kind::Resource => value,
                    Kind::Mode => json!({ "mode": value }),
                    Kind::Download | Kind::Other => json!({}),
                };
                return vec![respond(&id, &result)];
            }
            // A file that was not saved is told as that, not as something broken.
            Err(Refusal::Host(_)) if matches!(kind, Kind::Download) => {
                return vec![respond(&id, &json!({ "isError": true }))];
            }
            Err(Refusal::Host(why)) => why,
            Err(Refusal::Failed(why)) if trimmed(&why).is_empty() => "Request failed.".to_owned(),
            Err(Refusal::Failed(why)) => why,
        };
        vec![fail(&id, -32000, &why)]
    }

    fn send_tool_call(&mut self) -> Vec<Out> {
        let Some(call) = self
            .tool_call
            .as_ref()
            .filter(|_| self.initialized && !self.sent)
        else {
            return Vec::new();
        };
        self.sent = true;
        let arguments = match &call.arguments {
            object @ Value::Object(_) => object.clone(),
            _ => json!({}),
        };
        let mut out = vec![notify(
            "ui/notifications/tool-input",
            &json!({ "arguments": arguments }),
        )];
        if let Some(result) = &call.result {
            out.push(notify("ui/notifications/tool-result", &tool_result(result)));
        }
        out
    }

    /// The call the app belongs to, as the thread holds it now.
    pub fn set_tool_call(&mut self, arguments: Value, result: Option<Value>) -> Vec<Out> {
        match &mut self.tool_call {
            Some(call) if self.sent => {
                // The app has its input already; only a first result is news.
                if call.result.is_some() {
                    return Vec::new();
                }
                let Some(result) = result else {
                    return Vec::new();
                };
                let said = notify("ui/notifications/tool-result", &tool_result(&result));
                call.result = Some(result);
                vec![said]
            }
            held => {
                if held.as_ref().is_none_or(|call| call.result.is_none()) {
                    *held = Some(ToolCall { arguments, result });
                }
                self.send_tool_call()
            }
        }
    }

    /// The theme, the size or the display mode may have changed.
    pub fn context_changed(&mut self, next: &Value) -> Vec<Out> {
        let (true, Some(sent)) = (self.initialized, &self.sent_context) else {
            return Vec::new();
        };
        let changes: Map<String, Value> = (next.as_object().into_iter().flatten())
            .filter(|(key, value)| sent.get(*key) != Some(*value))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        self.sent_context = Some(next.clone());
        if changes.is_empty() {
            return Vec::new();
        }
        let params = Value::Object(changes);
        vec![notify("ui/notifications/host-context-changed", &params)]
    }
}
