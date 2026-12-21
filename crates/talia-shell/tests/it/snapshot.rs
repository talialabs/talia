//! The snapshots, in every form, against upstream's.

use anyhow::{Context, Result};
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
            same(&ours.into_value(), theirs, id);
        }
    }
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
