//! What the diff panel reads: the uncommitted changes, the branch against its
//! base and one commit (`getReviewDiffPreview`, `getReviewBranchCommits` and
//! `getReviewDiffFileContents` of `vcs/GitVcsDriverCore.ts`).
//!
//! Untracked files are shown by adding them with intent to add to an index of
//! our own; the user's index is only ever read. Upstream also keeps a copy of
//! that index with refreshed stats between reads, which saves time and nothing
//! else; it is not done here.

mod base;
mod commits;
mod contents;
mod fingerprint;
mod preview;
mod untracked;

pub(crate) use untracked::{Untracked, copy_index};

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

use talia_contracts::{DateTimeUtc, Number};
use talia_contracts_rpc::{ReviewDiffChangeType, ReviewDiffFileStat};

use crate::driver::GitDriver;
use crate::error::GitCommandError;

const METADATA_MAX_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
const FILE_MAX_OUTPUT_BYTES: usize = 1024 * 1024;
const TRACKED_CAPACITY: usize = 16;
const TRACKED_TTL_MS: i64 = 30_000;

/// One side of a comparison: the patch and, when they were counted, the files.
#[derive(Clone, Debug, Default)]
pub(crate) struct TrackedDiff {
    pub stdout: String,
    pub truncated: bool,
    pub files: Option<Vec<ReviewDiffFileStat>>,
}

/// A `trackedOnly` read, kept under its token so the complete read that follows
/// it only adds the untracked files.
#[derive(Debug)]
pub(crate) struct Kept {
    pub key: String,
    pub expires_at: i64,
    pub worktree_root: std::path::PathBuf,
    pub current_branch: Option<String>,
    pub against_base_ref: Option<String>,
    pub against_merge_base: Option<String>,
    pub dirty: TrackedDiff,
    pub base: TrackedDiff,
}

/// Shared by the clones of a driver. Oldest first.
#[derive(Debug, Default)]
pub(crate) struct ReviewState(Mutex<VecDeque<(String, Kept)>>);

impl ReviewState {
    fn keep(&self, token: String, kept: Kept) {
        let mut entries = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        entries.push_back((token, kept));
        while entries.len() > TRACKED_CAPACITY {
            entries.pop_front();
        }
    }

    /// Taken once, so a later complete read reads afresh.
    fn take(&self, token: &str) -> Option<Kept> {
        let mut entries = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let at = entries.iter().position(|(kept, _)| kept == token)?;
        entries.remove(at).map(|(_, kept)| kept)
    }
}

pub(crate) fn number(value: u64) -> Number {
    #[allow(
        clippy::cast_precision_loss,
        reason = "line counts fit a double exactly"
    )]
    Number::new(value as f64)
}

/// `rawChangeType`.
pub(crate) fn change_type(status: &str) -> ReviewDiffChangeType {
    match status.chars().next() {
        Some('A') => ReviewDiffChangeType::New,
        Some('D') => ReviewDiffChangeType::Deleted,
        Some('R') if status == "R100" => ReviewDiffChangeType::RenamePure,
        Some('R') => ReviewDiffChangeType::RenameChanged,
        _ => ReviewDiffChangeType::Change,
    }
}

impl GitDriver {
    pub(crate) fn now(&self) -> DateTimeUtc {
        DateTimeUtc::from_epoch_millis(self.clock.now_millis()).unwrap_or_default()
    }
}

fn commit_error(cwd: &std::path::Path, detail: &str) -> GitCommandError {
    GitCommandError::new("GitVcsDriver.reviewCommit", "git cat-file", cwd, detail)
}
