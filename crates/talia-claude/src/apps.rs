//! The rules of MCP apps for a Claude session (`McpAppSnapshot.ts`,
//! `packages/shared/src/mcpApp.ts` and the app parts of `ClaudeAdapter.ts`):
//! which call has an app, how its `ui://` document is kept, and what Claude
//! Code's permission rules leave the app to do. `session/apps.rs` talks to the
//! CLI.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD_NO_PAD;
use serde_json::{Map, Value, json};
use talia_model::ThreadId;
use talia_provider::MCP_SERVER;
use talia_timeline::claude_tool_name;

const MIME_TYPE: &str = "text/html;profile=mcp-app";
const SCHEME: &str = "ui://";
const MAX_HTML_BYTES: usize = 5 * 1024 * 1024;
const MAX_URI_UNITS: usize = 4096;
const MAX_DOMAINS: usize = 32;
const MAX_DOMAIN_UNITS: usize = 256;

/// Without these, tools carry no `_meta.ui` and a result shaped for a model
/// would reach the app.
const CAPABILITIES: [&str; 3] = [
    "mcp_tool_ui_meta_v1",
    "mcp_read_resource_v1",
    "mcp_call_result_not_for_model_v1",
];

/// Whether the CLI that named these capabilities can serve apps.
pub(crate) fn supported(capabilities: &[Value]) -> bool {
    let has = |wanted| capabilities.iter().any(|one| one == wanted);
    CAPABILITIES.into_iter().all(has)
}

/// The calls of the user's MCP servers, in the main conversation, whose results
/// have not come yet.
#[derive(Default)]
pub(crate) struct Calls(HashMap<String, String>);

impl Calls {
    /// Notes the calls a line makes and returns those its results answer without
    /// an error, each with the tool's name.
    pub(crate) fn observe(&mut self, line: &Value) -> Vec<(String, String)> {
        let mut answered = Vec::new();
        if !line["parent_tool_use_id"].is_null() {
            return answered;
        }
        let Some(blocks) = line["message"]["content"].as_array() else {
            return answered;
        };
        for block in blocks {
            match (line["type"].as_str(), block["type"].as_str()) {
                (Some("assistant"), Some("tool_use")) => {
                    let (Some(id), Some(name)) = (block["id"].as_str(), block["name"].as_str())
                    else {
                        continue;
                    };
                    let own = name.starts_with(&claude_tool_name(MCP_SERVER, ""));
                    if name.starts_with("mcp__") && !own {
                        self.0.insert(id.to_owned(), name.to_owned());
                    }
                }
                (Some("user"), Some("tool_result")) => {
                    let Some(id) = block["tool_use_id"].as_str() else {
                        continue;
                    };
                    if let Some(name) = self.0.remove(id)
                        && block["is_error"] != true
                    {
                        answered.push((id.to_owned(), name));
                    }
                }
                _ => {}
            }
        }
        answered
    }
}

/// The server and the tool Claude calls by `name`, when only one connected
/// server can be meant.
pub(crate) fn find_tool<'a>(statuses: &'a [Value], name: &str) -> Option<(&'a str, &'a Value)> {
    let connected = statuses
        .iter()
        .filter(|status| status["status"] == "connected");
    let mut matches = connected.flat_map(|status| {
        let server = status["name"].as_str().unwrap_or_default();
        let tools = status["tools"].as_array().into_iter().flatten();
        tools
            .filter(move |tool| {
                let tool = tool["name"].as_str();
                tool.is_some_and(|tool| claude_tool_name(server, tool) == name)
            })
            .map(move |tool| (server, tool))
    });
    let found = matches.next()?;
    (matches.next().is_none() && !prefix_overlaps(statuses, found.0)).then_some(found)
}

/// Claude Code routes `mcp__a__b__tool` to server `a` even when `a__b` is
/// connected, so either prefix is ambiguous.
pub(crate) fn prefix_overlaps(statuses: &[Value], server: &str) -> bool {
    let prefix = claude_tool_name(server, "");
    let others = statuses.iter().filter_map(|status| status["name"].as_str());
    others.filter(|other| *other != server).any(|other| {
        let other = claude_tool_name(other, "");
        other.starts_with(&prefix) || prefix.starts_with(&other)
    })
}

