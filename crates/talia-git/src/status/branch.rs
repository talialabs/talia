//! What the whole branch changes, work tree included, against where it left its
//! base: the `+N −M` in the panel's header (`readBranchChangeTotals`).

use std::collections::HashMap;
use std::ffi::OsString;
use std::hash::Hash;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use talia_contracts_rpc::VcsStatusLocalResultBranchChanges;

use super::parse::{is_unborn_head, parse_numstat_records};
use crate::driver::GitDriver;
use crate::error::Result;
use crate::process::Env;
use crate::review::Untracked;
use crate::vcs::WORKSPACE_HARDENED_CONFIG;

const RETRY_MIN: Duration = Duration::from_secs(60);
const RETRY_MAX: Duration = Duration::from_secs(30 * 60);
const CAPACITY: usize = 2_048;
/// More roots, or longer ones, are not passed to git one by one.
const MAX_ROOTS: usize = 128;
const MAX_ROOTS_LENGTH: usize = 8_000;

/// A read that failed and is not tried again for a while.
#[derive(Debug)]
struct Failure<K> {
    /// What it was tried on.
    of: K,
    count: u32,
    retry_at: Duration,
}

/// The totals that could not be read, by the top of the work tree.
#[derive(Debug, Default)]
pub(crate) struct Failures {
    /// Untracked roots that could not be counted. It stands while every one of
    /// them is still untracked.
    untracked: Mutex<HashMap<PathBuf, Failure<Vec<String>>>>,
    /// A `HEAD` and merge base git could not compare.
    diff: Mutex<HashMap<PathBuf, Failure<String>>>,
}

fn includes(roots: &[String], wanted: &[String]) -> bool {
    wanted.iter().all(|root| roots.contains(root))
}

/// Twice as long as the time before.
fn retry_after(count: u32) -> Duration {
    let doubled = RETRY_MIN.saturating_mul(2_u32.saturating_pow(count.saturating_sub(1)));
    doubled.min(RETRY_MAX)
}

fn remember<K: Eq + Hash, T>(map: &mut HashMap<K, T>, key: K, value: T) {
    if map.len() >= CAPACITY && !map.contains_key(&key) {
        map.clear();
    }
    map.insert(key, value);
}

/// What `git status` saw of the work tree.
pub(super) struct Seen<'a> {
    /// The untracked files and folders, from the top.
    pub untracked: &'a [String],
    pub head: Option<&'a str>,
    /// Of the work tree against `HEAD`, when status counted the same.
    pub totals: Option<(u64, u64)>,
    /// Points git-lfs at storage that goes with the read.
    pub lfs: &'a Env,
}

impl GitDriver {
    /// `None` when it cannot be read; the header then shows nothing.
    pub(super) async fn branch_change_totals(
        &self,
        top: &Path,
        branch: Option<&str>,
        seen: Seen<'_>,
    ) -> Result<Option<VcsStatusLocalResultBranchChanges>> {
        let now = self.clock.monotonic();
        {
            let mut failures = lock(&self.status.failures.untracked);
            // Kept when roots are only added; a removed one may now count.
            if failures
                .get(top)
                .is_some_and(|failed| !includes(seen.untracked, &failed.of))
            {
                failures.remove(top);
            }
            if failures
                .get(top)
                .is_some_and(|failed| now < failed.retry_at)
            {
                return Ok(None);
            }
        }
        match self.read_branch_change_totals(top, branch, seen).await {
            Err(error) if error.is_cancelled() => Err(error),
            Err(error) => {
                tracing::debug!(%error, "could not read the totals of a branch");
                Ok(None)
            }
            Ok(totals) => Ok(totals),
        }
    }

