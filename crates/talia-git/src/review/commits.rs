//! The commits of the branch, and one of them as a comparison.

use std::path::Path;

use talia_contracts_rpc::{ReviewBranchCommitsResult, ReviewBranchCommitsResultCommitsItem};
use unicode_segmentation::UnicodeSegmentation;

use crate::core::Exec;
use crate::driver::GitDriver;
use crate::error::{Error, Result};

use super::commit_error;

const BRANCH_COMMIT_LIMIT: usize = 100;
const SUBJECT_LIMIT: usize = 300;
const BRANCH_COMMIT_MAX_OUTPUT_BYTES: usize = 128 * 1024;

/// Cut between grapheme clusters, so a flag or a joined emoji stays whole.
pub(crate) fn truncate_subject(subject: &str) -> String {
    if talia_prims::js::utf16_len(subject) <= SUBJECT_LIMIT {
        return subject.to_owned();
    }
    let mut kept = String::new();
    let mut length = 0;
    for segment in subject.graphemes(true) {
        let size = talia_prims::js::utf16_len(segment);
        if length + size > SUBJECT_LIMIT {
            break;
        }
        length += size;
        kept.push_str(segment);
    }
    kept
}

fn is_object_id(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A commit and what it is compared with: its first parent, or nothing.
#[derive(Debug)]
pub(crate) struct ReviewCommit {
    pub sha: String,
    pub parent: String,
}

impl GitDriver {
    pub(crate) async fn review_commit(&self, cwd: &Path, sha: &str) -> Result<ReviewCommit> {
        let gone = || {
            Error::from(commit_error(
                cwd,
                "Selected commit is invalid or no longer available.",
            ))
        };
        if !is_object_id(sha) {
            return Err(gone());
        }
        let exec = Exec::new(
            "GitVcsDriver.reviewCommit.parents",
            cwd,
            ["cat-file", "commit", sha],
        )
        .var("GIT_NO_LAZY_FETCH", "1")
        .allow_failure();
        let object = self.run_git(exec).await?;
        if object.exit_code != 0 {
            return Err(gone());
        }
        // The raw object keeps the parents a shallow clone grafts away, so a
        // boundary is not taken for a root.
        let parent = object
            .stdout
            .split('\n')
            .nth(1)
            .and_then(|line| line.strip_prefix("parent "))
            .map(str::to_owned);
        if let Some(parent) = &parent {
            let spec = format!("{parent}^{{commit}}");
            let exec = Exec::new(
                "GitVcsDriver.reviewCommit.parent",
                cwd,
                ["cat-file", "-e", &spec],
            )
            .var("GIT_NO_LAZY_FETCH", "1")
            .allow_failure();
            if self.run_git(exec).await?.exit_code != 0 {
                return Err(commit_error(
                    cwd,
                    "Selected commit's parent is not available locally.",
                )
                .into());
            }
        }
        Ok(ReviewCommit {
            sha: sha.to_lowercase(),
            parent: match parent {
                Some(parent) => parent,
                None => self.review_empty_tree(cwd).await?,
            },
        })
    }

    pub(crate) async fn review_commit_subject(&self, cwd: &Path, sha: &str) -> Result<String> {
        let exec = Exec::new(
            "GitVcsDriver.readReviewCommitMessage",
            cwd,
            [
                "show",
                "-s",
                "--no-notes",
                "--no-show-signature",
                "--encoding=UTF-8",
                "--format=%s",
                sha,
            ],
        )
        .max_output(8_192)
        .truncate();
        let ran = self.run_git(exec).await?;
        let line = ran.stdout.split('\n').next().unwrap_or_default();
        Ok(truncate_subject(line))
    }

    /// The commits of the current branch since it left its base, newest first.
    pub async fn review_branch_commits(
        &self,
        cwd: &Path,
        base_ref: Option<&str>,
    ) -> Result<ReviewBranchCommitsResult> {
        let empty = ReviewBranchCommitsResult {
            commits: Vec::new(),
            truncated: false,
        };
        let Some(repository) = self.review_repository(cwd, true).await? else {
            return Ok(empty);
        };
        let cwd = repository.worktree_root.as_path();
        let exec = Exec::new(
            "GitVcsDriver.getReviewBranchCommits.head",
            cwd,
            ["rev-parse", "--verify", "--quiet", "HEAD"],
        )
        .allow_failure();
        let head = self.run_git(exec).await?;
        if head.exit_code != 0 {
            if head.exit_code == 1 && talia_prims::js::trim(&head.stderr).is_empty() {
                return Ok(empty);
            }
            return Err(commit_error(cwd, "Could not resolve the current branch commit.").into());
        }
        let against = self
            .review_merge_base(cwd, repository.current_branch.as_deref(), base_ref)
            .await?;
        let range = format!("{}..HEAD", against.merge_base);
        let count = format!("--max-count={}", BRANCH_COMMIT_LIMIT + 1);
        let exec = Exec::new(
            "GitVcsDriver.getReviewBranchCommits",
            cwd,
            [
                "log",
                "-z",
                "--no-notes",
                "--no-show-signature",
                "--encoding=UTF-8",
                "--format=%H%x00%s%x00%cI",
                &count,
                &range,
            ],
        )
        .max_output(BRANCH_COMMIT_MAX_OUTPUT_BYTES)
        .truncate();
        let ran = self.run_git(exec).await?;
        let unreadable =
            || Error::from(commit_error(cwd, "Could not read branch commit metadata."));
        if !ran.stdout_truncated && !ran.stdout.is_empty() && !ran.stdout.ends_with('\0') {
            return Err(unreadable());
        }
        let fields: Vec<&str> = ran.stdout.split('\0').collect();
        let complete = fields.len() - 1;
        let mut commits = Vec::new();
        let mut index = 0;
        while index + 2 < complete && commits.len() <= BRANCH_COMMIT_LIMIT {
            let [sha, subject, committed_at] =
                [fields[index], fields[index + 1], fields[index + 2]];
            if !is_object_id(sha) || committed_at.is_empty() {
                return Err(unreadable());
            }
            commits.push(ReviewBranchCommitsResultCommitsItem {
                sha: sha.to_owned(),
                subject: truncate_subject(subject),
                committed_at: committed_at.to_owned(),
            });
            index += 3;
        }
        if ran.stdout_truncated && commits.is_empty() {
            return Err(
                commit_error(cwd, "Branch commit metadata exceeds the response limit.").into(),
            );
        }
        let truncated = ran.stdout_truncated || commits.len() > BRANCH_COMMIT_LIMIT;
        commits.truncate(BRANCH_COMMIT_LIMIT);
        Ok(ReviewBranchCommitsResult { commits, truncated })
    }
}
