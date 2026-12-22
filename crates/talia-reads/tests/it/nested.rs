//! `has_provider_thread` and `live_nested_threads`, on rows written here.

use anyhow::Result;
use talia_kernel::Reads;
use talia_model::{ProviderThreadId, ThreadId};
use talia_reads::SqlReads;
use talia_store::rusqlite::params;
use talia_store::{Options, StateDir, Store};

/// Id, parent, relationship, side chat, deleted.
type Row = (
    &'static str,
    Option<&'static str>,
    Option<&'static str>,
    bool,
    bool,
);

const THREADS: &[Row] = &[
    ("root", None, None, false, false),
    ("child", Some("root"), Some("subagent"), false, false),
    ("grandchild", Some("child"), Some("subagent"), false, false),
    ("side", Some("root"), Some("fork"), true, false),
    ("fork", Some("root"), Some("fork"), false, false),
    ("gone", Some("root"), Some("subagent"), false, true),
];

#[tokio::test]
async fn nested_threads_are_found_by_lineage() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let store = Store::open(Options::new(StateDir::new(directory.path()))).await?;
    store
        .write(|tx| -> Result<(), talia_store::Error> {
            for (id, parent, relationship, side, deleted) in THREADS {
                let payload = serde_json::json!({
                    "lineage": {
                        "rootThreadId": "root",
                        "parentThreadId": parent,
                        "relationshipToParent": relationship,
                        "sideChat": side,
                    },
                });
                tx.execute(
                    "INSERT INTO orchestration_v2_projection_threads
                    (thread_id, project_id, title, default_provider, runtime_mode,
                    interaction_mode, created_at, updated_at, deleted_at, payload_json)
                    VALUES (?, 'p', 't', 'claudeAgent', 'full-access', 'default', '', '', ?, ?)",
                    params![id, deleted.then_some("then"), payload.to_string()],
                )?;
            }
            tx.execute(
                "INSERT INTO orchestration_v2_projection_provider_threads
                (provider_thread_id, thread_id, provider, status, updated_at, payload_json)
                VALUES ('kept', 'gone', 'claudeAgent', 'idle', '', '{}')",
                [],
            )?;
            Ok(())
        })
        .await?;
    let reads = SqlReads::new(store);

    let id = |text: &str| ThreadId::new(text);
    let pair = |child: &str, parent: &str| -> Result<_> { Ok((id(child)?, id(parent)?)) };
    assert_eq!(
        reads.live_nested_threads(&id("child")?).await?,
        [
            pair("child", "root")?,
            pair("grandchild", "child")?,
            pair("side", "root")?
        ]
    );
    let root = id("root")?;
    let kept = ProviderThreadId::new("kept")?;
    let other = ProviderThreadId::new("other")?;
    assert!(reads.has_provider_thread(&root, &kept).await?);
    assert!(!reads.has_provider_thread(&root, &other).await?);
    Ok(())
}

#[tokio::test]
async fn a_group_is_its_open_threads() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let store = Store::open(Options::new(StateDir::new(directory.path()))).await?;
    store
        .write(|tx| -> Result<(), talia_store::Error> {
            let group = |id: &str| serde_json::json!({ "id": id, "name": "One" });
            let rows = [
                ("open", None, None, serde_json::json!({ "group": group("g") })),
                ("woken", None, None, serde_json::json!({ "group": group("g"), "settledOverride": "active", "settledAt": null })),
                ("other", None, None, serde_json::json!({ "group": group("h") })),
                ("none", None, None, serde_json::json!({ "group": null })),
                ("settled", None, None, serde_json::json!({ "group": group("g"), "settledAt": "then" })),
                ("kept-settled", None, None, serde_json::json!({ "group": group("g"), "settledOverride": "settled" })),
                ("archived", Some("then"), None, serde_json::json!({ "group": group("g") })),
                ("deleted", None, Some("then"), serde_json::json!({ "group": group("g") })),
            ];
            for (id, archived, deleted, payload) in rows {
                tx.execute(
                    "INSERT INTO orchestration_v2_projection_threads
                    (thread_id, project_id, title, default_provider, runtime_mode,
                    interaction_mode, created_at, updated_at, archived_at, deleted_at, payload_json)
                    VALUES (?, 'p', 't', 'claudeAgent', 'full-access', 'default', '', '', ?, ?, ?)",
                    params![id, archived, deleted, payload.to_string()],
                )?;
            }
            Ok(())
        })
        .await?;
    let reads = SqlReads::new(store);
    let expected = [ThreadId::new("open")?, ThreadId::new("woken")?];
    assert_eq!(reads.group_members("g").await?, expected);
    assert!(reads.group_members("none").await?.is_empty());
    Ok(())
}
