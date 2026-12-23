//! Whether a worktree's submodules can go with it (`submoduleRemoval` of
//! `storageCleanup.ts`). Git keeps their repositories in the worktree's own
//! folder, so they go too, with every commit that no remote has.

use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::core::Exec;
use crate::driver::{GitDriver, resolve_path, strip_newline};
use crate::error::Result;
use crate::process::Env;
use crate::worktrees::unsaved::{
    HALF_DONE, LIST_MAX_BYTES, NO_MONITOR, UnsavedWork, gitlinks, holds_something, is_misread,
    present,
};

const OPERATION: &str = "GitDriver.submodules";
const TIMEOUT: Duration = Duration::from_secs(60);
const MOST_FOLDERS: usize = 10_000;

const NOT_INSPECTED: &str = "submodules could not be inspected";
const TOO_MANY: &str = "submodule inspection exceeded the limit";

/// Why a worktree has to stay for its submodules, or the folders of those that
/// are checked out, also the ones inside others.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubmoduleWork {
    Keep(String),
    Clean(Vec<PathBuf>),
}

/// What else than work counts in submodules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CountToo {
    /// Files that git ignores.
    pub ignored: bool,
    /// Undo snapshots of files that no pushed commit has: the undo of a thread
    /// that is still there reads them. Their repositories are not the
    /// project's, so nothing else keeps them.
    pub snapshots: bool,
}

/// What keeps a worktree, and the submodule that does: its path below the
/// worktree, or the name of one that is not checked out.
type Found = (SubmoduleWork, Option<String>);

fn keep(reason: &str, of: Option<String>) -> Result<Found> {
    Ok((SubmoduleWork::Keep(reason.to_owned()), of))
}

impl GitDriver {
    /// `worktree` is the real path of a worktree in which
    /// [`Self::unsaved_work`] found nothing but submodules. What cannot be
    /// found out keeps it.
    pub async fn submodules(&self, worktree: &Path, count: CountToo) -> SubmoduleWork {
        self.submodules_named(worktree, count).await.0
    }

    /// [`Self::submodules`], and which submodule keeps the worktree, when one
    /// does.
    pub async fn submodules_named(
        &self,
        worktree: &Path,
        count: CountToo,
    ) -> (SubmoduleWork, Option<String>) {
        match self.look_into_submodules(worktree, count).await {
            Ok(found) => found,
            Err(error) => {
                tracing::debug!(%error, worktree = %worktree.display(), "a submodule could not be read");
                (SubmoduleWork::Keep(NOT_INSPECTED.to_owned()), None)
            }
        }
    }

    async fn look_into_submodules(&self, worktree: &Path, count: CountToo) -> Result<Found> {
        let mut checked_out = Vec::new();
        let modules = self.admin_of(worktree).await?.join("modules");
        let mut stores = vec![(modules, String::new())];
        let mut pending = vec![worktree.to_owned()];
        let mut declared = None;
        while let Some(repository) = pending.pop() {
            for link in gitlinks(&self.staged(&repository).await?) {
                let folder = repository.join(link);
                let below = folder.strip_prefix(worktree).unwrap_or(&folder);
                let below = below.to_string_lossy().into_owned();
                if is_misread(link) {
                    return keep(NOT_INSPECTED, Some(below));
                }
                if !present(folder.join(".git")).await {
                    // Git says nothing of what is in such a folder.
                    if holds_something(&folder).await {
                        return keep("submodule has local files", Some(below));
                    }
                    continue;
                }
                // Not somewhere else by a link.
                let real = tokio::fs::canonicalize(&folder).await;
                if real.ok().as_ref() != Some(&folder) {
                    return keep(NOT_INSPECTED, Some(below));
                }
                // A clone in the place of a submodule is a repository of its own.
                if declared.is_none() {
                    declared = Some(self.declared_submodules(worktree).await?);
                }
                if !declared.as_ref().is_some_and(|all| all.contains(&folder)) {
                    return keep("contains a nested Git repository", Some(below));
                }
                if let Some(reason) = self.submodule_files(&folder, count.ignored).await? {
                    return Ok((SubmoduleWork::Keep(reason), Some(below)));
                }
                if checked_out.len() >= MOST_FOLDERS {
                    return keep(TOO_MANY, None);
                }
                stores.push((self.admin_of(&folder).await?, below));
                checked_out.push(folder.clone());
                pending.push(folder);
            }
        }
        Ok(
            match self.stored_work(worktree, stores, count.snapshots).await? {
                Some((reason, of)) => (SubmoduleWork::Keep(reason), of),
                None => (SubmoduleWork::Clean(checked_out), None),
            },
        )
    }

    /// Those that are checked out, as git itself goes through them.
    async fn declared_submodules(&self, worktree: &Path) -> Result<HashSet<PathBuf>> {
        let args = [
            "submodule",
            "foreach",
            "--recursive",
            "--quiet",
            r#"printf "%s\0" "$toplevel/$sm_path""#,
        ];
        let exec = Exec::new(OPERATION, worktree, args)
            .stable()
            .max_output(LIST_MAX_BYTES)
            .timeout(TIMEOUT);
        let all = self.stdout(exec).await?;
        Ok(all.split_terminator('\0').map(PathBuf::from).collect())
    }

    /// Git's own folder for the worktree at `repository`.
    pub async fn admin_of(&self, repository: &Path) -> Result<PathBuf> {
        let admin = self
            .git_in(repository, &["rev-parse", "--absolute-git-dir"])
            .await?;
        Ok(resolve_path(repository, strip_newline(&admin)))
    }