/// `mcpAppToolResourceUri`: `_meta.ui.resourceUri`, or the flat spelling.
pub(crate) fn resource_uri(meta: Option<&Value>) -> Option<&str> {
    let meta = meta?.as_object()?;
    let nested = meta.get("ui").and_then(|ui| ui.get("resourceUri"));
    let uri = nested.filter(|uri| !uri.is_null());
    let uri = uri.or_else(|| meta.get("ui/resourceUri"))?.as_str()?;
    let fits = uri.encode_utf16().count() <= MAX_URI_UNITS;
    (fits && uri.starts_with(SCHEME)).then_some(uri)
}

/// Whether a permission rule with one of these behaviours may cover an MCP
/// tool. Broader than Claude's matcher, which also knows servers by other
/// names: a false match only refuses a card's call, or asks first.
pub(crate) fn rules_may_cover(rules: &[Value], behaviors: &[&str]) -> bool {
    rules.iter().any(|entry| {
        let rule = entry["rule"].as_str().unwrap_or_default();
        let name = rule.split('(').next().unwrap_or_default();
        let behavior = entry["behavior"].as_str();
        behavior.is_some_and(|behavior| behaviors.contains(&behavior))
            && entry["notInEffect"] != true
            && (name.starts_with("mcp__") || name.contains('*'))
    })
}

/// The rules in the CLI's answer to `list_permission_rules`; `None` when it has
/// another shape, or when the CLI skipped a settings file it could not read,
/// whose rules are then missing from the list.
pub(crate) fn rules_of(answer: &Value) -> Option<&[Value]> {
    let state = answer.get("state")?;
    match state.get("errors") {
        None => {}
        Some(Value::Array(errors)) if errors.is_empty() => {}
        Some(_) => return None,
    }
    let rules = state.get("rules")?.as_array()?;
    let known = rules.iter().all(|rule| {
        matches!(rule["behavior"].as_str(), Some("allow" | "deny" | "ask"))
            && rule["rule"].is_string()
    });
    known.then_some(rules)
}

/// A tool as an app expects it (`claudeMcpToolForApps`). Claude names the
/// annotations without `Hint`. A card's call skips Claude's permission check, so
/// `readOnlyHint`, which skips the server's own question, needs rules that can
/// be read and none that may ask or deny.
pub(crate) fn for_apps(tool: &Value, rules: Option<&[Value]>) -> Value {
    let mut listed = Map::new();
    listed.insert("name".into(), tool["name"].clone());
    let mut keep = |key: &str| {
        if let Some(value) = tool.get(key) {
            listed.insert(key.into(), value.clone());
        }
    };
    keep("description");
    // The CLI reports no input schemas; apps require one.
    listed.insert("inputSchema".into(), json!({ "type": "object" }));
    if let Some(meta) = tool.get("_meta") {
        listed.insert("_meta".into(), meta.clone());
    }
    let mut annotations = Map::new();
    let claude = |key: &str| tool.get("annotations").and_then(|it| it.get(key));
    let free = || rules.is_some_and(|rules| !rules_may_cover(rules, &["ask", "deny"]));
    if let Some(read_only) = claude("readOnly")
        && (read_only != &Value::Bool(true) || free())
    {
        annotations.insert("readOnlyHint".into(), read_only.clone());
    }
    for (theirs, ours) in [
        ("destructive", "destructiveHint"),
        ("openWorld", "openWorldHint"),
    ] {
        if let Some(value) = claude(theirs) {
            annotations.insert(ours.into(), value.clone());
        }
    }
    listed.insert("annotations".into(), annotations.into());
    listed.into()
}

/// `^(?:https?|wss?):\/\/(?:\*\.)?[a-z0-9-]+(?:\.[a-z0-9-]+)*(?::\d{1,5})?$`,
/// in either case: an origin, so that no domain widens the policy.
fn is_origin(domain: &str) -> bool {
    let domain = domain.to_ascii_lowercase();
    let schemes = ["http://", "https://", "ws://", "wss://"];
    let Some(rest) = schemes.iter().find_map(|it| domain.strip_prefix(it)) else {
        return false;
    };
    let rest = rest.strip_prefix("*.").unwrap_or(rest);
    let (host, port) = match rest.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (rest, None),
    };
    let label = |label: &str| {
        !label.is_empty()
            && label
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
    };
    host.split('.').all(label)
        && port.is_none_or(|port| {
            (1..=5).contains(&port.len()) && port.bytes().all(|c| c.is_ascii_digit())
        })
}

