//! What goes and what stays, compared with upstream's own cleanup of the same
//! folders (`tests/upstream/folders.mjs`).

use std::collections::BTreeMap;

use anyhow::{Context as _, Result};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::fixture::Server;
use crate::worktrees::schedule;

#[derive(Deserialize)]
struct Group {
    name: String,
    #[serde(default)]
    settings: serde_json::Map<String, Value>,
    #[serde(default)]
    rules: serde_json::Map<String, Value>,
    threads: Vec<Thread>,
    outcomes: BTreeMap<String, String>,
    left: Vec<String>,
}

#[derive(Deserialize)]
struct Thread {
    id: String,
    path: String,
    days: i64,
    branch: Option<String>,
    setup: String,
    #[serde(default)]
    deleted: bool,
    #[serde(default)]
    archived: bool,
    settled: Option<i64>,
    schedule: Option<bool>,
}

/// Where talia keeps what upstream deletes, and why.
fn stricter(group: &str, thread: &str) -> Option<&'static str> {
    if group == "folders without a project, tracked changes keep" {
        // Nothing brings a file back that git never saw.
        return match thread.trim_start_matches("gone-") {
            "file" => Some("kept: Has local files (notes.md)"),
            "hidden" => Some("kept: Has local files (.env)"),
            "folder" => Some("kept: Has local files (out)"),
            _ => None,
        };
    }
    if group == "folders for worktrees that the settings name" {
        // In a folder that the user chose, only where a server makes them and with
        // a name as it gives.
        return match thread {
            "flat" | "deep" | "by-hand" => Some("kept: Outside the managed worktree folder"),
            _ => None,
        };
    }
    None
}

/// Both keep it, and say it differently.
fn other_words<'a>(upstream: &'a str, talia: &str) -> &'a str {
    match (upstream, talia) {
        // The first of two reasons.
        ("kept: Contains a nested Git repository", "kept: Has local files (.git)") => {
            "kept: Has local files (.git)"
        }
        _ => upstream,
    }
}

async fn compare(group: &Group) -> Result<()> {
    let mut storage = json!({ "worktreeAfterDays": 7, "worktreeOnDelete": true });
    for (name, value) in &group.rules {
        storage[name] = value.clone();
    }
    let mut settings = json!({ "storageCleanup": storage });
    for (name, value) in &group.settings {
        settings[name] = value.clone();
    }
    let server = Server::new(settings).await?;
    let real = |text: &str| {
        text.replace("$ROOT", &server.root.to_string_lossy())
            .replace("$BASE", &server.base.to_string_lossy())
            .replace("$HOME", &server.home.to_string_lossy())
    };
    for thread in &group.threads {
        server.sh(&real(&thread.setup))?;
        let mut own = json!({ "worktreePath": real(&thread.path), "branch": thread.branch });
        if let Some(days) = thread.settled {
            own["settledAt"] = json!(server.iso(days));
            own["settledOverride"] = json!("settled");
        }
        if thread.archived {
            own["archivedAt"] = json!(server.iso(thread.days));
        }
        server.thread(&thread.id, thread.days, own).await?;
        if thread.deleted {
            server.delete(&thread.id).await?;
        }
        if let Some(is_enabled) = thread.schedule {
            schedule(&server, &thread.id, is_enabled).await?;
        }
    }
    let outcomes = server.outcomes().await?;
    for thread in &group.threads {
        let id = &thread.id;
        let ours = outcomes.get(id).map(String::as_str);
        let theirs = group.outcomes.get(id).map(String::as_str);
        let expected = stricter(&group.name, id)
            .or_else(|| Some(other_words(theirs?, ours.unwrap_or_default())));
        assert_eq!(ours, expected, "{}: {id}", group.name);
        let is_left = std::fs::symlink_metadata(real(&thread.path)).is_ok();
        let stays = group.left.contains(id) || stricter(&group.name, id).is_some();
        assert_eq!(is_left, stays, "{}: {id}", group.name);
    }
    server.sh("test -e repo/a")
}

#[tokio::test]
async fn as_upstreams_cleanup_does() -> Result<()> {
    let recorded = include_str!("../upstream/expected/folders.json");
    let groups: Vec<Group> = serde_json::from_str(recorded)?;
    assert!(!groups.is_empty());
    for group in &groups {
        let compared = compare(group).await;
        compared.with_context(|| group.name.clone())?;
    }
    Ok(())
}
