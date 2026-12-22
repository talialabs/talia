//! The git commands as the server's features use them: each first finds the
//! repository, and says in upstream's words when there is none
//! (`GitWorkflowService.ts`, and the status reads of `GitManager.ts`).

use std::path::Path;

use talia_app::Want;
use talia_contracts_rpc::{
    GitRefName, VcsListRefsInput, VcsListRefsResult, VcsStatusLocalResult,
    VcsStatusLocalResultWorkingTree, VcsStatusRemoteResult, VcsStatusRemoteResultPr,
};
use talia_git::{
    GitDriver, LocalStatusOptions, RemoteStatusDetails, RemoteStatusOptions, Repository, StatusPoll,
};
use talia_kernel::{BranchHead, BranchPullRequest, BranchPullRequests};

use crate::error::{Result, VcsError};
use crate::provider::recognize_remote;

/// How far the branch is from its upstream.
pub(crate) struct Divergence {
    pub ref_name: String,
    pub ahead_count: u64,
    pub behind_count: u64,
}

fn no_repository_status() -> VcsStatusLocalResult {
    VcsStatusLocalResult {
        is_repo: false,
        source_control_provider: None,
        has_primary_remote: false,
        is_default_ref: false,
        ref_name: None,
        head_sha: None,
        has_working_tree_changes: false,
        working_tree: VcsStatusLocalResultWorkingTree {
            root_path: None,
            files: Vec::new(),
            files_omitted: None,
            file_count: None,
            files_digest: None,
            insertions: 0,
            deletions: 0,
        },
        branch_changes: None,
    }
}

#[derive(Clone)]
pub struct Workflow {
    pub git: GitDriver,
    /// Without it no status names a pull request.
    pull_requests: Want<dyn BranchPullRequests>,
}

/// The status' `pr`, from the branch of `details`.
async fn pull_request_of(
    lookup: &dyn BranchPullRequests,
    cwd: &str,
    details: &RemoteStatusDetails,
    refresh_missing: bool,
) -> BranchPullRequest {
    let Some(branch) = details.branch.as_deref() else {
        return BranchPullRequest::default();
    };
    if !details.is_repo || !details.has_primary_remote {
        return BranchPullRequest::default();
    }
    let head = BranchHead {
        cwd,
        branch,
        upstream_ref: details.upstream_ref.as_deref(),
        default_branch: details.default_branch.as_deref(),
        is_default_branch: details.is_default_branch,
    };
    lookup.branch_pull_request(head, refresh_missing).await
}

fn status_pr(found: Option<serde_json::Value>) -> Option<VcsStatusRemoteResultPr> {
    found.and_then(|pr| serde_json::from_value(pr).ok())
}

impl Workflow {
    pub fn new(git: GitDriver) -> Self {
        Self {
            git,
            pull_requests: Want::absent(),
        }
    }

    #[must_use]
    pub fn with_pull_requests(mut self, pull_requests: Want<dyn BranchPullRequests>) -> Self {
        self.pull_requests = pull_requests;
        self
    }

    /// Drops what is remembered about the folder's pull request.
    pub(crate) fn forget_pull_request(&self, cwd: &str) {
        if let Some(lookup) = self.pull_requests.get() {
            lookup.forget(cwd);
        }
    }

