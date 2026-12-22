//! What a status scan may take from the repository's config, and where git-lfs
//! keeps its copies meanwhile (`readStatusConfig` and `withPrivateLfs`).

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use super::METADATA_MAX_OUTPUT_BYTES;
use super::index::{Stamp, stamp};
use crate::core::Exec;
use crate::driver::GitDriver;
use crate::error::Result;
use crate::process::Env;
use crate::vcs::{WORKSPACE_HARDENED_CONFIG, git_config_entries};

const CAPACITY: usize = 2_048;

/// Whether each work tree had no submodule, for one version of its index.
#[derive(Debug, Default)]
pub(super) struct Gitlinks {
    entries: Mutex<HashMap<PathBuf, (Stamp, bool)>>,
}

impl Gitlinks {
    fn get(&self, root: &Path, at: Stamp) -> Option<bool> {
        let entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let (stamp, none) = entries.get(root)?;
        (*stamp == at).then_some(*none)
    }

    fn put(&self, root: &Path, at: Stamp, none: bool) {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if entries.len() >= CAPACITY {
            entries.clear();
        }
        entries.insert(root.to_owned(), (at, none));
    }
}

/// git-lfs's clean filter copies each file into `<lfs.storage>/tmp` while it
/// hashes it, and leaves that copy when it is killed. A scan gets storage that
/// goes with it; `tmp_objdir-` lets `gc` collect it if the server dies first.
#[derive(Debug)]
pub(super) struct PrivateLfs(Option<PathBuf>);

impl PrivateLfs {
    /// The variables that point a command at this storage.
    pub(super) fn env(&self, server: &Env) -> Env {
        let Some(directory) = &self.0 else {
            return Env::new();
        };
        let entries = [("lfs.storage", directory.as_os_str().to_owned())];
        let entries = git_config_entries(server, &entries).into_iter();
        entries.map(|(key, value)| (key.into(), value)).collect()
    }

    pub(super) async fn remove(mut self) {
        if let Some(directory) = self.0.take() {
            let _ = tokio::fs::remove_dir_all(directory).await;
        }
    }
}

impl Drop for PrivateLfs {
    /// For a scan that was given up.
    fn drop(&mut self) {
        if let Some(directory) = self.0.take() {
            let _ = std::fs::remove_dir_all(directory);
        }
    }
}

impl GitDriver {
    /// Without one, where the repository is not known, the scan uses git-lfs's
    /// own storage.
    pub(super) async fn private_lfs(&self, common_dir: Option<&Path>) -> PrivateLfs {
        let Some(common_dir) = common_dir else {
            return PrivateLfs(None);
        };
        let name = format!("tmp_objdir-talia-status-{}", self.ids.v4());
        let directory = common_dir.join("objects").join(name);
        match tokio::fs::create_dir(&directory).await {
            Ok(()) => PrivateLfs(Some(directory)),
            Err(_) => PrivateLfs(None),
        }
    }

    /// The config a scan of `root` runs with: the repository's monitor and
    /// untracked cache where it asks for them and they cannot hide an edit,
    /// else neither. `monitor` and `untracked` are what the config says.
    pub(super) async fn scan_config(
        &self,
        cwd: &Path,
        root: &Path,
        index: &Path,
        (monitor, untracked): (bool, bool),
    ) -> Vec<OsString> {
        let hardened = || WORKSPACE_HARDENED_CONFIG.map(OsString::from).to_vec();
        if !monitor && !untracked {
            return hardened();
        }
        match self.without_gitlinks(cwd, root, index).await {
            // Pinned to the booleans: before git 2.37, or with a later change
            // of the config, another value would run as a command.
            Ok(true) => [
                "-c".to_owned(),
                format!("core.fsmonitor={monitor}"),
                "-c".to_owned(),
                format!("core.untrackedCache={untracked}"),
            ]
            .map(OsString::from)
            .to_vec(),
            _ => hardened(),
        }
    }

    /// Whether git is new enough and the work tree has no submodule: a nested
    /// status inherits `-c` even where the submodule opted out.
    async fn without_gitlinks(&self, cwd: &Path, root: &Path, index: &Path) -> Result<bool> {
        if !self.git_at_least(cwd, 37).await? {
            return Ok(false);
        }
        let Ok(before) = stamp(index) else {
            return Ok(false);
        };
        let none = match self.status.gitlinks.get(root, before) {
            Some(none) => none,
            None => {
                // 2.38 added `--format`, which lists no paths and hashes.
                let listed = match self.git_at_least(cwd, 38).await? {
                    true => "--format=%(objectmode)",
                    false => "--stage",
                };
                let mut args = WORKSPACE_HARDENED_CONFIG.to_vec();
                args.extend(["ls-files", listed, "-z"]);
                let exec = Exec::new("GitVcsDriver.statusDetails.gitlinks", root, args)
                    .max_output(METADATA_MAX_OUTPUT_BYTES)
                    .truncate();
                let ran = self.run_git(exec).await?;
                let link = |entry: &str| entry.split(' ').next() == Some("160000");
                let none = !ran.stdout_truncated && !ran.stdout.split('\0').any(link);
                self.status.gitlinks.put(root, before, none);
                none
            }
        };
        // The index can gain a gitlink while it is listed.
        Ok(none && stamp(index).is_ok_and(|after| after == before))
    }
}
