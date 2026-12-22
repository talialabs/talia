//! `pullRequests.summary` against what upstream asked and answered
//! (`record.sh summary`), and which answers are kept.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::Want;
use talia_contracts_rpc::{PullRequestRef, PullRequestSummary};
use talia_kernel::{Cause, ProjectFolders};
use talia_model::ProjectId;
use talia_pull_requests::{Locator, Summaries};

use crate::branch::{git, git_driver};
use crate::fake::{Answer, Fake};

fn recorded() -> Vec<Value> {
    serde_json::from_str(include_str!("../upstream/expected/summary.json")).unwrap()
}

#[tokio::test]
async fn a_pull_request_is_asked_for_and_read_as_upstream_does() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let github = fake.github();
    for case in recorded() {
        let name = case["name"].as_str().unwrap();
        fake.server.take_seen();
        fake.server.queue(Answer::ok(&case["answer"]));
        let repository = Locator {
            host: case["host"].as_str().unwrap().to_owned(),
            owner: "example".to_owned(),
            name: "repo".to_owned(),
        };
        let read = github.pull_request_summary(&repository, 7, false).await;
        let sent: Vec<Value> = fake
            .server
            .take_seen()
            .into_iter()
            .map(|s| s.body)
            .collect();
        assert_eq!(json!(sent), case["request"], "{name}");
        match (read, case["result"].get("ok")) {
            (Ok(ours), Some(theirs)) => assert_eq!(&ours, theirs, "{name}"),
            (Err(ours), None) => {
                let theirs = case["result"]["error"]["message"].as_str().unwrap();
                let detail = theirs.split_once(": ").unwrap().1;
                assert_eq!(ours.to_string(), detail, "{name}");
            }
            (ours, theirs) => panic!("{name}: ours {ours:?}, upstream {theirs:?}"),
        }
    }
    Ok(())
}

/// One project, checked out in `folder`.
pub struct Folders(pub String);

#[async_trait]
impl ProjectFolders for Folders {
    async fn workspace_root(&self, project_id: &ProjectId) -> Result<Option<String>, Cause> {
        Ok((project_id.as_str() == "project:one").then(|| self.0.clone()))
    }
}

fn reference(extra: Value) -> PullRequestRef {
    let mut fields =
        json!({ "projectId": "project:one", "repository": "example/repo", "number": 7 });
    for (name, value) in extra.as_object().unwrap() {
        fields[name] = value.clone();
    }
    serde_json::from_value(fields).unwrap()
}

#[tokio::test]
async fn a_summary_is_read_for_the_projects_repository_and_kept() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let folder = tempfile::tempdir()?;
    git(folder.path(), &["init", "-q"]);
    let origin = "https://github.com/Example/Repo.git";
    git(folder.path(), &["remote", "add", "origin", origin]);
    let summaries = Summaries::new(
        git_driver(folder.path()),
        fake.github(),
        Want::ready(Arc::new(Folders(folder.path().display().to_string()))),
        Arc::new(fake.clock.clone()),
    );
    let open = recorded().remove(0);
    let answer = open["answer"].clone();
    fake.server.handle(move |_| Some(Answer::ok(&answer)));
    let asked = || fake.server.take_seen().len();

    let first = summaries.summary(&reference(json!({})), true).await;
    let first = first.map_err(|failure| anyhow::anyhow!(failure.wire()))?;
    assert_eq!(asked(), 1);
    // It is what the contract says.
    let decoded: PullRequestSummary = serde_json::from_value(first.clone())?;
    assert_eq!(serde_json::to_value(decoded)?, first);
    assert_eq!(first["projectId"], "project:one");
    assert_eq!(first["repository"], "example/repo");
    assert_eq!(first["state"], "open");
    assert_eq!(first["stack"]["position"], 2);

    // Within a minute even a reader that wants no old answer gets this one.
    let fresh = reference(json!({ "allowStale": false }));
    for reader in [reference(json!({})), fresh.clone()] {
        assert!(summaries.summary(&reader, true).await.is_ok());
    }
    assert_eq!(asked(), 0);
    fake.clock.advance(Duration::from_secs(61)).await;
    assert!(summaries.summary(&reference(json!({})), true).await.is_ok());
    assert_eq!(asked(), 0, "an open request is repeated to a plain reader");
    assert!(
        summaries
            .summary(&reference(json!({})), false)
            .await
            .is_ok()
    );
    assert_eq!(asked(), 1, "the sync reads past what is held");
    fake.clock.advance(Duration::from_secs(61)).await;
    assert!(summaries.summary(&fresh, true).await.is_ok());
    assert_eq!(asked(), 1);
    summaries.invalidate(Some(&reference(json!({}))));
    assert!(summaries.summary(&reference(json!({})), true).await.is_ok());
    assert_eq!(asked(), 1);

    let other = reference(json!({ "repository": "example/other" }));
    let refused = summaries.summary(&other, true).await.unwrap_err();
    assert_eq!(
        refused.wire(),
        json!({
            "_tag": "PullRequestOperationError",
            "operation": "resolveRepository",
            "detail": "The change request does not belong to the selected project.",
        })
    );
    // With its host named it is read all the same.
    let other = reference(json!({ "repository": "example/other", "host": "github.com" }));
    assert!(summaries.summary(&other, true).await.is_ok());
    assert_eq!(asked(), 1);

    let unknown = reference(json!({ "projectId": "project:two" }));
    let refused = summaries.summary(&unknown, true).await.unwrap_err();
    assert_eq!(
        refused.wire(),
        json!({ "_tag": "PullRequestUnavailableError", "reason": "provider-unsupported" })
    );
    Ok(())
}