/// `readMcpAppCsp`.
fn read_csp(value: Option<&Value>) -> Option<Map<String, Value>> {
    let value = value?;
    let mut csp = Map::new();
    for key in [
        "connectDomains",
        "resourceDomains",
        "frameDomains",
        "baseUriDomains",
    ] {
        let listed = value.get(key).and_then(Value::as_array);
        let domains: Vec<Value> = (listed.into_iter().flatten())
            .filter(|domain| {
                domain.as_str().is_some_and(|domain| {
                    domain.encode_utf16().count() <= MAX_DOMAIN_UNITS && is_origin(domain)
                })
            })
            .take(MAX_DOMAINS)
            .cloned()
            .collect();
        if !domains.is_empty() {
            csp.insert(key.into(), domains.into());
        }
    }
    (!csp.is_empty()).then_some(csp)
}

/// `readMcpAppPermissions`.
fn read_permissions(value: Option<&Value>) -> Option<Map<String, Value>> {
    let value = value?;
    let keys = ["camera", "microphone", "geolocation", "clipboardWrite"];
    let asked = |key: &&str| value.get(*key).is_some_and(Value::is_object);
    let permissions: Map<String, Value> = (keys.iter().copied().filter(asked))
        .map(|key| (key.to_owned(), json!({})))
        .collect();
    (!permissions.is_empty()).then_some(permissions)
}

/// `mcpAppContentSecurityPolicy`: nothing that was not declared, the server's
/// own origin included.
fn policy(csp: Option<&Map<String, Value>>) -> String {
    let joined = |key: &str| {
        let domains = csp?.get(key)?.as_array()?;
        let domains: Vec<&str> = domains.iter().filter_map(Value::as_str).collect();
        Some(domains.join(" "))
    };
    let resources = joined("resourceDomains").unwrap_or_default();
    let with = |prefix: &str, domains: &str| format!("{prefix} {domains}").trim().to_owned();
    let none = || "'none'".to_owned();
    [
        "default-src 'none'".to_owned(),
        with("script-src 'unsafe-inline'", &resources),
        with("style-src 'unsafe-inline'", &resources),
        with("img-src data: blob:", &resources),
        with("font-src data:", &resources),
        with("media-src data: blob:", &resources),
        format!(
            "connect-src {}",
            joined("connectDomains").unwrap_or_else(none)
        ),
        with(
            "frame-src blob:",
            &joined("frameDomains").unwrap_or_default(),
        ),
        "object-src 'none'".to_owned(),
        format!("base-uri {}", joined("baseUriDomains").unwrap_or_else(none)),
        "form-action 'none'".to_owned(),
    ]
    .join("; ")
}

/// A space as JavaScript's `\s` has it.
fn is_space(c: char) -> bool {
    c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}')
}

/// `injectMcpAppCsp`: after the doctype, to keep standards mode.
fn inject(html: &str, csp: Option<&Map<String, Value>>) -> String {
    let content = policy(csp)
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;");
    let meta = format!("<meta http-equiv=\"Content-Security-Policy\" content=\"{content}\">");
    let rest = html.trim_start_matches(is_space);
    let opens = rest
        .get(..9)
        .is_some_and(|start| start.eq_ignore_ascii_case("<!doctype"));
    let doctype = opens
        .then(|| rest.find('>'))
        .flatten()
        .map(|end| html.len() - rest.len() + end + 1);
    match doctype {
        Some(end) => format!("{}{meta}{}", &html[..end], &html[end..]),
        None => format!("<!doctype html>{meta}{html}"),
    }
}

/// `Buffer.from(blob, "base64")`, which skips what is not in either alphabet.
fn from_base64(blob: &str) -> Vec<u8> {
    let mut kept: Vec<u8> = blob
        .bytes()
        .take_while(|c| *c != b'=')
        .filter_map(|c| match c {
            b'-' => Some(b'+'),
            b'_' => Some(b'/'),
            c if c.is_ascii_alphanumeric() || c == b'+' || c == b'/' => Some(c),
            _ => None,
        })
        .collect();
    // One character over makes no byte.
    if kept.len() % 4 == 1 {
        kept.pop();
    }
    let engine = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        STANDARD_NO_PAD
            .config()
            .with_decode_allow_trailing_bits(true),
    );
    engine.decode(kept).unwrap_or_default()
}

