//! The listings, against upstream's answers.

use std::sync::Arc;

use anyhow::{Context, Result, anyhow};
use serde_json::{Value, json};
use talia_app::{App, RpcRequest};
use talia_kernel::testing::FakeSink;

use crate::fixture::{Filled, Projects, projects, same, shell_fixture};

async fn call(app: &App, method: &str, payload: Value) -> Result<Value> {
    let request = RpcRequest::local(method, payload);
    let answered = app.rpc.call(request).await;
    answered.map_err(|error| anyhow!("{method}: {error}"))
}

async fn server() -> Result<(Value, App, Filled)> {
    let fixture = shell_fixture()?;
    let filled = Filled::new(&fixture["tables"]).await?;
    let listed = Projects(projects(&fixture["projects"])?);
    let app = filled.app(&FakeSink::default(), Arc::new(listed))?;
    Ok((fixture, app, filled))
}

#[tokio::test]
async fn a_threads_family() -> Result<()> {
    let (fixture, app, _filled) = server().await?;
    for case in fixture["family"].as_array().context("cases")? {
        let payload = json!({ "threadId": case["threadId"] });
        let ours = call(&app, "orchestration.getThreadFamily", payload).await?;
        same(
            &ours["threads"],
            &case["expected"],
            &case["threadId"].to_string(),
        );
        same(
            &ours["snapshotSequence"],
            &fixture["all"]["snapshotSequence"],
            "sequence",
        );
    }
    Ok(())
}

#[tokio::test]
async fn the_archive() -> Result<()> {
    let (fixture, app, filled) = server().await?;
    let ours = call(&app, "orchestration.getArchivedShellSnapshot", json!({})).await?;
    let theirs = &fixture["archived"];
    // The redesign adds how many messages each thread has; the pin has none.
    let mut listed = ours["threads"].clone();
    for thread in listed.as_array_mut().context("threads")? {
        let row = thread.as_object_mut().context("thread")?;
        assert_eq!(row.remove("messageCount"), Some(json!(0)));
    }
    same(&listed, &theirs["archivedThreads"], "archived");
    same(
        &ours["snapshotSequence"],
        &theirs["snapshotSequence"],
        "sequence",
    );
    same(
        &ours["projects"],
        &fixture["http"][0]["expected"]["projects"],
        "projects",
    );
    assert_eq!(ours["schemaVersion"], 2);

    // Said by the user or the agent and no longer being written.
    filled
        .store
        .write(|tx| {
            let mut add = tx.prepare(
                "INSERT INTO orchestration_v2_projection_messages
                 (message_id, thread_id, role, streaming, created_at, updated_at, payload_json)
                 VALUES (?1, 't-archived', ?2, ?3, ?4, ?4, '{}')",
            )?;
            let rows = [
                ("user", 0),
                ("assistant", 0),
                ("assistant", 1),
                ("system", 0),
            ];
            for (at, (role, streaming)) in rows.iter().enumerate() {
                add.execute((
                    format!("message-{at}"),
                    role,
                    streaming,
                    "2026-01-01T00:00:00.000Z",
                ))?;
            }
            Ok::<_, talia_store::Error>(())
        })
        .await?;
    let ours = call(&app, "orchestration.getArchivedShellSnapshot", json!({})).await?;
    assert_eq!(ours["threads"][0]["messageCount"], 2);
    Ok(())
}

#[tokio::test]
async fn titles_and_link_metadata() -> Result<()> {
    let (fixture, app, _filled) = server().await?;
    let payload = json!({ "threadIds": fixture["ids"] });
    let titles = call(&app, "orchestration.getThreadTitles", payload.clone()).await?;
    same(&titles, &fixture["titles"], "titles");
    let links = call(&app, "orchestration.getThreadLinkMetadata", payload).await?;
    same(&links, &fixture["linkMetadata"], "link metadata");
    Ok(())
}

#[tokio::test]
async fn older_settled_threads() -> Result<()> {
    let (fixture, app, _filled) = server().await?;
    let cases = fixture["older"].as_array().context("cases")?;
    for (index, case) in cases.iter().enumerate() {
        let mut payload = case["input"].clone();
        payload["compactShell"] = true.into();
        payload["compactIds"] = true.into();
        let ours = call(&app, "orchestration.getOlderSettledThreads", payload).await?;
        same(&ours, &case["expected"], &format!("page {index}"));
    }
    Ok(())
}
