//! The threads of a pull request, out of a store of the real schema.

use anyhow::Result;
use serde_json::{Value, json};
use talia_pull_requests::linked_threads;
use talia_store::{Error, Options, StateDir, Store};

fn link(number: u64, source: &str) -> Value {
    json!({
        "host": "github.com",
        "repository": "Acme/App",
        "number": number,
        "url": format!("https://github.com/Acme/App/pull/{number}"),
        "source": source,
    })
}

#[tokio::test]
async fn the_threads_linked_to_a_pull_request_are_listed() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let store = Store::open(Options::new(StateDir::new(directory.path()))).await?;
    let thread = |id: &str, updated: &str, deleted: Option<&str>, payload: Value| {
        let (id, updated) = (id.to_owned(), updated.to_owned());
        let deleted = deleted.map(str::to_owned);
        store.write(move |tx| -> Result<(), Error> {
            tx.execute(
                "INSERT INTO orchestration_v2_projection_threads (thread_id, project_id, title, \
                 default_provider, runtime_mode, interaction_mode, created_at, updated_at, \
                 deleted_at, payload_json) VALUES (?1, 'app', ?1, 'p', 'r', 'i', ?2, ?2, ?3, ?4)",
                (&id, &updated, &deleted, payload.to_string()),
            )?;
            Ok(())
        })
    };
    let linked = json!({ "pullRequests": [link(7, "manual")] });
    thread("older", "2026-01-01", None, linked.clone()).await?;
    thread(
        "settled",
        "2026-01-02",
        None,
        json!({ "pullRequests": [link(7, "manual")], "settledOverride": "settled" }),
    )
    .await?;
    thread("gone", "2026-01-03", Some("2026-01-04"), linked).await?;
    thread(
        "another",
        "2026-01-03",
        None,
        json!({ "pullRequests": [link(8, "manual")] }),
    )
    .await?;
    thread(
        "dismissed",
        "2026-01-03",
        None,
        json!({ "pullRequests": [link(7, "stack-dismissed")] }),
    )
    .await?;
    thread(
        "side",
        "2026-01-03",
        None,
        json!({ "pullRequests": [link(7, "manual")], "lineage": { "sideChat": true } }),
    )
    .await?;

    let found = linked_threads(&store, "GitHub.com", "acme/app", 7).await;
    let row = |id: &str, settled: bool| json!({ "id": id, "projectId": "app", "title": id, "archivedAt": null, "settled": settled });
    assert_eq!(
        found,
        Ok(json!({ "threads": [row("settled", true), row("older", false)] }))
    );
    Ok(())
}
