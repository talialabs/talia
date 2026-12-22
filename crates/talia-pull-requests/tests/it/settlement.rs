//! The answers settlement asks for.

use std::sync::Arc;

use futures_util::{FutureExt, StreamExt};
use talia_app::Want;
use talia_kernel::{
    BranchLookup, PullRequestOutcome, PullRequestReference, SettlementPullRequests,
};
use talia_model::ProjectId;
use talia_pull_requests::{Settlement, Summaries};

use crate::branch::{World, git, recorded, world};

fn settlement(world: &World) -> Settlement {
    let github = world.fake.github_by_host();
    let clock = Arc::new(world.fake.clock.clone());
    let summaries = Summaries::new(world.driver.clone(), github, Want::absent(), clock.clone());
    Settlement::new(
        Arc::new(summaries),
        Arc::clone(&world.lookup),
        world.driver.clone(),
        clock,
    )
}

/// `GitManager.branchPullRequest` shows for a branch what its status shows, so
/// upstream's recorded statuses say what it answers.
#[tokio::test]
async fn a_branch_has_the_pull_request_its_status_shows() -> anyhow::Result<()> {
    let mut compared = 0;
    for case in recorded() {
        let name = case["name"].as_str().unwrap();
        let world = world(&case).await;
        let settlement = settlement(&world);
        let branch = git(&world.folder, &["rev-parse", "--abbrev-ref", "HEAD"]);
        let found = settlement
            .branch_pull_request(
                world.folder.to_str().unwrap(),
                branch.trim(),
                BranchLookup::default(),
            )
            .await;
        let theirs = &case["status"]["pr"];
        match found {
            Ok(Some(found)) => {
                compared += 1;
                assert_eq!(found.number, theirs["number"].as_u64().unwrap(), "{name}");
                assert_eq!(found.url, theirs["url"].as_str().unwrap(), "{name}");
                let state = match found.state {
                    PullRequestOutcome::Open => "open",
                    PullRequestOutcome::Closed => "closed",
                    PullRequestOutcome::Merged => "merged",
                };
                assert_eq!(state, theirs["state"].as_str().unwrap(), "{name}");
                let merged = found.merged_at.is_some();
                assert!(!merged || state == "merged", "{name}");
                let key = found.repository_key.unwrap();
                assert!(found.url.to_lowercase().contains(&key), "{name}: {key}");
            }
            Ok(None) | Err(_) => assert!(theirs.is_null(), "{name}: {theirs}"),
        }
    }
    assert!(compared > 5, "{compared}");
    Ok(())
}

#[tokio::test]
async fn the_folders_repository_is_named_and_refreshes_are_told() -> anyhow::Result<()> {
    let case = recorded().swap_remove(0);
    let world = world(&case).await;
    let settlement = settlement(&world);
    let folder = world.folder.to_str().unwrap().to_owned();
    assert_eq!(
        settlement.repository_key(&folder).await.as_deref(),
        Some("github.com/acme/widget")
    );
    // The repository a fork came from stands before the fork.
    git(
        &world.folder,
        &[
            "remote",
            "add",
            "upstream",
            "git@github.com:Other/Widget.git",
        ],
    );
    assert_eq!(
        settlement.repository_key(&folder).await.as_deref(),
        Some("github.com/other/widget")
    );
    assert_eq!(settlement.repository_key("/nonexistent").await, None);

    let none = settlement
        .branch_pull_request("/nonexistent", "main", BranchLookup::default())
        .await;
    assert!(matches!(none, Ok(None)), "{none:?}");

    let mut refreshes = settlement.refreshes();
    assert!(refreshes.next().now_or_never().is_none());
    settlement.refreshed();
    assert_eq!(refreshes.next().await, Some(()));

    // Without the projects nothing is known of a linked pull request.
    let reference = PullRequestReference {
        project_id: serde_json::from_str::<ProjectId>("\"project:one\"")?,
        repository: "acme/widget".to_owned(),
        number: 1,
    };
    assert!(settlement.summary(&reference, false).await.is_err());
    Ok(())
}
