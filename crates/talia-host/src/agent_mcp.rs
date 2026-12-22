//! `tools.agentMcpServers` (upstream's `AgentMcpServers.ts`): the MCP servers the
//! agents load from their own config files, so that Settings → Tools can offer
//! them. Only reads: no agent's config is written, and no agent is run.
//!
//! Upstream also looks up an icon for each server with an address; talia sends
//! nothing to the network for this.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};
use talia_claude::launch::{expand_home, resolve};
use talia_contracts::{McpServerTransport, ServerSettings};
use talia_prims::js;
use talia_providers::config::{self, Instance};

use crate::Machine;

/// Only a plain reference, alone or after an auth scheme: other text beside it
/// can hold the secret itself.
static REFERENCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:(?:Bearer|Basic|Token) )?\$\{(?:env:)?[A-Za-z_][A-Za-z0-9_]*\}$")
        .expect("a fixed pattern")
});

/// The keys of an entry of the `mcpServers` shape that have a place.
const JSON_KEYS: [&str; 10] = [
    "type",
    "command",
    "args",
    "env",
    "url",
    "serverUrl",
    "httpUrl",
    "headers",
    "disabled",
    "enabled",
];

/// The same for a table of Codex's `config.toml`.
const CODEX_KEYS: [&str; 9] = [
    "command",
    "args",
    "env",
    "env_vars",
    "url",
    "bearer_token_env_var",
    "http_headers",
    "env_http_headers",
    "enabled",
];

/// One server as one config file states it.
struct Found {
    name: String,
    /// Absent for `sse`, which cannot be run.
    transport: Option<McpServerTransport>,
    values_to_enter: Vec<String>,
    dropped: Vec<String>,
    disabled: bool,
    /// The folder of the one project the server applies to.
    project: Option<String>,
}

fn text(value: &Value) -> Option<&str> {
    value.as_str()
}

fn strings(value: &Value) -> Vec<&str> {
    let items = value.as_array().map(Vec::as_slice).unwrap_or_default();
    items.iter().filter_map(text).collect()
}

/// Written values stay behind for the user to enter again; a plain reference or
/// `""` comes along. Only the first entry of a name is kept.
fn variables(
    record: &Value,
    values_to_enter: &mut Vec<String>,
    label: fn(&str) -> String,
    key: fn(&str) -> String,
) -> Vec<(String, Value)> {
    let Some(record) = record.as_object() else {
        return Vec::new();
    };
    let mut seen = Vec::new();
    let mut out = Vec::new();
    for (name, value) in record {
        let name = js::trim(name);
        let Some(value) = value.as_str() else {
            continue;
        };
        if name.is_empty() || seen.contains(&key(name)) {
            continue;
        }
        seen.push(key(name));
        let variable = if value.is_empty() || REFERENCE.is_match(value) {
            json!({"name": name, "value": value, "sensitive": false})
        } else {
            values_to_enter.push(label(name));
            json!({"name": name, "value": "", "sensitive": true})
        };
        out.push((name.to_owned(), variable));
    }
    out
}

fn plain(name: &str) -> String {
    name.to_owned()
}

fn header_label(name: &str) -> String {
    format!("{name} header")
}

fn header_key(name: &str) -> String {
    name.to_lowercase()
}

fn values(variables: Vec<(String, Value)>) -> Vec<Value> {
    variables.into_iter().map(|(_, value)| value).collect()
}

/// The first of each name wins: a value written out beats one passed through.
fn first_by_name(variables: Vec<(String, Value)>, key: fn(&str) -> String) -> Vec<Value> {
    let mut seen = Vec::new();
    let mut out = Vec::new();
    for (name, value) in variables {
        if !seen.contains(&key(&name)) {
            seen.push(key(&name));
            out.push(value);
        }
    }
    out
}

/// What the contract makes of a transport; `None` when it takes it as none, and
/// the server is then left out.
fn transport(value: Value) -> Option<McpServerTransport> {
    serde_json::from_value(value).ok()
}

