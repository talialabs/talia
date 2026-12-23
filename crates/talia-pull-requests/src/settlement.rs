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
    BranchLookup as Lookup, BranchPullRequests, Cause, CheckoutPullRequest, PullRequestMerge,
    PullRequestOutcome, PullRequestReference, PullRequestSummary, SettlementPullRequests, cause,
};
use talia_prims::{Clock, DateTimeUtc};
use tokio::sync::broadcast;

use crate::branch::BranchLookup;
use crate::list::Listing;
use crate::remote;
use crate::repository;
use crate::summary::Summaries;

/// The answers of [`SettlementPullRequests`].
#[derive(Clone)]
pub struct Settlement {
    summaries: Arc<Summaries>,
    branches: Arc<BranchLookup>,
    git: GitDriver,
    clock: Arc<dyn Clock>,
    refreshes: broadcast::Sender<()>,
    merges: broadcast::Sender<PullRequestMerge>,
}

impl Settlement {
    pub fn new(
        summaries: Arc<Summaries>,
        branches: Arc<BranchLookup>,
        git: GitDriver,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            summaries,
            branches,
            git,
            clock,
            refreshes: broadcast::channel(1).0,
            merges: broadcast::channel(64).0,
        }
    }

    /// Publishes a merge made through the server, once its host says it
    /// happened: the action may only have queued it. `input` is the action's.
    pub async fn confirm_merge_on(&self, listing: &Listing, input: &Value) {
        match Box::pin(listing.linked_summary(input)).await {
            Some(Ok(found)) => self.announce(input, &found),
            Some(Err(_)) => {}
            None => self.confirm_merge(input).await,
        }
    }

    /// The same on GitHub.
    pub async fn confirm_merge(&self, input: &Value) {
        let Ok(reference) = serde_json::from_value::<PullRequestRef>(input.clone()) else {
            return;
        };
        if let Ok(found) = self.summaries.summary(&reference, false).await {
            self.announce(input, &found);
        }
    }

    fn announce(&self, input: &Value, found: &Value) {
        if found["state"] != "merged" {
            return;
        }
        let Ok(reference) = serde_json::from_value::<PullRequestRef>(input.clone()) else {
            return;
        };
        let repository = input["repository"].as_str().unwrap_or_default();
        let merged_at = found["mergedAt"].as_str().map_or_else(
            || DateTimeUtc::now(self.clock.as_ref()).format_iso(),
            str::to_owned,
        );
        // Nobody may be listening.
        let _ = self.merges.send(PullRequestMerge {
            project_id: reference.project_id,
            repository: talia_prims::js::trim(repository).to_owned(),
            number: input["number"].as_u64().unwrap_or_default(),
            merged_at,
        });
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

    async fn invalidate_status(&self, cwd: &str) {
        self.branches.forget(cwd);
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

    fn merges(&self) -> BoxStream<'static, PullRequestMerge> {
        received(self.merges.subscribe())
    }

    fn refreshes(&self) -> BoxStream<'static, ()> {
        received(self.refreshes.subscribe())
    }
}

/// What is sent from now on.
fn received<T: Clone + Send + 'static>(receiver: broadcast::Receiver<T>) -> BoxStream<'static, T> {
    stream::unfold(receiver, |mut receiver| async move {
        loop {
            match receiver.recv().await {
                Ok(found) => return Some((found, receiver)),
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    })
    .boxed()
}
