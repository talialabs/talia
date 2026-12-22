//! The actions against what upstream asked GitHub and answered
//! (`record.sh act`), and the merges they publish.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{FutureExt, StreamExt};
use serde_json::{Value, json};
use talia_app::Want;
use talia_kernel::SettlementPullRequests;
use talia_pull_requests::{BranchLookup, Settlement, Summaries};

use crate::branch::{git, git_driver};
use crate::fake::{Answer, Fake};
use crate::list::{against_recording, project};
use crate::summary::Folders;

#[tokio::test]
async fn a_pull_request_is_acted_on_as_upstream_acts() -> anyhow::Result<()> {
    let recorded = include_str!("../upstream/expected/act.json");
    against_recording(
        recorded,
        vec![project("app", "Acme/App")?],
        |listing, mut input| {
            Box::pin(async move {
                let method = input["method"].as_str().unwrap_or("runAction").to_owned();
                if let Some(input) = input.as_object_mut() {
                    input.remove("method");
                }
                let done = listing.act(&method, &input).await;
                done.map(|_| Value::Null)
            })
        },
        |_| {},
    )
    .await
}

#[tokio::test]
async fn a_merge_is_published_once_github_says_it_happened() -> anyhow::Result<()> {
    let recorded: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/summary.json"))?;
    let answer = |name: &str| {
        let found = recorded.iter().find(|case| case["name"] == name);
        found.unwrap()["answer"].clone()
    };
    let fake = Fake::start().await?;
    let folder = tempfile::tempdir()?;
    git(folder.path(), &["init", "-q"]);
    let origin = "https://github.com/Example/Repo.git";
    git(folder.path(), &["remote", "add", "origin", origin]);
    let driver = git_driver(folder.path());
    let clock = Arc::new(fake.clock.clone());
    let summaries = Summaries::new(
        driver.clone(),
        fake.github(),
        Want::ready(Arc::new(Folders(folder.path().display().to_string()))),
        clock.clone(),
    );
    let lookup = BranchLookup::new(driver.clone(), fake.github(), HashMap::new());
    let settlement = Settlement::new(Arc::new(summaries), Arc::new(lookup), driver, clock);
    let mut merges = settlement.merges();
    let input = json!({
        "projectId": "project:one",
        "repository": "example/repo",
        "number": 7,
        "action": "merge",
    });

    // Only queued so far.
    let open = answer("open-in-a-stack");
    fake.server.handle(move |_| Some(Answer::ok(&open)));
    settlement.confirm_merge(&input).await;
    assert!(merges.next().now_or_never().is_none());

    fake.clock.advance(Duration::from_secs(61)).await;
    let merged = answer("merged-by-a-bot");
    fake.server.handle(move |_| Some(Answer::ok(&merged)));
    settlement.confirm_merge(&input).await;
    let Some(Some(merge)) = merges.next().now_or_never() else {
        anyhow::bail!("no merge was published");
    };
    assert_eq!(merge.project_id.as_str(), "project:one");
    assert_eq!(merge.repository, "example/repo");
    assert_eq!(merge.number, 7);
    assert_eq!(merge.merged_at, "2026-01-03T00:00:00Z");
    Ok(())
}