fn json_entry(name: &str, entry: &Value, project: Option<&str>) -> Option<Found> {
    let entry = entry.as_object()?;
    let field = |name: &str| entry.get(name).unwrap_or(&Value::Null);
    let mut found = Found {
        name: name.to_owned(),
        transport: None,
        values_to_enter: Vec::new(),
        dropped: entry
            .keys()
            .filter(|key| !JSON_KEYS.contains(&key.as_str()))
            .cloned()
            .collect(),
        // As in a pasted settings.json entry: `enabled` wins over `disabled`.
        disabled: match entry.get("enabled") {
            Some(enabled) => *enabled == Value::Bool(false),
            None => *field("disabled") == Value::Bool(true),
        },
        project: project.map(str::to_owned),
    };
    if let Some(command) = text(field("command")) {
        let env = variables(field("env"), &mut found.values_to_enter, plain, plain);
        found.transport = Some(transport(json!({
            "type": "stdio", "command": command, "args": strings(field("args")), "env": values(env),
        }))?);
        return Some(found);
    }
    let url = ["url", "serverUrl", "httpUrl"]
        .into_iter()
        .find_map(|name| text(field(name)))?;
    match text(field("type")) {
        Some("sse") => return Some(found),
        // Claude's WebSocket servers are not HTTP ones.
        Some("ws") => return None,
        _ => {}
    }
    let headers = variables(
        field("headers"),
        &mut found.values_to_enter,
        header_label,
        header_key,
    );
    found.transport = Some(transport(
        json!({"type": "http", "url": url, "headers": values(headers)}),
    )?);
    Some(found)
}

fn json_servers(servers: &Value, project: Option<&str>) -> Vec<Found> {
    let entries = servers.as_object().into_iter().flatten();
    entries
        .filter_map(|(name, entry)| json_entry(name, entry, project))
        .collect()
}

/// JSON with comments, as upstream's `jsonc-parser` reads it.
fn jsonc(text: &str) -> Value {
    jsonc_parser::parse_to_serde_value(text, &jsonc_parser::ParseOptions::default())
        .ok()
        .flatten()
        .unwrap_or_default()
}

/// A file with a top-level `mcpServers`.
fn mcp_servers_json(text: &str) -> Vec<Found> {
    json_servers(&jsonc(text)["mcpServers"], None)
}

/// Claude's `.claude.json`: the user's servers, then each project's own.
fn claude_json(text: &str) -> Vec<Found> {
    let file = jsonc(text);
    let mut found = json_servers(&file["mcpServers"], None);
    for (folder, project) in file["projects"].as_object().into_iter().flatten() {
        found.extend(json_servers(&project["mcpServers"], Some(folder)));
    }
    found
}

fn codex_entry(name: &str, entry: &Value) -> Option<Found> {
    let entry = entry.as_object()?;
    let field = |name: &str| entry.get(name).unwrap_or(&Value::Null);
    let mut found = Found {
        name: name.to_owned(),
        transport: None,
        values_to_enter: Vec::new(),
        dropped: entry
            .keys()
            .filter(|key| !CODEX_KEYS.contains(&key.as_str()))
            .cloned()
            .collect(),
        disabled: *field("enabled") == Value::Bool(false),
        project: None,
    };
    if let Some(command) = text(field("command")) {
        let mut env = variables(field("env"), &mut found.values_to_enter, plain, plain);
        // Names Codex passes through from its own environment, skipping unset
        // ones: the empty default keeps one of those from failing the server.
        for item in field("env_vars").as_array().into_iter().flatten() {
            let variable = text(item).or_else(|| text(&item["name"])).map(js::trim);
            if let Some(variable) = variable.filter(|variable| !variable.is_empty()) {
                let value = format!("${{{variable}:-}}");
                env.push((
                    variable.to_owned(),
                    json!({"name": variable, "value": value}),
                ));
            }
        }
        found.transport = Some(transport(json!({
            "type": "stdio", "command": command, "args": strings(field("args")),
            "env": first_by_name(env, plain),
        }))?);
        return Some(found);
    }
    let url = text(field("url"))?;
    let mut headers = variables(
        field("http_headers"),
        &mut found.values_to_enter,
        header_label,
        header_key,
    );
    let bearer = text(field("bearer_token_env_var")).map(js::trim);
    if let Some(bearer) = bearer.filter(|bearer| !bearer.is_empty()) {
        let value = format!("Bearer ${{{bearer}}}");
        headers.push((
            "Authorization".to_owned(),
            json!({"name": "Authorization", "value": value}),
        ));
    }
    for (header, variable) in field("env_http_headers").as_object().into_iter().flatten() {
        let name = js::trim(header);
        let reference = text(variable).map(js::trim).unwrap_or_default();
        if !name.is_empty() && !reference.is_empty() {
            let value = format!("${{{reference}:-}}");
            headers.push((name.to_owned(), json!({"name": name, "value": value})));
        }
    }
    found.transport = Some(transport(json!({
        "type": "http", "url": url, "headers": first_by_name(headers, header_key),
    }))?);
    Some(found)
}

