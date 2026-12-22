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
    let (fixture, app, _filled) = server().await?;
    let ours = call(&app, "orchestration.getArchivedShellSnapshot", json!({})).await?;
    let theirs = &fixture["archived"];
    same(&ours["threads"], &theirs["archivedThreads"], "archived");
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

/// Archived threads count, deleted ones do not. Upstream does not order them.
#[tokio::test]
async fn the_threads_of_a_worktree() -> Result<()> {
    let (_, app, filled) = server().await?;
    let recorded: Value = serde_json::from_str(include_str!("../fixtures/worktrees.json"))?;
    let directory = tempfile::tempdir()?;
    let root = directory.path().canonicalize()?;
    for folder in recorded["folders"].as_array().context("folders")? {
        std::fs::create_dir_all(root.join(folder.as_str().context("a name")?))?;
    }
    for (link, target) in recorded["links"].as_object().context("links")? {
        let target = root.join(target.as_str().context("a name")?);
        std::os::unix::fs::symlink(target, root.join(link))?;
    }
    let real = |path: &Value| -> Result<String> {
        let path = path.as_str().context("a path")?;
        Ok(path.replace("$DIR", root.to_str().context("text")?))
    };

    // The archived ones first, so that they are among those with a path.
    let mut ids: Vec<String> = filled
        .store
        .read(|conn| {
            conn.prepare(
                "SELECT thread_id FROM orchestration_v2_projection_threads
                 WHERE deleted_at IS NULL ORDER BY archived_at IS NULL, thread_id",
            )?
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()
            .map_err(talia_store::Error::from)
        })
        .await?;
    let stored = recorded["stored"].as_array().context("paths")?;
    assert!(ids.len() > stored.len(), "a thread per path");
    let deleted = ids.pop().context("one more")?;
    let mut paths = Vec::new();
    for (id, path) in ids.iter().zip(stored) {
        paths.push((id.clone(), real(path)?));
    }
    paths.push((deleted.clone(), real(&stored[0])?));
    filled
        .store
        .write(move |tx| {
            let threads = "orchestration_v2_projection_threads";
            tx.execute(
                &format!("UPDATE {threads} SET payload_json = json_remove(payload_json, '$.worktreePath')"),
                [],
            )?;
            for (id, path) in &paths {
                tx.execute(
                    &format!(
                        "UPDATE {threads}
                         SET payload_json = json_set(payload_json, '$.worktreePath', ?2)
                         WHERE thread_id = ?1"
                    ),
                    [id, path],
                )?;
            }
            tx.execute(
                &format!("UPDATE {threads} SET deleted_at = updated_at WHERE thread_id = ?1"),
                [&deleted],
            )?;
            Ok::<_, talia_store::Error>(())
        })
        .await?;

    for case in recorded["cases"].as_array().context("cases")? {
        let payload = json!({ "worktreePath": real(&case["asked"])? });
        let ours = call(&app, "orchestration.getWorktreeThreadIds", payload).await?;
        let mut found = Vec::new();
        for id in ours["threadIds"].as_array().context("ids")? {
            let place = ids.iter().position(|known| *id == **known);
            found.push(place.context("a thread with a path")?);
        }
        found.sort_unstable();
        assert_eq!(json!(found), case["found"], "{}", case["asked"]);
    }
    Ok(())
}
