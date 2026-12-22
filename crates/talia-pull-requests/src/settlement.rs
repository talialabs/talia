//! What automatic settlement asks: the parts of `PullRequestService`,
//! `GitManager` and `RepositoryIdentityResolver` that
//! `ThreadSettlementService.ts` calls.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use futures_util::stream::{self, BoxStream};
use serde_json::{Value, json};
use talia_contracts_rpc::PullRequestRef;
use talia_git::{GitDriver, Invoke};
use talia_kernel::{
    BranchLookup as Lookup, Cause, CheckoutPullRequest, PullRequestOutcome, PullRequestReference,
    PullRequestSummary, SettlementPullRequests, cause,
};
use tokio::sync::broadcast;

use crate::branch::BranchLookup;
use crate::remote;
use crate::repository;
use crate::summary::Summaries;

/// The answers of [`SettlementPullRequests`].
#[derive(Clone)]
pub struct Settlement {
    summaries: Arc<Summaries>,
    branches: Arc<BranchLookup>,
    git: GitDriver,
    refreshes: broadcast::Sender<()>,
}

impl Settlement {
    pub fn new(summaries: Arc<Summaries>, branches: Arc<BranchLookup>, git: GitDriver) -> Self {
        Self {
            summaries,
            branches,
            git,
            refreshes: broadcast::channel(1).0,
        }
    }

    /// Somebody refreshed pull requests by hand.
    pub fn refreshed(&self) {
        // Nobody may be listening.
        let _ = self.refreshes.send(());
    }
}

fn summary_of(found: &Value) -> Option<PullRequestSummary> {
    let text = |key: &str| found[key].as_str().map(str::to_owned);
    Some(PullRequestSummary {
        state: match found["state"].as_str()? {
            "open" => PullRequestOutcome::Open,
            "closed" => PullRequestOutcome::Closed,
            "merged" => PullRequestOutcome::Merged,
            _ => return None,
        },
        closed_at: text("closedAt"),
        merged_at: text("mergedAt"),
        updated_at: text("updatedAt")?,
    })
}

#[async_trait]
impl SettlementPullRequests for Settlement {
    async fn summary(
        &self,
        reference: &PullRequestReference,
        bypass_cache: bool,
    ) -> Result<PullRequestSummary, Cause> {
        let reference: PullRequestRef = serde_json::from_value(json!({
            "projectId": reference.project_id,
            "repository": reference.repository,
            "number": reference.number,
        }))
        .map_err(cause)?;
        if bypass_cache {
            self.summaries.invalidate(Some(&reference));
        }
        let found = self
            .summaries
            .summary(&reference, false)
            .await
            .map_err(|failure| cause(failure.detail))?;
        summary_of(&found).ok_or_else(|| cause("The pull request's state could not be read."))
    }

    async fn branch_pull_request(
        &self,
        cwd: &str,
        branch: &str,
        lookup: Lookup,
    ) -> Result<Option<CheckoutPullRequest>, Cause> {
        self.branches
            .checkout_pull_request(cwd, branch, lookup.refresh)
            .await
    }

    async fn repository_key(&self, workspace_root: &str) -> Option<String> {
        let run = async |args: &[&str]| {
            let root = Path::new(workspace_root);
            let invoke = Invoke::new("RepositoryIdentityResolver.resolve", root, args)
                .allow_failure()
                .timeout(Duration::from_secs(5))
                .max_output(1024 * 1024);
            let done = self.git.run(invoke).await.ok()?;
            Some((done.exit_code, done.stdout))
        };
        let (code, listing) = run(&["remote", "-v"]).await?;
        if code != 0 {
            return None;
        }
        let resolved = run(&["config", "--get-regexp", r"^remote\..*\.gh-resolved$"])
            .await
            .filter(|(code, _)| *code == 0)
            .map(|(_, stdout)| stdout)
            .unwrap_or_default();
        let url = repository::primary_remote(&listing, &resolved)?;
        Some(remote::normalize_url(url))
    }

    fn refreshes(&self) -> BoxStream<'static, ()> {
        let receiver = self.refreshes.subscribe();
        stream::unfold(receiver, |mut receiver| async move {
            match receiver.recv().await {
                Ok(()) | Err(broadcast::error::RecvError::Lagged(_)) => Some(((), receiver)),
                Err(broadcast::error::RecvError::Closed) => None,
            }
        })
        .boxed()
    }
}
