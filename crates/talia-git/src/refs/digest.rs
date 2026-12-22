//! A cheap fingerprint of the refs, so a client knows when to reload the branch
//! list (`readRefSnapshot`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::Duration;

use regex::Regex;
use sha2::{Digest, Sha256};

use crate::checkpoints::CHECKPOINT_REFS_PREFIX;
use crate::core::Exec;
use crate::driver::GitDriver;
use crate::error::Result;

const SNAPSHOT_MAX_BYTES: usize = 16 * 1024 * 1024;
const WORKTREES_WAIT: Duration = Duration::from_secs(5);
const DIGEST_CAPACITY: usize = 2_048;

/// By folder: the repository and the digest last read there; `None` once a
/// listing has failed, which makes the next snapshot unknown.
#[derive(Debug, Default)]
pub(crate) struct Digests(Mutex<HashMap<PathBuf, (PathBuf, Option<String>)>>);

impl Digests {
    fn with<T>(
        &self,
        act: impl FnOnce(&mut HashMap<PathBuf, (PathBuf, Option<String>)>) -> T,
    ) -> T {
        act(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub fn fail(&self, common_dir: &Path) {
        self.with(|digests| {
            for (common, digest) in digests.values_mut() {
                if common == common_dir {
                    *digest = None;
                }
            }
        });
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256(text: &str) -> String {
    hex(&Sha256::digest(text.as_bytes()))
}

/// The `refsDigest` of a status answer.
#[must_use]
pub fn refs_digest(snapshot: &str) -> String {
    let mut digest = sha256(snapshot);
    digest.truncate(32);
    digest
}

/// Git can skip refs, warn and still exit zero. Trace output shares stderr.
fn is_trace_line(line: &str) -> bool {
    #[allow(clippy::unwrap_used, reason = "the pattern is a constant")]
    static PERF: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\d{2}:\d{2}:\d{2}\.\d+\s+\S+:\d+\s+").unwrap());
    if line.is_empty() || PERF.is_match(line) {
        return true;
    }
    line.starts_with('{')
        && serde_json::from_str::<serde_json::Value>(line)
            .is_ok_and(|record| record["event"].is_string() && record["sid"].is_string())
}

fn without_checkpoints(refs: &str) -> String {
    let private = format!("{CHECKPOINT_REFS_PREFIX}/");
    refs.split_inclusive('\n')
        .filter(|line| {
            line.split_once(' ')
                .is_none_or(|(_, name)| !name.starts_with(&private))
        })
        .collect()
}

impl GitDriver {
    async fn read_picker_refs(&self, cwd: &Path) -> Result<Option<String>> {
        const OPERATION: &str = "GitVcsDriver.readBranchPickerRefs";
        // show-ref checks that every object exists, even for the private
        // checkpoints dropped here. Git 2.45 can list them without.
        let root_refs = self.git_at_least(cwd, 45).await?;
        let exclude = format!("--exclude={CHECKPOINT_REFS_PREFIX}/**");
        let args: Vec<&str> = if root_refs {
            vec![
                "for-each-ref",
                "--include-root-refs",
                "--format=%(objectname) %(refname)",
                &exclude,
                "HEAD",
                "refs/",
            ]
        } else {
            vec!["show-ref", "--head"]
        };
        let exec = Exec::new(OPERATION, cwd, args)
            .allow_failure()
            .max_output(SNAPSHOT_MAX_BYTES)
            .var("GIT_TRACE_BARE", "0")
            .var("GIT_TRACE2_BRIEF", "0")
            .var("GIT_TRACE2_PERF_BRIEF", "0");
        let ran = self.run_git(exec).await?;
        if ran.exit_code != 0 || ran.stdout.is_empty() || !ran.stderr.lines().all(is_trace_line) {
            return Ok(None);
        }
        let exec = Exec::new(OPERATION, cwd, ["symbolic-ref", "--quiet", "HEAD"]).allow_failure();
        let head = self.run_git(exec).await?;
        // Exit 1 is a detached HEAD.
        if head.exit_code != 0 && head.exit_code != 1 {
            return Ok(None);
        }
        let Some(common) = self.common_dir(cwd).await? else {
            return Ok(None);
        };
        // Deepening a shallow clone changes ancestry without moving refs.
        let shallow = match tokio::fs::read(common.join("shallow")).await {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(_) => return Ok(None),
        };
        let refs = if root_refs {
            ran.stdout
        } else {
            without_checkpoints(&ran.stdout)
        };
        Ok(Some(format!("{refs}\0{}\0{shallow}", head.stdout)))
    }

    pub(crate) async fn picker_refs(&self, cwd: &Path) -> Result<Option<String>> {
        crate::status::or_default(self.read_picker_refs(cwd).await)
    }

    /// The refs as they are before a full status refresh, to pass to
    /// [`Self::ref_snapshot`] afterwards. `None` when they cannot be read, and
    /// then the list is read again.
    pub async fn status_refresh_refs(&self, cwd: &Path) -> Result<Option<String>> {
        let refs = self.picker_refs(cwd).await?;
        if refs.is_none() {
            let digests = &self.branch_list.digests;
            digests.with(|digests| {
                if digests.get(cwd).is_none_or(|(_, last)| last.is_some()) {
                    digests.remove(cwd);
                }
            });
            if let Some(common) = crate::status::or_default(self.common_dir(cwd).await)? {
                self.refs_changed(&common);
            }
        }
        Ok(refs)
    }

    /// The refs and worktrees as one string, or `None` when unknown. A change
    /// from the last one read in `cwd` also drops the cached branch list.
    pub async fn ref_snapshot(&self, cwd: &Path, refs: Option<String>) -> Result<Option<String>> {
        let Some(common) = crate::status::or_default(self.common_dir(cwd).await)? else {
            return Ok(None);
        };
        let refs = match refs {
            Some(refs) => Some(refs),
            None => self.picker_refs(cwd).await?,
        };
        let worktrees = match &refs {
            None => None,
            Some(_) => tokio::select! {
                found = self.worktree_branches(&common) => crate::status::or_default(found)?,
                () = self.clock.sleep(WORKTREES_WAIT) => None,
            },
        };
        let snapshot = refs
            .zip(worktrees)
            .map(|(refs, worktrees)| format!("{refs}\0{}", worktrees.stamp));
        let digest = snapshot.as_deref().map(sha256);
        let previous = self.branch_list.digests.with(|digests| {
            let previous = digests.get(cwd).map(|(_, digest)| digest.clone());
            if digest.is_none() || previous.as_ref() != Some(&digest) {
                digests.remove(cwd);
                if digest.is_some() {
                    if digests.len() >= DIGEST_CAPACITY {
                        digests.clear();
                    }
                    digests.insert(cwd.to_owned(), (common.clone(), digest.clone()));
                }
                // A list read before the change must not answer the reload.
                self.refs_changed(&common);
            }
            previous
        });
        Ok(if previous == Some(None) {
            None
        } else {
            snapshot
        })
    }
}
