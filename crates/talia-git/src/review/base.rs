//! What the branch is compared with, and the repository a read is about
//! (`resolveReviewRepository`, `resolveReviewMergeBase`).

use std::path::{Path, PathBuf};

use crate::core::Exec;
use crate::driver::GitDriver;
use crate::error::{Error, GitCommandError, Result};
use crate::status::{is_missing_folder, or_default};
use crate::text::ascii_trim;

/// The base of a comparison. Without one the work tree is compared with `HEAD`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Against {
    pub base_ref: Option<String>,
    pub merge_base: String,
}

impl Against {
    fn head() -> Self {
        Self {
            base_ref: None,
            merge_base: "HEAD".to_owned(),
        }
    }
}

#[derive(Debug)]
pub(crate) struct ReviewRepository {
    pub worktree_root: PathBuf,
    pub current_branch: Option<String>,
}

impl GitDriver {
    /// `None` without a work tree: a missing folder, no repository, or a bare
    /// one.
    pub(crate) async fn review_repository(
        &self,
        cwd: &Path,
        needs_current_branch: bool,
    ) -> Result<Option<ReviewRepository>> {
        let paths = match self.repository_paths(cwd).await {
            Err(error) if !error.is_cancelled() && is_missing_folder(cwd).await => return Ok(None),
            paths => paths?,
        };
        let Some(worktree_root) = paths.and_then(|paths| paths.worktree_root) else {
            return Ok(None);
        };
        let current_branch = if needs_current_branch {
            self.head_branch(cwd).await?
        } else {
            None
        };
        Ok(Some(ReviewRepository {
            worktree_root,
            current_branch,
        }))
    }

    async fn has_head(&self, cwd: &Path) -> Result<bool> {
        let exec = Exec::new(
            "GitVcsDriver.resolveReviewMergeBase.head",
            cwd,
            ["rev-parse", "--verify", "--quiet", "HEAD"],
        )
        .allow_failure();
        Ok(self.run_git(exec).await?.exit_code == 0)
    }

    pub(crate) async fn review_merge_base(
        &self,
        cwd: &Path,
        branch: Option<&str>,
        explicit: Option<&str>,
    ) -> Result<Against> {
        let base = match explicit {
            Some(explicit) => match self.comparison_base(cwd, explicit).await? {
                Some(base) => Some((base.base_ref, base.comparison_ref)),
                None => {
                    let comparison = if !explicit.starts_with("refs/")
                        && self.branch_exists(cwd, explicit).await?
                    {
                        format!("refs/heads/{explicit}")
                    } else {
                        explicit.to_owned()
                    };
                    Some((explicit.to_owned(), comparison))
                }
            },
            None => match branch {
                Some(branch) => or_default(self.base_of_branch(cwd, branch, true).await)?
                    .map(|base| (base.base_ref, base.comparison_ref)),
                None => None,
            },
        };
        let Some((base_ref, comparison_ref)) = base else {
            return Ok(Against::head());
        };
        const OPERATION: &str = "GitVcsDriver.resolveReviewMergeBase";
        let args = ["merge-base", "--end-of-options", &comparison_ref, "HEAD"];
        let ran = self
            .run_git(Exec::new(OPERATION, cwd, args).allow_failure())
            .await?;
        let merge_base = talia_prims::js::trim(&ran.stdout).to_owned();
        if ran.exit_code == 0 && !merge_base.is_empty() {
            return Ok(Against {
                base_ref: Some(base_ref),
                merge_base,
            });
        }
        if explicit.is_none() && !self.has_head(cwd).await? {
            return Ok(Against::head());
        }
        Err(Error::from(GitCommandError {
            argument_count: Some(args.len()),
            exit_code: Some(ran.exit_code),
            ..GitCommandError::new(
                OPERATION,
                "git",
                cwd,
                format!("Could not find a common commit between '{base_ref}' and HEAD."),
            )
        }))
    }

    /// The tree of nothing, which a repository without commits compares with.
    pub(crate) async fn review_empty_tree(&self, cwd: &Path) -> Result<String> {
        Ok(ascii_trim(&self.empty_tree(cwd).await?).to_owned())
    }
}
