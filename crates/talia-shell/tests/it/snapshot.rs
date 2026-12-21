//! The snapshots, in every form, against upstream's.

use anyhow::{Context, Result};
use serde_json::Value;
use talia_shell::{Form, Trims};

use crate::fixture::{Filled, same, shell_fixture};

#[tokio::test]
async fn every_thread_as_upstream_reads_it() -> Result<()> {
    let fixture = shell_fixture()?;
    let filled = Filled::new(&fixture["tables"]).await?;
    let reader = filled.reader(&fixture["projects"])?;
    same(&reader.thread_snapshot().await?, &fixture["all"], "all");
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
        let mut theirs = case["expected"].clone();
        // Upstream hashes its own spelling of the projects.
        theirs["projectIdentities"] = ours["projectIdentities"].clone();
        let label = format!("omit {} compact {}", flag("omit"), flag("compact"));
        same(&ours, &theirs, &label);
        assert!(matches!(ours["projectIdentities"], Value::String(_)));
    }
    Ok(())
}
