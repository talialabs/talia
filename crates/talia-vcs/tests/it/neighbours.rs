//! Worktrees of T3 Code on the same machine, whose data was never imported.

use std::path::Path;

use anyhow::Result;
use serde_json::{Value, json};

use crate::fixture::Server;

const THEIRS: &str = "The worktree is in T3 Code's folder for worktrees, so T3 Code may use it \
                      too. Remove it there.";

/// A worktree at `path`, and what its removal says.
async fn removed(server: &Server, path: &str) -> Result<Option<String>> {
    server.sh(&format!(
        "test -d repo || {{ git init -q repo; git -C repo commit -q --allow-empty -m one; }}; \
         mkdir -p $(dirname {path}); git -C repo worktree add -q --detach {path}"
    ))?;
    let payload = json!({ "cwd": format!("{}/repo", server.root), "path": path, "force": true });
    let exit = server.call("vcs.removeWorktree", payload).await;
    let refused = exit["cause"][0]["error"]["message"]
        .as_str()
        .map(str::to_owned);
    assert_eq!(refused.is_some(), Path::new(path).join(".git").exists());
    assert_eq!(refused.is_none(), exit["_tag"] == "Success", "{exit}");
    Ok(refused)
}

fn configure(server: &Server, settings: &Value) -> Result<()> {
    let state = server.home.join(".t3/userdata");
    std::fs::create_dir_all(&state)?;
    Ok(std::fs::write(
        state.join("settings.json"),
        settings.to_string(),
    )?)
}

#[tokio::test]
async fn are_left_to_it() -> Result<()> {
    let server = Server::new(json!({})).await?;
    let home = server.home.display().to_string();
    let default = format!("{home}/.t3/worktrees/repo/a");
    assert_eq!(removed(&server, &default).await?.as_deref(), Some(THEIRS));

    // The folders it was told to use, now or earlier.
    let elsewhere = format!("{home}/trees/repo/a");
    assert_eq!(removed(&server, &elsewhere).await?, None);
    configure(
        &server,
        &json!({ "worktreesDirectory": "~/trees", "previousWorktreesDirectories": [format!("{home}/old")] }),
    )?;
    for folder in ["trees", "old"] {
        let path = format!("{home}/{folder}/repo/b");
        assert_eq!(removed(&server, &path).await?.as_deref(), Some(THEIRS));
    }

    // By another name, as after a move of its data.
    server.sh(&format!("ln -s {home}/.t3 {home}/link"))?;
    let linked = format!("{home}/link/worktrees/repo/c");
    assert_eq!(removed(&server, &linked).await?.as_deref(), Some(THEIRS));
    let beside = format!("{home}/projects/a");
    assert_eq!(removed(&server, &beside).await?, None);
    Ok(())
}

#[tokio::test]
async fn are_those_of_a_home_with_another_name_too() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let theirs = folder.path().canonicalize()?.join("t3");
    let named = theirs.display().to_string();
    let server = Server::with(json!({}), &[("T3CODE_HOME", &named)]).await?;
    let path = format!("{named}/worktrees/repo/a");
    assert_eq!(removed(&server, &path).await?.as_deref(), Some(THEIRS));
    Ok(())
}

/// Settings that cannot be read may name any folder but this server's own.
#[tokio::test]
async fn are_not_known_without_its_settings() -> Result<()> {
    let server = Server::new(json!({})).await?;
    configure(&server, &json!({}))?;
    let settings = server.home.join(".t3/userdata/settings.json");
    std::fs::write(settings, "{ broken")?;
    let elsewhere = format!("{}/wt", server.root);
    let refused = removed(&server, &elsewhere).await?.unwrap_or_default();
    let expected = "Could not check whether T3 Code uses the worktree too.";
    assert!(refused.starts_with(expected), "{refused}");
    let own = format!("{}/worktrees/repo/a", server.base);
    assert_eq!(removed(&server, &own).await?, None);
    Ok(())
}