    async fn staged(&self, repository: &Path) -> Result<String> {
        self.git_in(repository, &["ls-files", "--stage", "-z"])
            .await
    }

    /// Bound to the repository, so that none around the folder answers for it.
    async fn git_in(&self, repository: &Path, args: &[&str]) -> Result<String> {
        let env = Env::from([
            ("GIT_DIR".into(), repository.join(".git").into_os_string()),
            ("GIT_WORK_TREE".into(), repository.into()),
        ]);
        let exec = Exec::new(OPERATION, repository, NO_MONITOR.iter().chain(args))
            .env(&env)
            .stable()
            .max_output(LIST_MAX_BYTES)
            .timeout(TIMEOUT);
        self.stdout(exec).await
    }

    async fn submodule_files(&self, folder: &Path, ignored: bool) -> Result<Option<String>> {
        let reason = match self.unsaved_work(folder).await? {
            // Those inside are looked at in turn.
            None | Some(UnsavedWork::Submodule) => None,
            Some(UnsavedWork::IndexLocked) => Some("submodule's index is locked".to_owned()),
            Some(UnsavedWork::HalfDone) => {
                Some("submodule has a merge or rebase that is not finished".to_owned())
            }
            Some(UnsavedWork::Changes { files, .. }) => {
                let noun = if files == 1 { "file" } else { "files" };
                Some(format!(
                    "submodule has uncommitted changes ({files} {noun})"
                ))
            }
            Some(UnsavedWork::Commits(_) | UnsavedWork::LeftBehind(_)) => {
                Some("submodule has commits not on a remote-tracking ref".to_owned())
            }
            Some(UnsavedWork::Unchecked(file)) => Some(format!(
                "submodule has uncommitted changes hidden from git status ({file})"
            )),
            Some(UnsavedWork::InSubmodule(_)) => Some("submodule has local files".to_owned()),
        };
        if reason.is_some() || !ignored {
            return Ok(reason);
        }
        let file = self.ignored_file(folder).await?;
        Ok(file.map(|file| format!("submodule has ignored files ({file})")))
    }

    /// What only the repositories at `stores` have, those of submodules that
    /// are not checked out now too.
    async fn stored_work(
        &self,
        worktree: &Path,
        mut stores: Vec<(PathBuf, String)>,
        snapshots: bool,
    ) -> Result<Option<(String, Option<String>)>> {
        let mut seen = HashSet::new();
        while let Some((store, name)) = stores.pop() {
            let of = Some(name.clone()).filter(|name| !name.is_empty());
            let reason = |reason: &str| Ok(Some((reason.to_owned(), of.clone())));
            let real = match tokio::fs::canonicalize(&store).await {
                Ok(real) => real,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(_) => return reason(NOT_INSPECTED),
            };
            if !seen.insert(real) {
                continue;
            }
            if seen.len() > MOST_FOLDERS {
                return reason(TOO_MANY);
            }
            if !present(store.join("HEAD")).await {
                // A submodule's name can have slashes.
                let Ok(mut entries) = tokio::fs::read_dir(&store).await else {
                    return reason("submodule repository could not be inspected");
                };
                loop {
                    match entries.next_entry().await {
                        Ok(Some(entry)) => {
                            let part = entry.file_name();
                            let below = Path::new(&name).join(part);
                            stores.push((entry.path(), below.to_string_lossy().into_owned()));
                        }
                        Ok(None) => break,
                        Err(_) => return reason("submodule repository could not be inspected"),
                    }
                }
                continue;
            }
            for file in HALF_DONE {
                if present(store.join(file)).await {
                    return reason("submodule has a merge or rebase that is not finished");
                }
            }
            if holds_something(&store.join("worktrees")).await {
                return reason("submodule has worktrees of its own");
            }
            // Bound to a folder that is there: the one that `core.worktree` names
            // may be gone.
            let env = Env::from([
                ("GIT_DIR".into(), store.clone().into_os_string()),
                ("GIT_WORK_TREE".into(), worktree.into()),
            ]);
            let git = async |args: &[&str]| {
                let exec = Exec::new(OPERATION, worktree, args)
                    .env(&env)
                    .stable()
                    .max_output(LIST_MAX_BYTES)
                    .timeout(TIMEOUT);
                self.stdout(exec).await
            };
            let own = git(&[
                "rev-list",
                "--max-count=1",
                "HEAD",
                // Snapshots of a workspace are no commits of the user's.
                "--exclude=refs/t3/*",
                "--all",
                "--reflog",
                "--not",
                "--remotes",
            ]);
            if !strip_newline(&own.await?).is_empty() {
                return reason("submodule has commits not on a remote-tracking ref");
            }
            if snapshots {
                let taken = git(&["for-each-ref", "--format=%(tree)", "refs/t3"]).await?;
                let taken: HashSet<&str> = taken.lines().collect();
                let pushed = match taken.is_empty() {
                    true => String::new(),
                    false => {
                        let log = ["-c", "log.showSignature=false", "log", "--format=%T"];
                        git(&[&log[..], &["--remotes"]].concat()).await?
                    }
                };
                let pushed: HashSet<&str> = pushed.lines().collect();
                if !taken.is_subset(&pushed) {
                    return reason("submodule has undo snapshots of files that were not pushed");
                }
            }
            stores.push((store.join("modules"), name));
        }
        Ok(None)
    }
}
