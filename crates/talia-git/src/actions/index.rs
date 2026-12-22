//! Keeping the user's index safe around a commit of the panel.
//!
//! `git commit` rolls its index back when it fails. Staging beforehand needs
//! the same, or a rejected commit replaces what the user had staged.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use tokio_util::sync::CancellationToken;

use crate::core::Exec;
use crate::driver::{GitDriver, resolve_path, strip_newline};
use crate::error::{Error, GitCommandError, Result};
use crate::process::Env;
use crate::review::copy_index;
use crate::text::ascii_trim;

use super::stage::entries_by_path;
use super::{Scratch, refusal};

const SNAPSHOT: &str = "GitVcsDriver.commit.snapshotIndex";
const SYNC: &str = "GitVcsDriver.commit.syncSelectedIndex";

/// `index.lock`, held by us while we replace the index.
pub(super) struct IndexLock(PathBuf);

impl IndexLock {
    fn acquire(index: &Path) -> io::Result<Self> {
        let mut name = index.as_os_str().to_owned();
        name.push(".lock");
        let path = PathBuf::from(name);
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        Ok(Self(path))
    }
}

impl Drop for IndexLock {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_file(&self.0) {
            tracing::debug!(%error, "could not remove the index lock");
        }
    }
}

/// The index as it was before a commit staged into it.
pub(super) struct Snapshot {
    /// Holds `backup`, next to the index so that a rename replaces it.
    _folder: Scratch,
    backup: PathBuf,
    index: PathBuf,
    root: PathBuf,
    cwd: PathBuf,
    head: String,
    staged: Option<BTreeMap<String, String>>,
}

fn snapshot_failed(cwd: &Path, error: &io::Error) -> Error {
    GitCommandError {
        cause: Some(Box::new(("PlatformError", error.to_string()))),
        ..refusal(
            SNAPSHOT,
            "git commit",
            cwd,
            "Could not save the Git index before staging the commit.",
        )
    }
    .into()
}

pub(super) fn sync_failed(cwd: &Path, error: &io::Error) -> Error {
    GitCommandError {
        cause: Some(Box::new(("PlatformError", error.to_string()))),
        ..refusal(
            SYNC,
            "git reset",
            cwd,
            "Could not lock or update the Git index after the partial commit.",
        )
    }
    .into()
}

impl GitDriver {
    async fn head_line(&self, cwd: &Path) -> Result<String> {
        let exec =
            Exec::new(SNAPSHOT, cwd, ["rev-parse", "--verify", "--quiet", "HEAD"]).allow_failure();
        Ok(ascii_trim(&self.stdout(exec).await?).to_owned())
    }

    async fn listed_entries(&self, root: &Path) -> Result<BTreeMap<String, String>> {
        let exec = Exec::new(SNAPSHOT, root, ["ls-files", "--stage", "-z"]).max_output(usize::MAX);
        Ok(entries_by_path(&self.stdout(exec).await?))
    }

    pub(super) async fn snapshot_index(&self, cwd: &Path) -> Result<Snapshot> {
        let failed = |error: io::Error| snapshot_failed(cwd, &error);
        let location = Exec::new(SNAPSHOT, cwd, ["rev-parse", "--git-path", "index"]);
        let location = self.stdout(location).await?;
        let physical = fs::canonicalize(cwd).map_err(failed)?;
        let link = resolve_path(&physical, strip_newline(&location));
        let has_index = link.try_exists().map_err(failed)?;
        let index = if has_index {
            fs::canonicalize(&link).map_err(failed)?
        } else {
            let parent = link.parent().unwrap_or(&physical);
            let parent = fs::canonicalize(parent).map_err(failed)?;
            parent.join(link.file_name().unwrap_or_default())
        };
        let folder = self
            .scratch_in(index.parent().unwrap_or(&physical), "commit-index")
            .map_err(failed)?;
        let backup = folder.path().join("index");
        let env = Env::from([("GIT_INDEX_FILE".into(), backup.clone().into_os_string())]);
        if has_index {
            copy_index(&index, &backup).map_err(failed)?;
        } else {
            // Nothing was ever staged; an empty index restores the same state.
            let exec = Exec::new(SNAPSHOT, cwd, ["read-tree", "--empty"]).env(&env);
            self.run_git(exec).await?;
        }
        // A split index only points at its base, which staging may expire.
        let args = [
            "-c",
            "core.splitIndex=false",
            "update-index",
            "--no-split-index",
        ];
        self.run_git(Exec::new(SNAPSHOT, cwd, args).env(&env))
            .await?;
        let head = self.head_line(cwd).await?;
        let top = Exec::new(SNAPSHOT, cwd, ["rev-parse", "--show-toplevel"]);
        let root = PathBuf::from(strip_newline(&self.stdout(top).await?));
        Ok(Snapshot {
            _folder: folder,
            backup,
            index,
            root,
            cwd: cwd.to_owned(),
            head,
            staged: None,
        })
    }

