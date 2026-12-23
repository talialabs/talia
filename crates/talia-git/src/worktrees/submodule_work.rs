//! Whether a worktree's submodules can go with it (`submoduleRemoval` of
//! `storageCleanup.ts`). Git keeps their repositories in the worktree's own
//! folder, so they go too, with every commit that no remote has.

use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::checkpoints::pre_rewind_ref;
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
/// As many commits of one submodule as the main checkout is asked about.
const MOST_ASKED_FOR: usize = 1000;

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
    /// project's, so nothing else keeps them. Without it those still count that
    /// an undo keeps of the files until it has worked: they may be nowhere else.
    pub snapshots: bool,
    /// A commit that the repository of the same submodule in the main checkout
    /// has is kept: that one stays.
    pub main_keeps: bool,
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
                if let Some(reason) = self.submodule_files(&folder, count).await? {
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
        Ok(match self.stored_work(worktree, stores, count).await? {
            Some((reason, of)) => (SubmoduleWork::Keep(reason), of),
            None => (SubmoduleWork::Clean(checked_out), None),
        })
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

    async fn submodule_files(&self, folder: &Path, count: CountToo) -> Result<Option<String>> {
        // With `main_keeps` the commits are asked about in `stored_work` alone.
        let work = self.unsaved_work_of(folder, &[], !count.main_keeps);
        let reason = match work.await? {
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
        if reason.is_some() || !count.ignored {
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
        count: CountToo,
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
            if !seen.insert(real.clone()) {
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
            if !is_read_through_all(&store).await {
                return reason("submodule's branches, logs or objects cannot be read");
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
            let most = format!("--max-count={}", MOST_ASKED_FOR + 1);
            let own = git(&[
                "rev-list",
                &most,
                "HEAD",
                // Snapshots of a workspace are no commits of the user's.
                "--exclude=refs/t3/*",
                "--all",
                "--reflog",
                "--not",
                "--remotes",
            ])
            .await?;
            if !strip_newline(&own).is_empty()
                && !(count.main_keeps && self.main_has(worktree, &real, &own).await)
            {
                return reason("submodule has commits not on a remote-tracking ref");
            }
            let format = "--format=%(tree) %(refname)";
            let refs = git(&["for-each-ref", format, "refs/t3"]).await?;
            let taken: HashSet<&str> = refs
                .lines()
                .filter_map(|line| line.split_once(' '))
                .filter(|(_, name)| count.snapshots || is_kept_by_undo(name))
                .map(|(tree, _)| tree)
                .collect();
            if !taken.is_empty() {
                let log = ["-c", "log.showSignature=false", "log", "--format=%T"];
                let pushed = git(&[&log[..], &["--remotes"]].concat()).await?;
                let pushed: HashSet<&str> = pushed.lines().collect();
                if !taken.is_subset(&pushed) {
                    return reason(match count.snapshots {
                        true => "submodule has undo snapshots of files that were not pushed",
                        false => "submodule has files that an undo kept and that were not pushed",
                    });
                }
            }
            stores.push((store.join("modules"), name));
        }
        Ok(None)
    }

    /// Whether the main checkout's repository of the submodule at `store`, a
    /// real path, has every one of `commits` under a ref that stays or its
    /// `HEAD`. Any doubt is a no.
    async fn main_has(&self, worktree: &Path, store: &Path, commits: &str) -> bool {
        let commits: Vec<&str> = commits.lines().collect();
        if commits.len() > MOST_ASKED_FOR {
            return false;
        }
        // A fetch brings only the pointers of Git LFS: the content of such a
        // commit may be here alone.
        if holds_a_file(&store.join("lfs/objects")).await {
            return false;
        }
        let Ok(admin) = self.admin_of(worktree).await else {
            return false;
        };
        let Ok(common) = self
            .git_in(worktree, &["rev-parse", "--git-common-dir"])
            .await
        else {
            return false;
        };
        let common = resolve_path(worktree, strip_newline(&common));
        let (Ok(admin), Ok(common)) = (
            tokio::fs::canonicalize(admin).await,
            tokio::fs::canonicalize(common).await,
        ) else {
            return false;
        };
        // The same place below the main checkout's `modules/`.
        let Ok(below) = store.strip_prefix(&admin) else {
            return false;
        };
        let Ok(main) = tokio::fs::canonicalize(common.join(below)).await else {
            return false;
        };
        // Not itself, and not one that borrows objects, maybe those that go.
        if main.starts_with(&admin) || present(main.join("objects/info/alternates")).await {
            return false;
        }
        let mut args = vec!["rev-list", "--max-count=1"];
        args.extend(commits);
        args.extend([
            "--not",
            // A detached one counts too: a shallow main checkout has the
            // recorded commit under nothing else.
            "HEAD",
            // Those that pass, as `commits_left_behind` has them.
            "--exclude=refs/t3/*",
            "--exclude=refs/bisect/*",
            "--exclude=refs/worktree/*",
            "--exclude=refs/rewritten/*",
            "--all",
        ]);
        let env = Env::from([
            ("GIT_DIR".into(), main.into_os_string()),
            ("GIT_WORK_TREE".into(), worktree.into()),
        ]);
        let exec = Exec::new(OPERATION, worktree, args)
            .env(&env)
            .stable()
            .max_output(LIST_MAX_BYTES)
            .timeout(TIMEOUT);
        // A commit that it does not have at all ends git with an error.
        matches!(self.stdout(exec).await, Ok(left) if strip_newline(&left).is_empty())
    }
}

/// Whether the ref `name` is one that an undo keeps of the files until it has
/// worked, as `talia-storage` tells them. Not its marks that it is done, and not
/// its list of the names that git ignored.
fn is_kept_by_undo(name: &str) -> bool {
    let last = name.rsplit('/').next().unwrap_or(name);
    let kept = pre_rewind_ref("");
    let Some(rest) = last.strip_prefix(&kept) else {
        return false;
    };
    let marks = ["-done-", "-again-", "-ignored-"];
    !marks.iter().any(|mark| rest.starts_with(mark))
}

/// Git takes a log, a ref or an object that it cannot read for none: it says
/// nothing, or only warns and leaves out the commits that a log names. Every
/// pack is opened and every folder of objects listed; to open every loose
/// object too would cost too much.
async fn is_read_through_all(store: &Path) -> bool {
    let store = store.to_owned();
    let look = move || {
        let all = ["logs", "refs", "packed-refs", "reftable", "objects/pack"];
        all.iter().all(|name| is_read_through(&store.join(name)))
            && are_listed(&store.join("objects"))
    };
    tokio::task::spawn_blocking(look).await.unwrap_or(false)
}

/// Whether the folder and each folder in it can be listed.
fn are_listed(folder: &Path) -> bool {
    std::fs::read_dir(folder).is_ok_and(|mut entries| {
        entries.all(|entry| {
            entry.is_ok_and(|entry| match entry.file_type() {
                Ok(kind) if kind.is_dir() => std::fs::read_dir(entry.path())
                    .is_ok_and(|mut inside| inside.all(|one| one.is_ok())),
                Ok(_) => true,
                Err(_) => false,
            })
        })
    })
}

/// Whether there is a file below `folder`. One that cannot be listed may have.
async fn holds_a_file(folder: &Path) -> bool {
    fn look(folder: &Path) -> bool {
        match std::fs::read_dir(folder) {
            Ok(mut entries) => entries.any(|entry| {
                entry.map_or(true, |entry| match entry.file_type() {
                    Ok(kind) if kind.is_dir() => look(&entry.path()),
                    _ => true,
                })
            }),
            Err(error) => error.kind() != ErrorKind::NotFound,
        }
    }
    let folder = folder.to_owned();
    let found = tokio::task::spawn_blocking(move || look(&folder)).await;
    found.unwrap_or(true)
}

/// Whether the file, or all in the folder, can be read. What is not there can.
fn is_read_through(path: &Path) -> bool {
    match std::fs::metadata(path) {
        Ok(it) if it.is_dir() => std::fs::read_dir(path).is_ok_and(|mut entries| {
            entries.all(|entry| entry.is_ok_and(|entry| is_read_through(&entry.path())))
        }),
        Ok(it) => it.is_file() && std::fs::File::open(path).is_ok(),
        Err(error) => error.kind() == ErrorKind::NotFound,
    }
}