/// Codex's `config.toml`, the `[mcp_servers.<name>]` tables.
fn codex_toml(text: &str) -> Vec<Found> {
    let file: Value = toml::from_str(text).unwrap_or_default();
    let entries = file["mcp_servers"].as_object().into_iter().flatten();
    entries
        .filter_map(|(name, entry)| codex_entry(name, entry))
        .collect()
}

struct ConfigFile {
    agent: &'static str,
    driver: &'static str,
    path: PathBuf,
    parse: fn(&str) -> Vec<Found>,
}

/// An instance's own environment can move its home, as it does for the agent.
fn variable(instance: &Instance, name: &str, machine: &Machine) -> String {
    let own = instance.entry.environment.iter().flatten();
    let own = own.rev().find(|one| one.name.as_str() == name);
    let value = match own {
        Some(own) => match name {
            "CODEX_HOME" | "CLAUDE_CONFIG_DIR" => expand_home(&own.value, &machine.home),
            _ => own.value.clone(),
        },
        None => machine.var(name).unwrap_or_default(),
    };
    js::trim(&value).to_owned()
}

fn setting<'a>(instance: &'a Instance, name: &str) -> &'a str {
    let value = instance.config(name).and_then(Value::as_str);
    js::trim(value.unwrap_or(""))
}

/// `value`, a `~` expanded, as `path.resolve` has it.
fn folder(value: &str, home: &Path) -> PathBuf {
    resolve(None, &expand_home(value, home))
}

fn claude_folder(instance: &Instance, machine: &Machine) -> PathBuf {
    let home_path = setting(instance, "homePath");
    let inherited = variable(instance, "CLAUDE_CONFIG_DIR", machine);
    // Without either, Claude keeps `.claude.json` in the home, not in `~/.claude`.
    if !home_path.is_empty() {
        folder(home_path, &machine.home)
    } else if !inherited.is_empty() {
        resolve(None, &inherited)
    } else {
        machine.home.clone()
    }
}

/// The folder whose `config.toml` Codex reads. A shadow home links that file.
fn codex_folder(instance: &Instance, machine: &Machine) -> PathBuf {
    let mut home_path = setting(instance, "homePath").to_owned();
    // Managed Codex keeps its configured home and sets CODEX_HOME itself.
    if setting(instance, "setupMode") != "managed" && home_path.is_empty() {
        home_path = variable(instance, "CODEX_HOME", machine);
    }
    if home_path.is_empty() {
        machine.home.join(".codex")
    } else {
        folder(&home_path, &machine.home)
    }
}

