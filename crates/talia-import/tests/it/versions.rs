//! Homes that released versions of T3 Code made (`tests/versions/make`): an
//! import has the projects, threads and messages that the release itself told of.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::Need;
use talia_import::{LegacyImporter, Report};
use talia_kernel::EventSink;
use talia_log::Log;
use talia_store::rusqlite::Connection;
use talia_store::{HEAD, Options, StateDir, Store};

use crate::home::{Home, changed, contents, env};

fn homes() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/versions/homes")
}

/// What each release said, by its version.
pub fn versions() -> Vec<Value> {
    let files = std::fs::read_dir(homes()).unwrap();
    let mut versions: Vec<Value> = { files.flatten() }
        .filter(|file| file.path().extension().is_some_and(|kind| kind == "json"))
        .map(|file| serde_json::from_slice(&std::fs::read(file.path()).unwrap()).unwrap())
        .collect();
    versions.sort_by_key(|made| made["migration"].as_u64());
    versions
}

pub fn unpacked(version: &str) -> Home {
    let home = Home::bare();
    let packed = std::fs::File::open(homes().join(format!("{version}.tar.zst"))).unwrap();
    let plain = zstd::Decoder::new(packed).unwrap();
    tar::Archive::new(plain).unpack(home.from()).unwrap();
    home
}

/// Threads of the first format are converted by the server that starts next.
pub async fn convert(home: &Home) {
    let state = StateDir::new(home.to().join("userdata"));
    let store = Store::open(Options::new(state)).await.unwrap();
    let sink: Arc<dyn EventSink> = Arc::new(Log::new(store.clone(), env()));
    let importer = LegacyImporter::new(
        Need::ready(Arc::new(store.clone())),
        Need::ready(sink),
        Need::ready(Arc::new(env())),
    );
    importer.reconcile_shells().await.unwrap();
    importer.pending_transcripts().await;
    store.close().await;
}

pub fn projects(db: &Connection) -> Value {
    let mut statement = db
        .prepare(
            "SELECT project_id, title, workspace_root FROM projection_projects
             WHERE deleted_at IS NULL ORDER BY project_id",
        )
        .unwrap();
    let rows = statement
        .query_map([], |row| {
            Ok(json!({
                "id": row.get::<_, String>(0)?,
                "title": row.get::<_, String>(1)?,
                "workspaceRoot": row.get::<_, String>(2)?,
            }))
        })
        .unwrap();
    rows.collect::<Result<Vec<_>, _>>().unwrap().into()
}

fn messages(db: &Connection, thread: &str) -> Vec<Value> {
    let mut statement = db
        .prepare(
            "SELECT payload_json FROM orchestration_v2_projection_messages
             WHERE thread_id = ?1 ORDER BY created_at, message_id",
        )
        .unwrap();
    let rows = statement
        .query_map([thread], |row| row.get::<_, String>(0))
        .unwrap();
    rows.map(|row| {
        let message: Value = serde_json::from_str(&row.unwrap()).unwrap();
        json!({
            "role": message["role"],
            "text": message["text"],
            "attachments": message["attachments"].as_array().map_or(0, Vec::len),
        })
    })
    .collect()
}

pub fn threads(db: &Connection) -> Value {
    let mut statement = db
        .prepare(
            "SELECT payload_json FROM orchestration_v2_projection_threads
             WHERE deleted_at IS NULL ORDER BY thread_id",
        )
        .unwrap();
    let rows = statement
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap();
    rows.map(|row| {
        let thread: Value = serde_json::from_str(&row.unwrap()).unwrap();
        json!({
            "id": thread["id"],
            "title": thread["title"],
            "projectId": thread["projectId"],
            "branch": thread["branch"],
            "pinned": !thread["pinnedAt"].is_null(),
            "archived": !thread["archivedAt"].is_null(),
            "settled": thread["settledOverride"] == "settled",
            "snoozedUntil": thread["snoozedUntil"],
            "group": thread["group"]["name"],
            "messages": messages(db, thread["id"].as_str().unwrap()),
        })
    })
    .collect::<Vec<_>>()
    .into()
}

fn holds(told: &str, words: &[&str]) {
    for word in words {
        assert!(told.contains(word), "{word} is not in: {told}");
    }
}

async fn comes_along(made: &Value) -> Report {
    let version = made["version"].as_str().unwrap();
    let refused = |what: &str| { made["refused"].as_array().unwrap() }.contains(&json!(what));
    let home = unpacked(version);
    let before = contents(&home.from());
    let report = { home.import().await }.unwrap_or_else(|error| panic!("{version}: {error}"));
    let after = contents(&home.from());
    assert!(changed(&before, &after).is_empty(), "{version}: the source");
    assert_eq!(report.unreadable, [], "{version}");
    let made_threads = made["threads"].as_array().unwrap();
    let count = i64::try_from(made_threads.len()).unwrap();
    assert_eq!(report.threads, count, "{version}");

    if made["generation"] == 1 {
        convert(&home).await;
    }
    let db = home.imported();
    assert_eq!(projects(&db), made["projects"], "{version}");
    let threads = threads(&db);
    for (thread, theirs) in threads.as_array().unwrap().iter().zip(made_threads) {
        assert_eq!(thread, theirs, "{version}");
    }
    assert_eq!(threads.as_array().unwrap().len(), made_threads.len());

    let state = home.to().join("userdata");
    let attachments =
        std::fs::read_dir(state.join("attachments")).map_or(0, |files| files.flatten().count());
    assert_eq!(attachments, usize::from(!refused("picture")), "{version}");
    // T3 Code keeps MCP servers since 0.1.14.
    let theirs = std::fs::read_to_string(home.from().join("userdata/settings.json")).unwrap();
    let has_servers = theirs.contains("https://mcp.invalid/mcp");
    let since = made["migration"].as_u64() >= Some(130);
    assert_eq!(has_servers, since, "{version}");
    let settings = std::fs::read_to_string(state.join("settings.json")).unwrap();
    holds(&settings, &["claude_work"]);
    assert_eq!(settings.contains("https://mcp.invalid/mcp"), has_servers);
    assert!(!settings.contains("made-up-key"), "{version}: {settings}");
    let keys = std::fs::read_to_string(state.join("keybindings.json")).unwrap();
    holds(&keys, &["mod+alt+9"]);
    let told = report.to_string();
    holds(&told, &["claude_work.environment.WORK_KEY"]);
    assert_eq!(
        told.contains("mcpServers.tracker"),
        has_servers,
        "{version}: {told}"
    );
    if !refused("schedule") {
        let on: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM scheduled_tasks WHERE enabled != 0",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(on, 0, "{version}: a schedule is on");
        holds(&told, &["Every morning"]);
    }
    report
}

#[tokio::test(flavor = "multi_thread")]
async fn every_release_comes_along() {
    let versions = versions();
    assert!(versions.len() >= 11, "only {} homes", versions.len());
    for made in &versions {
        let report = comes_along(made).await;
        let migration = made["migration"].as_u64().unwrap();
        assert_eq!(report.newer.is_some(), migration > u64::from(HEAD));
    }
}
