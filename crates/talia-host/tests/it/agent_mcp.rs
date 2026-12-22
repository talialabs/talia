//! Against what upstream's server listed for the same config files
//! (`tests/upstream/record.sh`).

use std::path::Path;

use serde_json::{Value, json};

use crate::{app, call};

fn inputs() -> Value {
    serde_json::from_str(include_str!("../upstream/inputs.json")).expect("JSON")
}

fn write(home: &Path, name: &str, text: &str) {
    let path = home.join(name);
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("folders");
    std::fs::write(path, text).expect("a file");
}

#[tokio::test]
async fn the_listing_is_upstreams() {
    let folder = tempfile::tempdir().expect("a folder");
    let home = folder.path().join("home");
    let inputs = inputs();
    for (name, text) in inputs["files"].as_object().expect("files") {
        let text = text.as_str().expect("text");
        write(
            &home,
            name,
            &text.replace("<HOME>", &home.display().to_string()),
        );
    }
    let app = app(&home, inputs["settings"].clone(), &[]).await;
    let ours = call(&app, "tools.agentMcpServers").await;
    let ours = talia_json::stringify(&ours);
    let theirs: Value =
        serde_json::from_str(include_str!("../upstream/expected/agent-mcp-servers.json"))
            .expect("JSON");
    // As text: the order of servers, sources and keys counts.
    assert_eq!(ours, talia_json::stringify(&theirs));
}

#[tokio::test]
async fn a_home_without_config_files_has_no_servers() {
    let folder = tempfile::tempdir().expect("a folder");
    let app = app(folder.path(), json!({}), &[]).await;
    let listed = call(&app, "tools.agentMcpServers").await;
    assert_eq!(listed, json!({"servers": []}));
}

#[tokio::test]
async fn the_servers_environment_moves_the_homes_it_names() {
    let folder = tempfile::tempdir().expect("a folder");
    let home = folder.path().join("home");
    let server = |name: &str| format!(r#"{{"mcpServers":{{"{name}":{{"command":"{name}"}}}}}}"#);
    write(&home, "claude/.claude.json", &server("claude-dir"));
    write(&home, ".claude.json", &server("not-read"));
    write(&home, "fx/mcp.json", &server("fx-dir"));
    let toml = "[mcp_servers.codex-dir]\ncommand = \"c\"\n";
    write(&home, "codex/config.toml", toml);
    let dir = |name: &str| home.join(name).display().to_string();
    let variables = [
        ("CLAUDE_CONFIG_DIR", dir("claude")),
        ("CODEX_HOME", dir("codex")),
        ("FX_HOME", dir("fx")),
    ];
    let variables = variables
        .each_ref()
        .map(|(name, value)| (*name, value.as_str()));
    let app = app(&home, json!({}), &variables).await;
    let listed = call(&app, "tools.agentMcpServers").await;
    let names: Vec<&str> = listed["servers"]
        .as_array()
        .expect("servers")
        .iter()
        .map(|server| server["name"].as_str().expect("a name"))
        .collect();
    assert_eq!(names, ["claude-dir", "codex-dir", "fx-dir"]);
}
