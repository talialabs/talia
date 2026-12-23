//! The code hosts as the sync reads them.

use serde_json::Value;
use talia_contracts_rpc::PullRequestRef;

use crate::answers::About;
use crate::around::linked_stack;
use crate::github::GitHub;
use crate::list::Listing;
use crate::remote;
use crate::summary::{ReadFailure, Reason, Summaries};

/// Reads linked pull requests of every host this server reads.
pub(crate) struct ProjectReads<'a> {
    pub(crate) summaries: &'a Summaries,
    pub(crate) listing: &'a Listing,
    pub(crate) github: &'a GitHub,
}

/// The host says by its name that it is GitHub's; the others are asked for
/// among the projects.
fn is_github(reference: &Value) -> bool {
    let host = reference["host"].as_str().unwrap_or_default();
    host == "github.com" || remote::is_github_name(host)
}

fn decoded(reference: &Value) -> Result<PullRequestRef, ReadFailure> {
    serde_json::from_value(reference.clone()).map_err(|error| ReadFailure {
        reason: Reason::Failed,
        detail: error.to_string(),
        operation: "summary",
    })
}

impl Listing {
    /// A linked pull request as its host has it now, or `None` for one that is
    /// on none of GitLab, Forgejo, Bitbucket, Azure DevOps, GitCafe, TanStack
    /// Source and Cursor Origin.
    pub async fn linked_summary(&self, reference: &Value) -> Option<Result<Value, ReadFailure>> {
        let number = reference["number"].as_u64().unwrap_or_default();
        let (repository, read) = if let Some((glab, repository)) = self.on_gitlab(reference).await {
            let read = self.gitlab_summary(glab, &repository, number).await;
            (repository, read)
        } else if let Some((gt, repository)) = self.on_forgejo(reference).await {
            let read = self.forgejo_summary(gt, &repository, number).await;
            (repository, read)
        } else if let Some((api, repository)) = self.on_bitbucket(reference).await {
            let read = self.bitbucket_summary(api, &repository, number).await;
            (repository, read)
        } else if let Some((api, repository)) = self.on_gitcafe(reference).await {
            let read = self.gitcafe_summary(api, &repository, number).await;
            (repository, read)
        } else if let Some((api, repository)) = self.on_tanstack(reference).await {
            let read = self.tanstack_summary(api, &repository, number).await;
            (repository, read)
        } else if let Some((pages, repository)) = self.on_origin(reference).await {
            let read = self.origin_summary(pages, &repository, number).await;
            (repository, read)
        } else {
            let (pages, repository) = self.on_azure(reference).await?;
            let read = self.azure_summary(pages, &repository, number).await;
            (repository, read)
        };
        if let Ok(summary) = &read {
            self.readings.note(About::of(&repository, number), summary);
        }
        Some(read)
    }
}

impl ProjectReads<'_> {
    pub(crate) async fn summary(&self, reference: &Value) -> Result<Value, ReadFailure> {
        if !is_github(reference)
            && let Some(summary) = self.listing.linked_summary(reference).await
        {
            return summary;
        }
        self.summaries.linked(&decoded(reference)?).await
    }

    /// Of the linked pull requests only those of GitHub and of TanStack Source
    /// have stacks.
    pub(crate) async fn stack(&self, reference: &Value) -> Result<Value, ReadFailure> {
        if let Some((api, repository)) = self.listing.on_tanstack(reference).await {
            let number = reference["number"].as_u64().unwrap_or_default();
            let stack = self.listing.tanstack_stack(api, &repository, number).await;
            return stack.map_err(|error| ReadFailure::of_wire(&error));
        }
        if !self.batches(reference).await {
            return Ok(Value::Null);
        }
        let reference = decoded(reference)?;
        let repository = self.summaries.locate(&reference, true).await?;
        linked_stack(self.github, &repository, reference.number).await
    }

    /// Whether the host is GitHub, which answers many in one request.
    pub(crate) async fn batches(&self, reference: &Value) -> bool {
        is_github(reference)
            || (self.listing.on_gitlab(reference).await.is_none()
                && self.listing.on_forgejo(reference).await.is_none()
                && self.listing.on_bitbucket(reference).await.is_none()
                && self.listing.on_gitcafe(reference).await.is_none()
                && self.listing.on_tanstack(reference).await.is_none()
                && self.listing.on_origin(reference).await.is_none()
                && self.listing.on_azure(reference).await.is_none())
    }
}