/// The app's document in what the server gave for `uri`, with its `_meta.ui`.
/// `Some(None)` for one that is too large.
fn document<'a>(contents: &'a [Value], uri: &str) -> Option<Option<(String, Option<&'a Value>)>> {
    for content in contents {
        if content.get("uri").is_some_and(|given| given != uri) {
            continue;
        }
        let mime = content["mimeType"].as_str().unwrap_or_default();
        let mime: String = mime.chars().filter(|c| !is_space(*c)).collect();
        if mime.to_lowercase() != MIME_TYPE {
            continue;
        }
        // Bounded before decoding: UTF-8 is at least as long as the string, and
        // base64 decodes to three quarters.
        let html = match (content["text"].as_str(), content["blob"].as_str()) {
            (Some(text), _) if text.len() > MAX_HTML_BYTES => return Some(None),
            (Some(text), _) => text.to_owned(),
            (None, Some(blob)) if blob.len() > MAX_HTML_BYTES.div_ceil(3) * 4 => {
                return Some(None);
            }
            (None, Some(blob)) => String::from_utf8_lossy(&from_base64(blob)).into_owned(),
            (None, None) => continue,
        };
        if talia_prims::js::trim(&html).is_empty() {
            continue;
        }
        let meta = content.get("_meta").and_then(|meta| meta.get("ui"));
        return Some(Some((html, meta)));
    }
    None
}

/// Where a captured app comes from, and the thread whose attachment it becomes.
pub struct Source<'a> {
    pub thread: &'a ThreadId,
    pub server: &'a str,
    pub tool: &'a str,
    pub uri: &'a str,
}

/// A document [`snapshot`] wrote, removed again unless someone takes its
/// reference: thread deletion finds only the files some item names.
pub struct Stored(Option<(PathBuf, Value)>);

impl Stored {
    /// What a tool card shows the document by.
    pub fn reference(&self) -> Option<Value> {
        self.0.as_ref().map(|(_, reference)| reference.clone())
    }

    pub fn new(attachments_dir: &Path, reference: Value) -> Self {
        let id = reference["attachmentId"].as_str().unwrap_or_default();
        let path = attachments_dir.join(format!("{id}.html"));
        Self(Some((path, reference)))
    }

    pub fn take(mut self) -> Option<Value> {
        self.0.take().map(|(_, reference)| reference)
    }
}

impl Drop for Stored {
    fn drop(&mut self) {
        if let Some((path, _)) = &self.0 {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// `snapshotMcpApp`: the document becomes an attachment of the thread; returns
/// the reference a tool card shows it by. Blocks.
pub fn snapshot(
    attachments_dir: &Path,
    uuid: &str,
    source: &Source<'_>,
    contents: &[Value],
) -> Option<Value> {
    if !source.uri.starts_with(SCHEME) {
        return None;
    }
    let (html, meta) = match document(contents, source.uri)? {
        Some((html, meta)) if html.len() <= MAX_HTML_BYTES => (html, meta),
        _ => {
            tracing::warn!(
                server = source.server,
                uri = source.uri,
                "MCP app document exceeds the size limit"
            );
            return None;
        }
    };
    // The `-html` suffix makes the asset route serve it as a sandboxed
    // document.
    let segment = talia_prims::ids::attachment_thread_segment(source.thread.as_str())?;
    let id = format!("{segment}-{uuid}-html");
    let path = attachments_dir.join(format!("{id}.html"));
    let ui = |key: &str| meta.and_then(|meta| meta.get(key));
    let csp = read_csp(ui("csp"));
    let written = std::fs::create_dir_all(attachments_dir)
        .and_then(|()| std::fs::write(&path, inject(&html, csp.as_ref())));
    if let Err(error) = written {
        // A partial file is nothing thread deletion would find.
        let _ = std::fs::remove_file(&path);
        tracing::warn!(%error, "could not store an MCP app");
        return None;
    }
    let mut reference = json!({
        "attachmentId": id,
        "server": source.server,
        "tool": source.tool,
        "resourceUri": source.uri,
    });
    if let Some(csp) = csp {
        reference["csp"] = csp.into();
    }
    if let Some(permissions) = read_permissions(ui("permissions")) {
        reference["permissions"] = permissions.into();
    }
    if let Some(Value::Bool(border)) = ui("prefersBorder") {
        reference["prefersBorder"] = (*border).into();
    }
    Some(reference)
}

#[cfg(test)]
mod tests;
