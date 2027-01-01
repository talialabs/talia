//! What agents are given: MCP servers and saved secrets: made-up data for its pictures.

use serde_json::{Value, json};

use crate::app::App;
use crate::app::settings::Page;
use crate::scenes::Scene;
use crate::settings_scenes;

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("settings-tools", |app| page(app, false)),
    ("settings-tools-dark", |app| page(app, true)),
    ("settings-tools-long", |app| long(app, false)),
    ("settings-tools-attention", |app| attention(app, false)),
    ("settings-tools-attention-dark", |app| attention(app, true)),
    ("settings-tools-approvals", |app| approvals(app, false)),
    ("settings-tools-approvals-dark", |app| approvals(app, true)),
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

/// A server with a long name that does not answer: its state and its buttons take the most room.
fn long(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        let name = "the-long-forgotten-lighthouse-keepers-documents";
        let url = "https://the-long-forgotten-lighthouse.example.com/mcp";
        let mut config = config(true);
        config["settings"]["mcpServers"] = json!({
            name: {"enabled": true, "transport": {"type": "http", "url": url, "headers": []}}});
        main.set_config(&config);
        main.set_servers(&json!({"enabled": true, "servers": [
            {"name": name, "summary": url, "signIn": "unreachable"}]}));
    }
}

fn gateway_off(app: &mut App, dark: bool) {
    show(app, dark, false);
}

/// The settings of [`config`], with servers the agents could not start and two projects that have
/// servers of their own.
#[must_use]
pub fn troubled() -> Value {
    let mut config = config(true);
    config["providers"][0]["displayName"] = "Claude".into();
    config["providers"][1]["displayName"] = "Codex".into();
    config["providers"][0]["mcpStartupFailures"] = json!([
        {"name": "tracker", "definedBy": "settings", "canDisable": false,
         "signIn": {"threadId": "t1", "providerThreadId": "native-1"}},
        {"name": "buoys", "definedBy": "project", "projectId": "p2", "canDisable": false},
    ]);
    config["providers"][1]["mcpStartupFailures"] =
        json!([{"name": "plugin:maps:tiles", "definedBy": "agent", "canDisable": true}]);
    config["settings"]["projectSettingsOverrides"] = json!({
        "p1": {"mcpServers": {"logbook": {"enabled": true, "transport":
            {"type": "http", "url": "https://logbook.example.com/mcp", "headers": []}}}},
        "p2": {"mcpServers": {"buoys": {"enabled": true, "transport":
            {"type": "stdio", "command": "buoys-mcp", "args": ["--quiet"], "env": []}}}},
    });
    config
}

/// The lists of the two projects of [`troubled`].
#[must_use]
pub fn project_servers(project: &str) -> Value {
    let server = if project == "p1" {
        json!({"name": "logbook", "summary": "https://logbook.example.com/mcp",
               "signIn": "signed-out"})
    } else {
        json!({"name": "buoys", "summary": "buoys-mcp --quiet", "signIn": "no-sign-in",
               "unavailable": "runs-locally"})
    };
    json!({"enabled": true, "projectId": project, "servers": [server]})
}

fn attention(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        main.set_config(&troubled());
        main.set_project_servers("p1", &project_servers("p1"));
        main.set_project_servers("p2", &project_servers("p2"));
    }
}

/// Two tools Codex was told to always allow, unfolded.
fn approvals(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        let mut config = config(true);
        config["settings"]["providerInstances"]["codex_work"] =
            json!({"driver": "codex", "enabled": true, "displayName": "Work"});
        config["settings"]["codexMcpToolApprovals"] = json!([
            {"projectId": "p1", "instanceId": "codex", "server": "t3-code",
             "tool": "thread_launch"},
            {"projectId": "p2", "instanceId": "codex_work", "server": "t3-code-direct",
             "tool": "preview_open"},
        ]);
        main.set_config(&config);
        main.toggle_codex_approvals();
    }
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