    async fn read_branch_change_totals(
        &self,
        top: &Path,
        branch: Option<&str>,
        seen: Seen<'_>,
    ) -> Result<Option<VcsStatusLocalResultBranchChanges>> {
        let mut against = self.review_merge_base(top, branch, None).await?;
        // A rename after `git status` read `HEAD` moves the base's config
        // away, so the base was guessed.
        if let Some(branch) = branch
            && !self.branch_exists(top, branch).await?
        {
            against.base_ref = None;
            "HEAD".clone_into(&mut against.merge_base);
        }
        let changes = |insertions, deletions| {
            let base = against.base_ref.clone();
            VcsStatusLocalResultBranchChanges {
                base_ref: base.and_then(|base| base.try_into().ok()),
                insertions,
                deletions,
            }
        };
        // Untracked files need an index of our own. Without any, the same base
        // gives the totals status counted.
        if let Some((insertions, deletions)) = seen.totals
            && seen.untracked.is_empty()
            && (against.merge_base == "HEAD" || Some(against.merge_base.as_str()) == seen.head)
        {
            return Ok(Some(changes(insertions, deletions)));
        }
        let compared = seen
            .head
            .map(|head| format!("{head}\0{}", against.merge_base));
        let previous = {
            let failures = lock(&self.status.failures.diff);
            let same = failures
                .get(top)
                .filter(|failed| Some(&failed.of) == compared.as_ref());
            if same.is_some_and(|failed| self.clock.monotonic() < failed.retry_at) {
                return Ok(None);
            }
            same.map_or(0, |failed| failed.count)
        };
        let length: usize = seen.untracked.iter().map(|root| root.len() + 16).sum();
        let pathspecs: Vec<String> =
            if seen.untracked.len() <= MAX_ROOTS && length < MAX_ROOTS_LENGTH {
                let roots = seen.untracked.iter();
                roots.map(|root| format!(":(top,literal){root}")).collect()
            } else {
                Vec::new()
            };
        // Status lists every untracked file, so no roots means there are none.
        let index = if seen.untracked.is_empty() {
            None
        } else {
            let prepared = self
                .untracked_review_index(top, &pathspecs, None, &WORKSPACE_HARDENED_CONFIG)
                .await?;
            match prepared {
                Untracked::Ready {
                    index,
                    omitted: false,
                } => index,
                // Too many or too large to count.
                Untracked::Ready { .. } | Untracked::Unavailable(_) => {
                    let mut failures = lock(&self.status.failures.untracked);
                    let count = 1 + failures.get(top).map_or(0, |failed| failed.count);
                    let failed = Failure {
                        of: seen.untracked.to_vec(),
                        count,
                        retry_at: self.clock.monotonic() + retry_after(count),
                    };
                    remember(&mut failures, top.to_owned(), failed);
                    return Ok(None);
                }
            }
        };
        lock(&self.status.failures.untracked).remove(top);
        let mut env = seen.lfs.clone();
        env.extend(index.as_ref().map_or_else(Env::new, |index| index.env()));
        let hardened = WORKSPACE_HARDENED_CONFIG.map(OsString::from);
        let mut ran = self
            .numstat(top, &against.merge_base, &env, &hardened)
            .await?;
        if ran.exit_code != 0 && against.merge_base == "HEAD" && is_unborn_head(&ran.stderr) {
            let empty = self.empty_tree(top).await?;
            ran = self.numstat(top, &empty, &env, &hardened).await?;
        }
        if ran.exit_code != 0 {
            if let Some(compared) = compared {
                let count = previous + 1;
                let failed = Failure {
                    of: compared,
                    count,
                    retry_at: self.clock.monotonic() + retry_after(count),
                };
                let mut failures = lock(&self.status.failures.diff);
                remember(&mut failures, top.to_owned(), failed);
            }
            return Ok(None);
        }
        lock(&self.status.failures.diff).remove(top);
        let files = parse_numstat_records(&ran.stdout).files;
        Ok(Some(changes(
            files.iter().map(|file| file.additions).sum(),
            files.iter().map(|file| file.deletions).sum(),
        )))
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_is_tried_again_later_and_later() {
        assert_eq!(retry_after(1), Duration::from_secs(60));
        assert_eq!(retry_after(2), Duration::from_secs(120));
        assert_eq!(retry_after(40), RETRY_MAX);
    }
}
