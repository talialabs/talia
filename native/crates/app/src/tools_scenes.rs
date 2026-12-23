//! What agents are given: MCP servers and saved secrets: made-up data for its pictures.

use serde_json::{Value, json};

use crate::app::App;
use crate::app::settings::Page;
use crate::scenes::Scene;
use crate::settings_scenes;

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("settings-tools", |app| page(app, false)),
    ("settings-tools-dark", |app| page(app, true)),
    ("settings-tools-off", |app| gateway_off(app, false)),
    ("settings-tools-add", |app| add(app, false)),
    ("settings-tools-add-dark", |app| add(app, true)),
    ("settings-tools-edit", |app| edit(app, false)),
    ("settings-tools-edit-dark", |app| edit(app, true)),
    ("settings-tools-take", |app| take(app, false)),
    ("settings-tools-take-dark", |app| take(app, true)),
    ("settings-tools-remove", |app| remove(app, false)),
    ("settings-tools-remove-dark", |app| remove(app, true)),
    ("settings-tools-sign-in", |app| sign_in(app, false)),
    ("settings-tools-sign-in-dark", |app| sign_in(app, true)),
];

fn kept(name: &str) -> Value {
    json!({"name": name, "value": "", "sensitive": true, "valueRedacted": true})
}

/// The settings of a server with four MCP servers of its own.
#[must_use]
pub fn config(gateway: bool) -> Value {
    let mut config = settings_scenes::config(46);
    let stdio = |command: &str, args: Value, env: Value| json!({"type": "stdio", "command": command, "args": args, "env": env});
    let http = |url: &str, headers: Value| json!({"type": "http", "url": url, "headers": headers});
    let settings = &mut config["settings"];
    settings["mcpGatewayEnabled"] = gateway.into();
    settings["disabledAgentMcpServers"] = json!(["plugin-search"]);
    settings["mcpServers"] = json!({
        "files": {"enabled": true, "transport": stdio(
            "npx", json!(["-y", "@example/files-mcp", "--root", "/srv/charts"]),
            json!([kept("FILES_TOKEN"), {"name": "LOG", "value": "warn", "sensitive": false}]))},
        "harbour-docs": {"enabled": true, "transport": http(
            "https://docs.example.com/mcp", json!([kept("Authorization")]))},
        "tracker": {"enabled": true,
            "transport": http("https://tracker.example.com/mcp", json!([]))},
        "tide-tables": {"enabled": false, "transport": stdio("tides", json!([]), json!([]))},
    });
    config
}

/// The list the server answers with.
#[must_use]
pub fn servers(gateway: bool) -> Value {
    let http = |name: &str, url: &str, sign_in: &str| {
        let mut server = json!({"name": name, "summary": url, "signIn": sign_in});
        if !gateway {
            server["unavailable"] = "labs-off".into();
        }
        server
    };
    let mut off = json!({"name": "tide-tables", "summary": "tides", "signIn": "no-sign-in"});
    off["unavailable"] = "runs-locally".into();
    json!({"enabled": gateway, "servers": [
        {"name": "files", "summary": "npx -y @example/files-mcp --root /srv/charts",
         "signIn": "no-sign-in", "unavailable": "runs-locally"},
        http("harbour-docs", "https://docs.example.com/mcp", "signed-in"),
        http("tracker", "https://tracker.example.com/mcp", "signed-out"),
        off,
    ]})
}

/// What the agents' own configs name.
#[must_use]
pub fn agent_servers() -> Value {
    let source = |agent: &str, driver: &str, file: &str| json!({"agent": agent, "driver": driver, "file": file});
    let claude = source("Claude", "claudeAgent", "~/.claude.json");
    let codex = source("Codex", "codex", "~/.codex/config.toml");
    json!({"servers": [
        {"name": "weather", "valuesToEnter": ["WEATHER_KEY"], "dropped": ["timeout"],
         "sources": [claude, codex],
         "transport": {"type": "stdio", "command": "uvx", "args": ["weather-mcp", "--units", "metric"],
                       "env": [{"name": "WEATHER_KEY", "value": "", "sensitive": true}]}},
        {"name": "charts", "valuesToEnter": [], "dropped": [], "sources": [codex],
         "transport": {"type": "http", "url": "https://charts.example.com/mcp", "headers": []}},
        {"name": "files", "valuesToEnter": [], "dropped": [], "sources": [claude],
         "transport": {"type": "stdio", "command": "npx",
             "args": ["-y", "@example/files-mcp", "--root", "/srv/charts"],
             "env": [{"name": "FILES_TOKEN", "value": "", "sensitive": true},
                     {"name": "LOG", "value": "warn", "sensitive": false}]}},
        {"name": "old-feed", "unsupported": "sse", "valuesToEnter": [], "dropped": [],
         "sources": [claude]},
    ]})
}

fn show(app: &mut App, dark: bool, gateway: bool) {
    settings_scenes::limits(app, dark, 46);
    if let Some(main) = app.main_mut() {
        main.set_config(&config(gateway));
        main.open_settings(Page::Tools);
        main.set_servers(&servers(gateway));
        main.set_agent_servers(&agent_servers());
    }
}

/// The settings at Tools, with what the server has said.
pub fn page(app: &mut App, dark: bool) {
    show(app, dark, true);
}

fn gateway_off(app: &mut App, dark: bool) {
    show(app, dark, false);
}

/// The dialog of a new server.
fn add(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        main.add_mcp_server();
    }
}

fn edit(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        main.edit_mcp_server("files");
    }
}

fn take(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        main.take_agent_server(0);
    }
}

fn remove(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        main.ask_remove_mcp_server("harbour-docs");
    }
}

fn sign_in(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        main.begin_sign_in("tracker");
        main.answer_mcp_sign_in("https://auth.example.com/authorize?client=demo");
    }
}