    /// Whether the branch's pull request was merged, and if so, with exactly the
    /// commit that is checked out. An error when the forge could not be asked,
    /// whatever was seen before.
    pub(crate) async fn merged_pull_request(
        &self,
        cwd: &str,
        details: &RemoteStatusDetails,
    ) -> std::result::Result<Option<bool>, &'static str> {
        let Some(lookup) = self.pull_requests.get() else {
            return Ok(None);
        };
        let found = pull_request_of(lookup.as_ref(), cwd, details, true).await;
        if found.failed {
            return Err("the pull request of the branch could not be read");
        }
        let state = found.pr.as_ref().map(|pr| &pr["state"]);
        let merged = found.shipped || state.is_some_and(|state| state == "merged");
        Ok(merged.then_some(found.shipped))
    }

    /// The pull request as it is now, asking again if there was none: a run may
    /// just have opened it. `None` when nothing looks pull requests up.
    pub(crate) async fn pull_request_after_run(
        &self,
        cwd: &str,
    ) -> Result<Option<Option<VcsStatusRemoteResultPr>>> {
        let Some(lookup) = self.pull_requests.get() else {
            return Ok(None);
        };
        let options = RemoteStatusOptions {
            refresh_upstream: false,
            ..RemoteStatusOptions::default()
        };
        let details = self
            .git
            .status_details_remote(Path::new(cwd), options)
            .await?;
        let found = pull_request_of(lookup.as_ref(), cwd, &details, true).await;
        Ok(Some(status_pr(found.pr)))
    }

    pub(crate) async fn is_repository(&self, operation: &str, cwd: &str) -> Result<bool> {
        match self.git.detect_repository(Path::new(cwd)).await {
            Ok(found) => Ok(found.is_some()),
            Err(error) => Err(VcsError::status_detection(operation, cwd, &error)),
        }
    }

    /// The repository of `cwd`, for a command that cannot do without.
    pub async fn repository(&self, operation: &str, cwd: &str) -> Result<Repository> {
        match self.git.detect_repository(Path::new(cwd)).await {
            Ok(Some(repository)) => Ok(repository),
            Ok(None) => Err(VcsError::no_repository(operation, cwd, None)),
            Err(error) => Err(VcsError::no_repository(operation, cwd, Some(&error))),
        }
    }

    /// The top of the repository of `cwd` (`repositoryRoot`).
    pub(crate) async fn root(&self, cwd: &str) -> Option<String> {
        let found = self.git.detect_repository(Path::new(cwd)).await.ok()??;
        Some(found.root_path.to_string_lossy().into_owned())
    }

    pub(crate) async fn local_status(
        &self,
        cwd: &str,
        include_branch_changes: bool,
    ) -> Result<VcsStatusLocalResult> {
        if !self
            .is_repository("GitWorkflowService.localStatus", cwd)
            .await?
        {
            return Ok(no_repository_status());
        }
        let options = LocalStatusOptions {
            include_divergence: false,
            include_branch_changes,
            ..LocalStatusOptions::default()
        };
        let folder = Path::new(cwd);
        let details = self.git.status_details_local(folder, options).await?;
        let provider = if details.has_origin_remote {
            let branch = details.branch.as_deref();
            let url = self.git.hosting_remote_url(folder, branch).await?;
            url.as_deref().and_then(recognize_remote)
        } else {
            None
        };
        Ok(VcsStatusLocalResult {
            is_repo: details.is_repo,
            source_control_provider: provider.map(Some),
            has_primary_remote: details.has_origin_remote,
            is_default_ref: details.is_default_branch,
            ref_name: details.branch.and_then(|name| GitRefName::new(name).ok()),
            head_sha: details
                .head_sha
                .and_then(|sha| sha.try_into().ok())
                .map(Some),
            has_working_tree_changes: details.has_working_tree_changes,
            working_tree: details.working_tree,
            branch_changes: details.branch_changes.map(Some),
        })
    }

    pub(crate) async fn current_branch(&self, cwd: &str) -> Result<Option<String>> {
        self.git
            .current_branch(Path::new(cwd))
            .await
            .map_err(|error| {
                VcsError::status_detection("GitWorkflowService.currentBranch", cwd, &error)
            })
    }

    pub(crate) async fn remote_status(
        &self,
        cwd: &str,
        refresh_upstream: bool,
        known: Option<RemoteStatusDetails>,
    ) -> Result<Option<VcsStatusRemoteResult>> {
        if !self
            .is_repository("GitWorkflowService.remoteStatus", cwd)
            .await?
        {
            return Ok(None);
        }
        let details = match known {
            Some(details) => details,
            None => {
                let options = RemoteStatusOptions {
                    refresh_upstream,
                    ..RemoteStatusOptions::default()
                };
                self.git
                    .status_details_remote(Path::new(cwd), options)
                    .await?
            }
        };
        if !details.is_repo {
            return Ok(None);
        }
        let found = match self.pull_requests.get() {
            Some(lookup) => pull_request_of(lookup.as_ref(), cwd, &details, false).await,
            None => BranchPullRequest::default(),
        };
        // Merged by squash or rebase, so only the fallback that counts against
        // the base still sees commits to ship.
        let ahead_count = match found.shipped && !details.has_upstream {
            true => 0,
            false => details.ahead_count,
        };
        let ahead_of_default = match found.shipped {
            true => 0,
            false => details.ahead_of_default_count,
        };
        Ok(Some(VcsStatusRemoteResult {
            has_upstream: details.has_upstream,
            ahead_count,
            behind_count: details.behind_count,
            ahead_of_default_count: Some(Some(ahead_of_default)),
            pr: status_pr(found.pr),
            refs_revision: None,
        }))
    }

    pub(crate) async fn upstream_divergence(&self, cwd: &str) -> Result<Option<Divergence>> {
        let options = RemoteStatusOptions {
            refresh_upstream: false,
            ..RemoteStatusOptions::default()
        };
        let details = self
            .git
            .status_details_remote(Path::new(cwd), options)
            .await?;
        Ok(details
            .branch
            .filter(|_| details.has_upstream)
            .map(|ref_name| Divergence {
                ref_name,
                ahead_count: details.ahead_count,
                behind_count: details.behind_count,
            }))
    }

    pub(crate) async fn status_poll(
        &self,
        cwd: &str,
        refresh_upstream: bool,
    ) -> Result<Option<StatusPoll>> {
        Ok(self
            .git
            .status_poll(Path::new(cwd), refresh_upstream)
            .await?)
    }

    pub async fn list_refs(&self, input: &VcsListRefsInput) -> Result<VcsListRefsResult> {
        const OPERATION: &str = "GitWorkflowService.listRefs";
        let cwd = input.cwd.as_str();
        let found = self.git.detect_repository(Path::new(cwd)).await;
        if found
            .map_err(|error| VcsError::command_detection(OPERATION, cwd, &error))?
            .is_some()
        {
            return Ok(self.git.list_refs(input).await?);
        }
        Ok(VcsListRefsResult {
            is_at_repository_root: None,
            refs: Vec::new(),
            is_repo: false,
            has_primary_remote: false,
            next_cursor: None,
            total_count: 0,
        })
    }

    /// Fast-forwards `expected` if it is still checked out, the default branch,
    /// clean and behind (`autoPullDefaultBranch`). `None` when it is not. The
    /// caller holds the checkout.
    pub(crate) async fn auto_pull(&self, cwd: &str, expected: &str) -> Result<AutoPull> {
        let options = LocalStatusOptions {
            include_numstat: false,
            ..LocalStatusOptions::default()
        };
        let local = self
            .git
            .status_details_local(Path::new(cwd), options)
            .await?;
        if !local.is_repo
            || local.branch.as_deref() != Some(expected)
            || !local.has_upstream
            || local.ahead_count > 0
            || local.behind_count == 0
        {
            return Ok(AutoPull::CheckoutChanged);
        }
        let cwd = Path::new(cwd);
        if !local.is_default_branch {
            return Ok(AutoPull::Refused("not on the default branch"));
        }
        if local.has_working_tree_changes {
            return Ok(AutoPull::Refused("changes in the working tree"));
        }
        if self.git.half_done(cwd).await? {
            return Ok(AutoPull::Refused("a merge or a rebase is not finished"));
        }
        if self.git.status_fetch_failed(cwd).await? {
            tracing::info!(cwd = %cwd.display(), "not pulled: the last fetch failed");
            return Ok(AutoPull::Refused("the last fetch failed"));
        }
        if let Err(error) = self.git.fast_forward_to_upstream(cwd).await {
            let after = self.git.status_details_local(cwd, options).await;
            if after.is_ok_and(|after| after.has_working_tree_changes) {
                tracing::warn!(
                    cwd = %cwd.display(),
                    "the checkout is not clean after a failed automatic pull"
                );
            }
            return Err(error.into());
        }
        Ok(AutoPull::Pulled)
    }
}

pub(crate) enum AutoPull {
    /// The status that asked for it is out of date.
    CheckoutChanged,
    /// Not now, for the reason given.
    Refused(&'static str),
    Pulled,
}