fn config_files(settings: &ServerSettings, machine: &Machine) -> Vec<ConfigFile> {
    let instances = config::instances(settings);
    let mut files: Vec<ConfigFile> = Vec::new();
    let mut add = |agent, driver, path: PathBuf, parse: fn(&str) -> Vec<Found>| {
        if !files.iter().any(|file| file.path == path) {
            files.push(ConfigFile {
                agent,
                driver,
                path,
                parse,
            });
        }
    };
    let enabled = |driver: &'static str| {
        let instances = instances.iter();
        instances.filter(move |one| one.driver() == driver && one.enabled())
    };
    for instance in enabled(config::CLAUDE) {
        let path = claude_folder(instance, machine).join(".claude.json");
        add("Claude", config::CLAUDE, path, claude_json);
    }
    for instance in enabled("codex") {
        let path = codex_folder(instance, machine).join("config.toml");
        add("Codex", "codex", path, codex_toml);
    }
    let home = &machine.home;
    let fx = machine
        .var("FX_HOME")
        .map(|value| js::trim(&value).to_owned());
    let fx = fx.filter(|value| !value.is_empty());
    let fx = fx.map_or_else(|| home.join(".fx"), PathBuf::from);
    let shared = [
        ("Grok Build", "cursor", home.join(".cursor/mcp.json")),
        ("Kiro", "kiro", home.join(".kiro/settings/mcp.json")),
        (
            "Antigravity",
            "antigravity",
            home.join(".gemini/antigravity/mcp_config.json"),
        ),
        ("fx", "fx", fx.join("mcp.json")),
    ];
    for (agent, driver, path) in shared {
        add(agent, driver, path, mcp_servers_json);
    }
    files
}

/// Two files name the same server when everything that would be saved matches.
fn same_server(found: &Found) -> String {
    let mut parts = vec![found.name.clone()];
    match &found.transport {
        Some(transport) => parts.push(serde_json::to_string(transport).unwrap_or_default()),
        None => parts.push("sse".to_owned()),
    }
    // Length-prefixed, so that parts which join to the same text stay apart.
    let parts = parts.iter().map(|part| format!("{}:{part}", part.len()));
    parts.collect()
}

/// `file`, with the home written as `~`.
fn tilde(file: &str, home: &Path) -> String {
    let home = home.display().to_string();
    match file.strip_prefix(&home) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("~{rest}"),
        _ => file.to_owned(),
    }
}

/// One server of the answer, and the lists later files add to.
struct Merged {
    key: String,
    found: Found,
    sources: Vec<Value>,
}

fn source(file: &ConfigFile, found: &Found, home: &Path) -> Value {
    let mut source = Map::new();
    source.insert("agent".into(), file.agent.into());
    source.insert("driver".into(), file.driver.into());
    source.insert(
        "file".into(),
        tilde(&file.path.display().to_string(), home).into(),
    );
    if let Some(project) = &found.project {
        source.insert("project".into(), tilde(project, home).into());
    }
    if found.disabled {
        source.insert("disabled".into(), true.into());
    }
    source.into()
}

fn answer(server: Merged) -> Value {
    let found = server.found;
    let mut out = Map::new();
    out.insert("name".into(), found.name.into());
    let transport = found
        .transport
        .and_then(|transport| serde_json::to_value(transport).ok());
    let unsupported = transport.is_none();
    if let Some(transport) = transport {
        out.insert("transport".into(), transport);
    }
    if unsupported {
        out.insert("unsupported".into(), "sse".into());
    }
    out.insert("valuesToEnter".into(), found.values_to_enter.into());
    out.insert("dropped".into(), found.dropped.into());
    out.insert("sources".into(), server.sources.into());
    out.into()
}

/// Every server the agents' config files name, the same one once with each file
/// it came from. A missing or unreadable file names none.
pub(crate) fn list(settings: &ServerSettings, machine: &Machine) -> Value {
    let mut merged: Vec<Merged> = Vec::new();
    for file in config_files(settings, machine) {
        let Ok(bytes) = std::fs::read(&file.path) else {
            continue;
        };
        for found in (file.parse)(&String::from_utf8_lossy(&bytes)) {
            let source = source(&file, &found, &machine.home);
            let key = same_server(&found);
            match merged.iter_mut().find(|server| server.key == key) {
                Some(server) => {
                    server.sources.push(source);
                    // Every file's left-out settings are named, not just the first's.
                    for setting in found.dropped {
                        if !server.found.dropped.contains(&setting) {
                            server.found.dropped.push(setting);
                        }
                    }
                }
                None => merged.push(Merged {
                    key,
                    found,
                    sources: vec![source],
                }),
            }
        }
    }
    let servers: Vec<Value> = merged.into_iter().map(answer).collect();
    json!({ "servers": servers })
}
