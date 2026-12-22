//! `review.*`, as `review/ReviewService.ts` answers it.

use std::io;
use std::path::{Path, PathBuf};

use talia_app::RpcError;
use talia_contracts_rpc::{
    ReviewBranchCommitsInput, ReviewBranchCommitsResult, ReviewDiffFileContentsInput,
    ReviewDiffPreviewInput, ReviewDiffPreviewResult, VcsDriverKind,
};
use talia_git::{GitDriver, resolve_path};

use crate::errors;
use crate::feature::Services;

async fn canonical(path: &Path) -> Result<PathBuf, RpcError> {
    match tokio::fs::canonicalize(path).await {
        Ok(real) => Ok(real),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(path.to_owned()),
        Err(error) => Err(errors::unresolved(path, &error)),
    }
}

/// The request's own view of the services: its git commands stop when the
/// client leaves.
pub(crate) struct Review<'a> {
    pub services: &'a Services,
    pub git: GitDriver,
}

impl Review<'_> {
    async fn assert_bound(
        &self,
        operation: &str,
        subject: &str,
        cwd: &str,
    ) -> Result<(), RpcError> {
        let own = &self.services.cwd;
        let candidate = canonical(&resolve_path(own, cwd)).await?;
        let root = canonical(&resolve_path(own, "")).await?;
        if candidate.starts_with(root) || self.services.workspaces.contains(&candidate).await {
            return Ok(());
        }
        let detail =
            format!("Review {subject} cwd must stay within the configured workspace root.");
        Err(errors::detection(operation, cwd, detail, None))
    }

    async fn has_repository(&self, cwd: &str) -> Result<bool, RpcError> {
        let detected = self.git.detect_repository(Path::new(cwd)).await;
        Ok(detected.map_err(errors::git)?.is_some())
    }

    pub async fn branch_commits(
        &self,
        input: ReviewBranchCommitsInput,
    ) -> Result<ReviewBranchCommitsResult, RpcError> {
        let cwd = input.cwd.as_str();
        self.assert_bound("ReviewService.getBranchCommits", "commit list", cwd)
            .await?;
        if !self.has_repository(cwd).await? {
            return Ok(ReviewBranchCommitsResult {
                commits: Vec::new(),
                truncated: false,
            });
        }
        let base = input.base_ref.as_ref().and_then(Option::as_ref);
        self.git
            .review_branch_commits(Path::new(cwd), base.map(|name| name.as_str()))
            .await
            .map_err(errors::git)
    }

    pub async fn diff_preview(
        &self,
        input: ReviewDiffPreviewInput,
    ) -> Result<ReviewDiffPreviewResult, RpcError> {
        let cwd = input.cwd.as_str();
        self.assert_bound("ReviewService.getDiffPreview", "diff preview", cwd)
            .await?;
        if !self.has_repository(cwd).await? {
            return Ok(ReviewDiffPreviewResult {
                cwd: input.cwd.clone(),
                generated_at: self.services.now(),
                sources: Vec::new(),
                incomplete: None,
                completion_token: None,
                completion_mode: None,
            });
        }
        self.git
            .review_diff_preview(&input)
            .await
            .map_err(errors::git)
    }

    pub async fn diff_file_contents(
        &self,
        input: ReviewDiffFileContentsInput,
    ) -> Result<talia_contracts_rpc::ReviewDiffFileContentsResult, RpcError> {
        let cwd = input.cwd.as_str();
        self.assert_bound(
            "ReviewService.getDiffFileContents",
            "diff file contents",
            cwd,
        )
        .await?;
        if !self.has_repository(cwd).await? {
            return Err(errors::unsupported(
                "ReviewService.getDiffFileContents",
                VcsDriverKind::Unknown,
                "Unchanged diff expansion currently requires a Git repository.",
            ));
        }
        let internal = self.services.internal().await;
        self.git
            .review_diff_file_contents(&input, &|path| internal.holds(path))
            .await
            .map_err(errors::git)
    }
}