    /// What the commit staged, to tell it from what others stage meanwhile.
    pub(super) async fn record_staged(&self, snapshot: &mut Snapshot) -> Result<()> {
        snapshot.staged = Some(self.listed_entries(&snapshot.root).await?);
        Ok(())
    }

    /// Puts the index back after a commit that failed or was cancelled. What
    /// cannot be restored stays as it is.
    pub(super) async fn restore_index(&self, snapshot: Snapshot) {
        // It must run although the request was cancelled.
        let driver = self.with_cancel(CancellationToken::new());
        if let Err(error) = driver.try_restore(&snapshot).await {
            tracing::warn!(%error, "could not restore the index after a commit");
        }
    }

    async fn try_restore(&self, snapshot: &Snapshot) -> Result<()> {
        let cwd = &snapshot.cwd;
        let failed = |error: io::Error| snapshot_failed(cwd, &error);
        let _lock = IndexLock::acquire(&snapshot.index).map_err(failed)?;
        // The index belongs to what is checked out now; a stale snapshot would
        // undo a switch.
        if self.head_line(cwd).await? != snapshot.head {
            return Ok(());
        }
        if let Some(staged) = &snapshot.staged {
            // Git unlocks the index while `pre-commit` runs. Entries that others
            // staged meanwhile are kept.
            let current = self.listed_entries(&snapshot.root).await?;
            let paths: BTreeSet<&String> = staged.keys().chain(current.keys()).collect();
            let mut records = String::new();
            for path in paths {
                let (now, ours) = (current.get(path), staged.get(path));
                if now == ours {
                    continue;
                }
                // Mode 0 removes the path; any full object id goes with it.
                let id = now.or(ours).and_then(|entry| entry.split(' ').nth(1));
                records.push_str(&format!("0 {}\t{path}\0", id.unwrap_or_default()));
                records.push_str(now.map_or("", String::as_str));
            }
            if !records.is_empty() {
                let env = Env::from([(
                    "GIT_INDEX_FILE".into(),
                    snapshot.backup.clone().into_os_string(),
                )]);
                let args = [
                    "-c",
                    "core.splitIndex=false",
                    "update-index",
                    "-z",
                    "--index-info",
                ];
                let exec = Exec::new(SNAPSHOT, &snapshot.root, args)
                    .env(&env)
                    .stdin(records.as_bytes());
                self.run_git(exec).await?;
            }
        }
        fs::rename(&snapshot.backup, &snapshot.index).map_err(failed)
    }

    /// Runs `update` on a copy of the index while holding its lock, and then
    /// puts the copy in place. `update` says whether it left something undone.
    pub(super) async fn with_locked_index(
        &self,
        cwd: &Path,
        update: impl AsyncFnOnce(Env) -> Result<bool>,
    ) -> Result<bool> {
        let failed = |error: io::Error| sync_failed(cwd, &error);
        let location = Exec::new(SYNC, cwd, ["rev-parse", "--git-path", "index"]);
        let location = self.stdout(location).await?;
        let physical = fs::canonicalize(cwd).map_err(failed)?;
        let index = resolve_path(&physical, strip_newline(&location));
        let index = fs::canonicalize(index).map_err(failed)?;
        let folder = self
            .scratch_in(index.parent().unwrap_or(&physical), "commit-index")
            .map_err(failed)?;
        let copy = folder.path().join("index");
        // Git writes to the copy. The real lock is held from the snapshot to
        // the install.
        let _lock = IndexLock::acquire(&index).map_err(failed)?;
        copy_index(&index, &copy).map_err(failed)?;
        let env = Env::from([("GIT_INDEX_FILE".into(), copy.clone().into_os_string())]);
        let incomplete = update(env).await?;
        fs::rename(&copy, &index).map_err(failed)?;
        Ok(incomplete)
    }
}
