//! `workspace.scanFolders` beside upstream's answers, which
//! `tests/upstream/scan.sh` records.

use std::path::Path;

use anyhow::Result;
use serde_json::{Map, Value, json};

use crate::fixture::Server;

#[tokio::test]
async fn finds_what_upstream_finds() -> Result<()> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upstream");
    let read = |name: &str| -> Result<Value> {
        Ok(serde_json::from_slice(&std::fs::read(folder.join(name))?)?)
    };
    let cases = read("scan.json")?;
    let expected = read("scan.expected.json")?;
    let server = Server::new(json!({})).await?;
    let home = server.home.to_string_lossy();
    std::os::unix::fs::symlink(home.as_ref(), Path::new(&server.root).join("home"))?;
    let lines = cases["setup"].as_array().expect("lines").iter();
    let lines: Vec<&str> = lines.filter_map(Value::as_str).collect();
    server.sh(&lines.join("\n"))?;

    let mut wrong = Vec::new();
    for (name, at) in cases["scans"].as_object().unwrap_or(&Map::new()) {
        let at = at.as_str().unwrap_or_default();
        let payload = json!({ "workspaceRoot": at.replace("$ROOT", &server.root) });
        let exit = server.call("workspace.scanFolders", payload).await;
        let ours = match exit["_tag"] == "Success" {
            true => exit["value"].clone(),
            false => json!({ "error": exit["cause"][0]["error"] }),
        };
        let theirs = expected[name].to_string();
        let theirs = theirs.replace("$ROOT/home", &home);
        let mut theirs: Value = serde_json::from_str(&theirs.replace("$ROOT", &server.root))?;
        // A Mac's disk takes `aaa/b` and `aaa/B` for one folder.
        if cfg!(target_os = "macos")
            && let Some(folders) = theirs.get_mut("folders").and_then(Value::as_array_mut)
        {
            folders.retain(|folder| folder["name"] != "B");
        }
        if ours != theirs {
            wrong.push(format!("{name}:\n  ours     {ours}\n  upstream {theirs}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}
