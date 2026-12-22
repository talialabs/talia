//! The threads of an issue, out of a store of the real schema, with the cases
//! of upstream's `linkedThreads.test.ts`.

use anyhow::Result;
use serde_json::{Value, json};
use talia_issues::linked_threads;
use talia_store::{Error, Options, StateDir, Store};

fn day(day: u32) -> String {
    format!("2026-11-0{day}T00:00:00.000Z")
}

struct Thread {
    id: &'static str,
    updated: u32,
    archived: bool,
    deleted: bool,
    payload: Value,
}

impl Thread {
    fn new(id: &'static str, updated: u32, payload: Value) -> Self {
        Self {
            id,
            updated,
            archived: false,
            deleted: false,
            payload,
        }
    }
}

async fn store_with(threads: Vec<Thread>) -> Result<(tempfile::TempDir, Store)> {
    let directory = tempfile::tempdir()?;
    let store = Store::open(Options::new(StateDir::new(directory.path()))).await?;
    for thread in threads {
        let at = day(thread.updated);
        let archived = thread.archived.then(|| at.clone());
        let deleted = thread.deleted.then(|| at.clone());
        let written = store.write(move |tx| -> Result<(), Error> {
            tx.execute(
                "INSERT INTO orchestration_v2_projection_threads (thread_id, project_id, title, \
                 default_provider, runtime_mode, interaction_mode, created_at, updated_at, \
                 archived_at, deleted_at, payload_json) \
                 VALUES (?1, 'project-1', ?1, 'codex', 'full-access', 'default', ?2, ?3, ?4, ?5, ?6)",
                (
                    thread.id,
                    day(1),
                    &at,
                    &archived,
                    &deleted,
                    thread.payload.to_string(),
                ),
            )?;
            Ok(())
        });
        written.await?;
    }
    Ok((directory, store))
}

fn ids(found: &Value) -> Vec<&str> {
    let threads = found["threads"].as_array().into_iter().flatten();
    threads.filter_map(|t| t["id"].as_str()).collect()
}

#[tokio::test]
async fn every_thread_linked_to_exactly_one_issue_is_found_the_newest_first() -> Result<()> {
    let issue =
        json!({ "tracker": "linear", "host": "linear.app", "scope": "eng", "key": "ENG-7" });
    let changed = |name: &str, value: &str| {
        let mut issue = issue.clone();
        issue[name] = json!(value);
        issue
    };
    let linked = |issues: Vec<Value>| json!({ "issues": issues });
    let one = linked(vec![issue.clone()]);
    let (_directory, store) = store_with(vec![
        Thread::new("older", 1, one.clone()),
        Thread::new(
            "newer",
            2,
            linked(vec![changed("key", "ENG-8"), issue.clone()]),
        ),
        Thread::new(
            "settled",
            3,
            json!({ "issues": [issue], "settledOverride": "settled" }),
        ),
        Thread {
            archived: true,
            ..Thread::new("archived", 4, one.clone())
        },
        Thread {
            deleted: true,
            ..Thread::new("deleted", 5, one.clone())
        },
        Thread::new(
            "side-chat",
            5,
            json!({ "issues": [issue], "lineage": { "sideChat": true } }),
        ),
        Thread::new("other-key", 5, linked(vec![changed("key", "ENG-70")])),
        Thread::new("other-scope", 5, linked(vec![changed("scope", "design")])),
        Thread::new(
            "other-tracker",
            5,
            linked(vec![changed("tracker", "github")]),
        ),
        Thread::new("unlinked", 5, linked(Vec::new())),
    ])
    .await?;

    let found = linked_threads(&store, "linear", "Linear.app", "ENG", "ENG-7").await?;
    let row = |id: &str, archived: Option<String>, settled: bool| json!({ "id": id, "projectId": "project-1", "title": id, "archivedAt": archived, "settled": settled });
    assert_eq!(
        found,
        json!({ "threads": [
            row("archived", Some(day(4)), false),
            row("settled", None, true),
            row("newer", None, false),
            row("older", None, false),
        ] })
    );
    Ok(())
}

#[tokio::test]
async fn a_key_beyond_ascii_is_found_in_any_letter_case() -> Result<()> {
    let linked = |key: &str| json!({ "issues": [{ "tracker": "linear", "host": "linear.app", "scope": "eng", "key": key }] });
    let (_directory, store) = store_with(vec![
        Thread::new("lowercase", 1, linked("äb-1")),
        Thread::new("mixed", 2, linked("Äb-1")),
        Thread::new("umlaut", 3, linked("ÄB-1")),
    ])
    .await?;
    for key in ["ÄB-1", "äb-1", "äB-1"] {
        let found = linked_threads(&store, "linear", "linear.app", "eng", key).await?;
        assert_eq!(ids(&found), ["umlaut", "mixed", "lowercase"], "{key}");
    }
    Ok(())
}
