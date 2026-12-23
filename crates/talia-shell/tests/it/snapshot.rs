//! The snapshots, in every form, against upstream's.

use anyhow::{Context, Result};
use talia_model::{ThreadId, ThreadShell};
use talia_shell::{Form, Trims};

use crate::fixture::{Filled, same, shell_fixture};

#[tokio::test]
async fn every_thread_as_upstream_reads_it() -> Result<()> {
    let fixture = shell_fixture()?;
    let filled = Filled::new(&fixture["tables"]).await?;
    let reader = filled.reader(&fixture["projects"])?;
    same(&reader.thread_snapshot().await?, &fixture["all"], "all");
    for list in ["threads", "archivedThreads"] {
        for theirs in fixture["all"][list].as_array().context("rows")? {
            let id = theirs["id"].as_str().context("id")?;
            let ours = reader.thread_shell(id).await?.context("no row")?;
            let ours = ours.into_value();
            same(&ours, theirs, id);
            // What the port `ThreadShells` gives other crates.
            let typed: ThreadShell = serde_json::from_value(ours).context(id.to_owned())?;
            assert_eq!(typed.id.as_str(), id);
        }
    }
    let ids = ["t-deleted", "no-such-thread"].map(|id| ThreadId::new(id).unwrap());
    assert!(reader.thread_shells(&ids).await?.is_empty());
    assert!(reader.thread_shell("t-deleted").await?.is_none());
    Ok(())
}

#[tokio::test]
async fn the_http_snapshot_in_each_form() -> Result<()> {
    let fixture = shell_fixture()?;
    let filled = Filled::new(&fixture["tables"]).await?;
    let reader = filled.reader(&fixture["projects"])?;
    for case in fixture["http"].as_array().context("cases")? {
        let flag = |name: &str| case[name].as_bool() == Some(true);
        let trims = Trims {
            idle_subagents: flag("omit"),
            older_settled: flag("omit"),
        };
        let form = Form {
            compact_shell: flag("compact"),
            compact_ids: flag("compact"),
        };
        let ours = reader.http_snapshot(trims, form).await?;
        let label = format!("omit {} compact {}", flag("omit"), flag("compact"));
        same(&ours, &case["expected"], &label);
    }
    Ok(())
}

#[tokio::test]
async fn an_old_threads_one_link_as_upstream_lists_it() -> Result<()> {
    let fixture = shell_fixture()?;
    let filled = Filled::new(&fixture["tables"]).await?;
    let reader = filled.reader(&fixture["projects"])?;
    let id = fixture["all"]["threads"][0]["id"].as_str().context("id")?;
    let cases = include_str!("../fixtures/legacy-links.json");
    for case in serde_json::from_str::<Vec<serde_json::Value>>(cases)? {
        let linked = case["linkedPullRequest"].to_string();
        let thread = id.to_owned();
        filled
            .store
            .write(move |tx| {
                tx.execute(
                    "UPDATE orchestration_v2_projection_threads SET payload_json = \
                     json_set(json_remove(payload_json, '$.pullRequests'), \
                     '$.linkedPullRequest', json(?1)) WHERE thread_id = ?2",
                    [&linked, &thread],
                )?;
                Ok::<_, talia_store::Error>(())
            })
            .await?;
        let ours = reader.thread_shell(id).await?.context("no row")?;
        let url = case["linkedPullRequest"]["url"].as_str().context("url")?;
        same(
            &ours.into_value()["pullRequests"],
            &case["pullRequests"],
            url,
        );
    }
    Ok(())
}
