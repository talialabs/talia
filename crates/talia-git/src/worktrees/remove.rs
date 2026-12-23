//! Removing a worktree (`vcs/worktreeRemoval.ts`). Git drops a worktree's
//! metadata even when it fails to delete the folder partway, so this makes
//! git's checks itself, removes the folder whole or not at all, and only then
//! lets git forget it.

use std::ffi::OsString;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use futures_util::future::BoxFuture;

use crate::core::{Exec, Ran};
use crate::driver::{GitDriver, resolve_path, strip_newline};
use crate::error::{Error, GitCommandError, Result};
use crate::naming::is_creation_lock_reason;
use crate::process::Env;
use crate::worktrees::submodule_work::{CountToo, SubmoduleWork};
use crate::worktrees::unsaved::{NO_MONITOR, UnsavedWork, submodule_work};
use talia_prims::js::trim as js_trim;

const REMOVE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const PRUNE_TIMEOUT: Duration = Duration::from_secs(15);
const INDEX_LIST_MAX_BYTES: usize = 64 * 1024 * 1024;
const STATUS_MAX_BYTES: usize = 64 * 1024;
const OPERATION: &str = "GitVcsDriver.removeWorktree";

#[derive(Clone, Debug, Default)]
pub struct RemoveWorktree {
    pub cwd: PathBuf,
    pub path: PathBuf,
    pub force: bool,
    /// Untracked files do not refuse an unforced removal.
    pub allow_untracked: bool,
}

/// A removal that nobody asked for.
#[derive(Clone, Copy)]
pub struct Unasked<'a> {
    /// Submodules with nothing of their own go too, by this count. Without one
    /// a submodule keeps the worktree.
    pub submodules: Option<CountToo>,
    /// Asked right before the folder moves, after every check. A reason keeps it.
    pub last_look: &'a (dyn Fn(Removing) -> BoxFuture<'a, Option<String>> + Send + Sync),
}

/// What a removal is about to use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Removing {
    /// Its files move there, and are deleted there.
    pub aside: PathBuf,
    /// Git's own folder for the worktree.
    pub metadata: PathBuf,
}

/// A refusal worded as git prints it.
fn refuse(cwd: &Path, message: impl std::fmt::Display) -> Error {
    GitCommandError::new(
        OPERATION,
        "git worktree remove",
        cwd,
        format!("fatal: {message}"),
    )
    .into()
}

/// By the files themselves: two paths can differ and be one folder.
async fn same_file(left: &Path, right: &Path) -> bool {
    match (
        tokio::fs::metadata(left).await,
        tokio::fs::metadata(right).await,
    ) {
        (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
        _ => false,
    }
}

/// git-annex replaces a linked worktree's `.git` file with a symlink to its
/// admin directory, so its symlinks into `.git/annex` resolve, and git then
/// refuses to remove the worktree. The admin directory, if it points back.
async fn annexed_admin_dir(worktree: &Path) -> Option<PathBuf> {
    let link = tokio::fs::read_link(worktree.join(".git")).await.ok()?;
    let admin = resolve_path(worktree, &link.to_string_lossy());
    let back = tokio::fs::read_to_string(admin.join("gitdir")).await.ok()?;
    let back = resolve_path(&admin, js_trim(&back));
    let back = tokio::fs::canonicalize(back.parent()?).await.ok()?;
    (back == tokio::fs::canonicalize(worktree).await.ok()?).then_some(admin)
}

/// Writes the `.git` file git itself would have made.
async fn write_git_file(git_file: &Path, admin: &Path) -> io::Result<()> {
    let mut text = OsString::from("gitdir: ");
    text.push(admin);
    text.push("\n");
    tokio::fs::write(git_file, text.into_encoded_bytes()).await
}

/// A kept worktree's annexed files resolve only through the symlink; the
/// `.git` file stays when the link cannot be made again.
async fn link_again(worktree: &Path, admin: &Path) {
    if !tokio::fs::try_exists(worktree).await.unwrap_or(false) {
        return;
    }
    let git_file = worktree.join(".git");
    let _ = tokio::fs::remove_file(&git_file).await;
    if tokio::fs::symlink(admin, &git_file).await.is_err()
        && let Err(error) = write_git_file(&git_file, admin).await
    {
        tracing::warn!(%error, "could not restore the `.git` of an annexed worktree");
    }
}

/// Which way files move. `.git` is the last to leave the folder of a worktree and
/// the first to come back, so that a half-moved worktree is still one, and that
/// its files aside have `.git` only while they are all of them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    Aside,
    Back,
}

/// A rename that replaces nothing. Linux and macOS have one; on a file system
/// without it this looks first.
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    use rustix::io::Errno;

    match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        Err(Errno::INVAL | Errno::NOSYS | Errno::NOTSUP) => look_and_rename(from, to),
        done => Ok(done?),
    }
}

fn look_and_rename(from: &Path, to: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(to) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => std::fs::rename(from, to),
        Err(error) => Err(error),
        Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
    }
}

/// Moves `from` into `to`, links as links, and replaces nothing there.
fn move_tree(from: &Path, to: &Path, way: Way, links: &mut Vec<PathBuf>) -> io::Result<()> {
    let permissions = std::fs::metadata(from)?.permissions();
    let created = !to.exists();
    std::fs::create_dir_all(to)?;
    let mut entries = std::fs::read_dir(from)?.collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_key(|entry| {
        let is_git = entry.file_name() == ".git";
        (is_git == (way == Way::Aside), entry.file_name())
    });
    for entry in entries {
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type()?;
        if kind.is_dir() {
            move_tree(&source, &target, way, links)?;
        } else {
            rename_new(&source, &target).map_err(|error| {
                io::Error::new(error.kind(), format!("'{}': {error}", source.display()))
            })?;
            if kind.is_symlink() {
                links.push(target);
            }
        }
    }
    if created {
        std::fs::set_permissions(to, permissions)?;
    }
    std::fs::remove_dir(from)
}

/// What a removal adds to the name of the folder whose files it moves aside,
/// before six hex digits.
const ASIDE: &str = ".removing-";

/// Whether a removal made the folder, by its name.
pub fn is_aside(folder: &Path) -> bool {
    let name = folder.file_name().and_then(|name| name.to_str());
    let id = name.and_then(|name| Some(name.rsplit_once(ASIDE)?.1));
    id.is_some_and(|id| id.len() == 6 && id.bytes().all(|it| it.is_ascii_hexdigit()))
}

/// Whether a removal of `folder` can have named its folder `aside`.
fn is_aside_of(folder: &Path, aside: &Path) -> bool {
    let (Some(name), Some(aside_name)) = (folder.file_name(), aside.file_name()) else {
        return false;
    };
    let id = aside_name
        .as_encoded_bytes()
        .strip_prefix(name.as_encoded_bytes())
        .and_then(|rest| rest.strip_prefix(ASIDE.as_bytes()));
    aside.parent() == folder.parent() && id.is_some_and(|id| !id.is_empty())
}

/// What a removal that ended half-way had done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Aside {
    /// Or empty.
    Gone,
    /// It has files of the folder, and the folder may have others.
    Partly,
    /// It has, or had, all of them: only its deletion was left.
    Whole,
    /// Only `.git` is left of all of them.
    Emptied,
}

/// Of a removal of `folder`, which had the metadata `admin` ([`Removing`]). `.git`
/// comes last and goes last.
pub fn look_aside(folder: &Path, removing: &Removing) -> io::Result<Aside> {
    let aside = &removing.aside;
    if !is_aside_of(folder, aside) {
        return Err(io::Error::other(format!(
            "'{}' is not a folder of its removal",
            aside.display()
        )));
    }
    match std::fs::symlink_metadata(aside) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Aside::Gone),
        Err(error) => return Err(error),
        Ok(found) if !found.is_dir() => {
            return Err(io::Error::other(format!(
                "'{}' is no folder",
                aside.display()
            )));
        }
        // Not begun, or done but for the folder itself.
        Ok(_) if std::fs::read_dir(aside)?.next().is_none() => return Ok(Aside::Gone),
        Ok(_) => {}
    }
    let git = match std::fs::read_to_string(aside.join(".git")) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Aside::Partly),
        Err(error) => return Err(error),
    };
    let admin = js_trim(&git).strip_prefix("gitdir:").map(js_trim);
    let real = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let is_its =
        admin.is_some_and(|admin| real(&resolve_path(folder, admin)) == real(&removing.metadata));
    if !is_its {
        return Ok(Aside::Partly);
    }
    for entry in std::fs::read_dir(aside)? {
        if entry?.file_name() != ".git" {
            return Ok(Aside::Whole);
        }
    }
    Ok(Aside::Emptied)
}

/// A file there that was written after the folder was made, or the folder of
/// one: no check before the removal saw it. An error if that cannot be told.
pub fn written_since(aside: &Path) -> io::Result<Option<PathBuf>> {
    fn find(folder: &Path, since: SystemTime) -> io::Result<Option<PathBuf>> {
        for entry in std::fs::read_dir(folder)? {
            let entry = entry?;
            let found = entry.metadata()?;
            // The removal makes the folders anew.
            if found.is_dir() {
                if let Some(file) = find(&entry.path(), since)? {
                    return Ok(Some(file));
                }
            } else if found.created()? >= since || found.modified()? >= since {
                return Ok(Some(entry.path()));
            }
        }
        Ok(None)
    }
    find(aside, std::fs::symlink_metadata(aside)?.created()?)
}

/// Deletes all but `.git`, which goes when git has forgotten the worktree
/// ([`drop_aside`]): as long as it is there, [`look_aside`] can tell.
pub fn empty_aside(aside: &Path) -> io::Result<()> {
    for entry in std::fs::read_dir(aside)? {
        let entry = entry?;
        if entry.file_name() == ".git" {
            continue;
        }
        match entry.file_type()?.is_dir() {
            true => std::fs::remove_dir_all(entry.path())?,
            false => std::fs::remove_file(entry.path())?,
        }
    }
    Ok(())
}

/// The end of a removal, after [`empty_aside`].
pub fn drop_aside(aside: &Path) -> io::Result<()> {
    match std::fs::remove_file(aside.join(".git")) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    std::fs::remove_dir(aside)
}

/// A file of `from` whose place in `to` is taken.
fn taken(from: &Path, to: &Path) -> io::Result<Option<PathBuf>> {
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        let there = match std::fs::symlink_metadata(&target) {
            Ok(there) => there,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if !there.is_dir() || !entry.file_type()?.is_dir() {
            return Ok(Some(target));
        }
        if let Some(found) = taken(&entry.path(), &target)? {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

/// Moves the files back into the folder, or none if that would replace one.
pub fn put_back(aside: &Path, folder: &Path) -> io::Result<()> {
    if let Some(file) = taken(aside, folder)? {
        let error = format!("'{}' is there already", file.display());
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, error));
    }
    move_tree(aside, folder, Way::Back, &mut Vec::new())
}

fn move_back(folder: &Path, aside: &Path, cause: &io::Error) -> io::Result<()> {
    move_tree(aside, folder, Way::Back, &mut Vec::new()).map_err(|restore| {
        io::Error::other(format!(
            "could not put back the files moved to '{}': {cause}; {restore}",
            aside.display()
        ))
    })
}

/// Moves the files of a folder aside and deletes them there but for `.git`, or
/// leaves it as it was.
fn remove_folder(folder: &Path, aside: &Path) -> io::Result<()> {
    std::fs::create_dir(aside)?;
    let mut links = Vec::new();
    if let Err(cause) = move_tree(folder, aside, Way::Aside, &mut links) {
        move_back(folder, aside, &cause)?;
        return Err(cause);
    }
    // Everything was moved, so from here on nothing goes back.
    let unlinked = links.iter().try_for_each(std::fs::remove_file);
    unlinked.and_then(|()| empty_aside(aside)).map_err(|error| {
        io::Error::other(format!(
            "could not delete all of '{}', where the files were moved: {error}",
            aside.display()
        ))
    })
}

/// Removes symlinks and empty folders git left behind; `false` if files remain.
fn remove_leftovers(target: &Path) -> io::Result<bool> {
    let metadata = std::fs::symlink_metadata(target)?;
    if metadata.is_symlink() {
        std::fs::remove_file(target)?;
        return Ok(true);
    }
    if !metadata.is_dir() {
        return Ok(false);
    }
    let mut empty = true;
    for entry in std::fs::read_dir(target)? {
        let entry = entry?;
        if entry.file_type()?.is_file() || !remove_leftovers(&entry.path())? {
            empty = false;
        }
    }
    Ok(empty && std::fs::remove_dir(target).is_ok())
}

impl GitDriver {
    pub async fn remove_worktree(&self, request: &RemoveWorktree) -> Result<()> {
        let done = self.remove_worktree_inner(request, None, None, None).await;
        self.invalidate_refs(request.cwd.as_path()).await;
        done
    }

    /// [`Self::remove_worktree`] where submodules go too that have nothing of
    /// their own by this `count`, looked into right before the folder goes.
    pub async fn remove_worktree_with_submodules(
        &self,
        request: &RemoveWorktree,
        count: CountToo,
    ) -> Result<()> {
        let done = self
            .remove_worktree_inner(request, Some(count), None, None)
            .await;
        self.invalidate_refs(request.cwd.as_path()).await;
        done
    }

    /// [`Self::remove_worktree`] for a cleanup.
    pub async fn remove_unasked(
        &self,
        request: &RemoveWorktree,
        unasked: Unasked<'_>,
    ) -> Result<()> {
        let done = self
            .remove_worktree_inner(request, unasked.submodules, Some(unasked), None)
            .await;
        self.invalidate_refs(request.cwd.as_path()).await;
        done
    }

    pub(crate) async fn remove_worktree_inner(
        &self,
        request: &RemoveWorktree,
        submodules: Option<CountToo>,
        unasked: Option<Unasked<'_>>,
        held: Option<&str>,
    ) -> Result<()> {
        let cwd = request.cwd.as_path();
        // Git also matches a short name, so resolve the path once.
        let target = resolve_path(cwd, &request.path.to_string_lossy());
        self.index_refreshes.stop(&target).await;
        let (ran, argument_count) = self
            .remove_linked(request, &target, submodules, unasked, held)
            .await?;
        let exists = tokio::fs::try_exists(&target).await.unwrap_or(false);
        if ran.exit_code == 0 {
            if exists {
                let target = target.clone();
                let left = tokio::task::spawn_blocking(move || remove_leftovers(&target)).await;
                if !matches!(left, Ok(Ok(true))) {
                    tracing::warn!("kept files left after git removed the worktree");
                }
            }
            return Ok(());
        }
        // Another thread or git outside the server may have removed it.
        let stderr = ran.stderr.to_lowercase();
        let missing = stderr.contains("is not a working tree")
            || stderr.contains("cannot remove working tree");
        if missing && !exists {
            return self.prune_worktrees(cwd).await;
        }
        Err(ran
            .failure(OPERATION, cwd, argument_count, "git worktree remove failed")
            .into())
    }

    pub async fn prune_worktrees(&self, cwd: &Path) -> Result<()> {
        let done = self.prune_worktrees_inner(cwd).await;
        self.invalidate_refs(cwd).await;
        done
    }

    /// Drops git's record of the checkout at `worktree`, whose folder is gone. A
    /// prune keeps one that is locked, and drops others too.
    pub async fn forget_worktree(&self, cwd: &Path, worktree: &Path) -> Result<()> {
        let mut args: Vec<OsString> = ["worktree", "remove", "--force", "--force"]
            .map(OsString::from)
            .to_vec();
        args.push(worktree.into());
        let exec = Exec::new(OPERATION, cwd, args)
            .timeout(REMOVE_TIMEOUT)
            .fallback("git worktree remove failed");
        let done = self.run_git(exec).await.map(|_| ());
        self.invalidate_refs(cwd).await;
        done
    }

    async fn prune_worktrees_inner(&self, cwd: &Path) -> Result<()> {
        let exec = Exec::new("GitVcsDriver.pruneWorktrees", cwd, ["worktree", "prune"])
            .timeout(PRUNE_TIMEOUT)
            .fallback("git worktree prune failed");
        self.run_git(exec).await.map(|_| ())
    }

    async fn run_removal(&self, cwd: &Path, args: Vec<OsString>) -> Result<(Ran, usize)> {
        let count = args.len();
        let exec = Exec::new(OPERATION, cwd, args)
            .stable()
            .timeout(REMOVE_TIMEOUT)
            .allow_failure()
            .truncate();
        Ok((self.run_git(exec).await?, count))
    }

    async fn removal_output(&self, cwd: &Path, args: &[&str], env: &Env) -> Result<String> {
        let exec = Exec::new(OPERATION, cwd, args)
            .env(env)
            .max_output(INDEX_LIST_MAX_BYTES)
            .timeout(REMOVE_TIMEOUT);
        self.stdout(exec).await
    }

    /// The last `git worktree remove`, and the checks before it.
    async fn remove_linked(
        &self,
        request: &RemoveWorktree,
        target: &Path,
        submodules: Option<CountToo>,
        unasked: Option<Unasked<'_>>,
        held: Option<&str>,
    ) -> Result<(Ran, usize)> {
        let cwd = request.cwd.as_path();
        // Deleting through a symlink would only unlink the alias.
        let worktree = tokio::fs::canonicalize(target)
            .await
            .unwrap_or_else(|_| target.to_owned());
        let annexed = annexed_admin_dir(&worktree).await;
        let Some(admin) = annexed else {
            return self
                .remove_resolved(request, worktree, submodules, unasked, held)
                .await;
        };
        let git_file = worktree.join(".git");
        let replaced = match tokio::fs::remove_file(&git_file).await {
            Ok(()) => write_git_file(&git_file, &admin).await,
            Err(error) => Err(error),
        };
        let done = match replaced {
            Ok(()) => {
                self.remove_resolved(request, worktree.clone(), submodules, unasked, held)
                    .await
            }
            Err(_) => Err(refuse(
                cwd,
                format!("failed to replace '{}'", git_file.display()),
            )),
        };
        link_again(&worktree, &admin).await;
        done
    }

    /// `remove_linked` for a path without links and a `.git` as git wrote it.
    async fn remove_resolved(
        &self,
        request: &RemoveWorktree,
        worktree: PathBuf,
        submodules: Option<CountToo>,
        unasked: Option<Unasked<'_>>,
        held: Option<&str>,
    ) -> Result<(Ran, usize)> {
        let cwd = request.cwd.as_path();
        let git_file = worktree.join(".git");
        let force = request.force.then_some("--force");
        // Git removes a locked worktree only when told twice.
        let again = held.and(Some("--force"));
        let linked = tokio::fs::metadata(&git_file)
            .await
            .is_ok_and(|m| m.is_file());
        if !linked && unasked.is_some() {
            // The checks below are not made for what follows.
            return Err(refuse(
                cwd,
                format_args!("'{}' is not a working tree", worktree.display()),
            ));
        }
        if !linked {
            // Git's own check honors `status.showUntrackedFiles=no` and would
            // delete untracked files.
            let mut args: Vec<OsString> = [
                "-c",
                "status.showUntrackedFiles=normal",
                "worktree",
                "remove",
            ]
            .map(Into::into)
            .into();
            args.extend(force.map(Into::into));
            // A record whose folder is gone holds nothing to lose, and the
            // caller has found its own lock on it. A folder that is there
            // and is no worktree keeps git's refusal.
            let gone = tokio::fs::symlink_metadata(&worktree)
                .await
                .is_err_and(|error| error.kind() == io::ErrorKind::NotFound);
            if gone {
                args.extend(again.map(Into::into));
            }
            args.push("--".into());
            args.push(worktree.into_os_string());
            return self.run_removal(cwd, args).await;
        }

        let none = Env::new();
        let not_a_worktree = || {
            refuse(
                cwd,
                format_args!("'{}' is not a working tree", worktree.display()),
            )
        };
        let admin = match self
            .removal_output(&worktree, &["rev-parse", "--absolute-git-dir"], &none)
            .await
        {
            Ok(out) => resolve_path(&worktree, strip_newline(&out)),
            Err(error) if error.is_cancelled() => return Err(error),
            Err(_) => return Err(not_a_worktree()),
        };
        // `safe.bareRepository=explicit` will not discover a bare repository,
        // so the common folder comes from the worktree.
        let out = self
            .removal_output(&worktree, &["rev-parse", "--git-common-dir"], &none)
            .await?;
        let common = resolve_path(&worktree, strip_newline(&out));
        if !same_file(cwd, &common).await {
            let out = self
                .removal_output(cwd, &["rev-parse", "--git-common-dir"], &none)
                .await?;
            if !same_file(&resolve_path(cwd, strip_newline(&out)), &common).await {
                return Err(not_a_worktree());
            }
        }
        let points_back = match tokio::fs::read_to_string(admin.join("gitdir")).await {
            Ok(gitdir) => {
                let back = resolve_path(&admin, js_trim(&gitdir));
                // Folders, not `.git` files: a hard-linked copy shares that file.
                match back.parent() {
                    Some(parent) if back.file_name() == Some(".git".as_ref()) => {
                        same_file(parent, &worktree).await
                    }
                    _ => false,
                }
            }
            Err(_) => false,
        };
        let in_registry = match admin.parent() {
            Some(parent) => same_file(parent, &common.join("worktrees")).await,
            None => false,
        };
        if !points_back || !in_registry {
            return Err(not_a_worktree());
        }
        // Only the caller's own lock is passed over: exactly its reason.
        let lock = tokio::fs::read_to_string(admin.join("locked")).await;
        if !held.is_some_and(|own| lock.is_ok_and(|lock| js_trim(&lock) == own)) {
            self.refuse_locked(cwd, &worktree, &admin).await?;
        }
        if !request.force {
            self.refuse_unclean(request, &worktree, &admin, submodules)
                .await?;
        }
        let aside = {
            let mut name = worktree.clone().into_os_string();
            let id = self.ids.v4();
            name.push(format!("{ASIDE}{}", id.get(..6).unwrap_or(&id)));
            PathBuf::from(name)
        };
        if let Some(unasked) = unasked {
            let removing = Removing {
                aside: aside.clone(),
                metadata: admin.clone(),
            };
            if let Some(reason) = (unasked.last_look)(removing).await {
                return Err(refuse(
                    cwd,
                    format_args!("'{}' stays: {reason}", worktree.display()),
                ));
            }
        }
        // The files of an unfinished creation move one by one. Without its
        // index the record reads as half made from the first of them on.
        if held.is_some()
            && let Err(error) = tokio::fs::remove_file(admin.join("index")).await
            && error.kind() != io::ErrorKind::NotFound
        {
            return Err(refuse(
                cwd,
                format_args!("cannot remove the index of '{}'", worktree.display()),
            ));
        }
        let (folder, moved) = (worktree.clone(), aside.clone());
        let removed = tokio::task::spawn_blocking(move || remove_folder(&folder, &moved)).await;
        if let Err(why) = removed.unwrap_or_else(|error| Err(io::Error::other(error))) {
            // It says where the files are if they are not in the worktree. The app
            // shows only the detail, which is upstream's.
            tracing::warn!(worktree = %worktree.display(), %why, "a worktree was not removed");
            let detail = format!("fatal: failed to delete '{}'", worktree.display());
            return Err(GitCommandError {
                cause: Some(Box::new(("", why.to_string()))),
                ..GitCommandError::new(OPERATION, "git worktree remove", cwd, detail)
            }
            .into());
        }
        // `cwd` may have been inside the folder; the common folder survives.
        let mut git_dir = OsString::from("--git-dir=");
        git_dir.push(&common);
        let mut args = vec![git_dir, "worktree".into(), "remove".into()];
        args.extend(force.into_iter().chain(again).map(Into::into));
        args.push("--".into());
        args.push(worktree.into_os_string());
        let ran = self.run_removal(&common, args).await;
        // Else a later cleanup goes on from it. Nobody does for a person's removal.
        let is_forgotten = matches!(tokio::fs::try_exists(&admin).await, Ok(false));
        if is_forgotten || unasked.is_none() {
            let dropped = tokio::task::spawn_blocking(move || drop_aside(&aside)).await;
            if let Err(error) = dropped.unwrap_or_else(|error| Err(io::Error::other(error))) {
                tracing::warn!(%error, "could not delete what is left of a removed worktree");
            }
        }
        ran
    }

    /// Whether `aside` has no file that the worktree with this `metadata` lacks or
    /// has otherwise, apart from ignored ones: git sees only deletions.
    pub async fn has_only_known_files(&self, aside: &Path, metadata: &Path) -> Result<bool> {
        let env = Env::from([
            ("GIT_DIR".into(), metadata.into()),
            ("GIT_WORK_TREE".into(), aside.into()),
        ]);
        let exec = Exec::new(
            OPERATION,
            aside,
            NO_MONITOR.iter().chain(&[
                "status",
                "--porcelain",
                "-z",
                "--untracked-files=normal",
                "--ignore-submodules=none",
            ]),
        )
        .env(&env)
        .max_output(INDEX_LIST_MAX_BYTES)
        .timeout(REMOVE_TIMEOUT);
        let status = self.stdout(exec).await?;
        Ok(status
            .split_terminator('\0')
            .all(|entry| entry.starts_with(" D ")))
    }

    /// The server passes one `--force` at most, which never removes a locked
    /// worktree.
    async fn refuse_locked(&self, cwd: &Path, worktree: &Path, admin: &Path) -> Result<()> {
        let lock = admin.join("locked");
        match tokio::fs::metadata(&lock).await {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(_) => {
                return Err(refuse(
                    cwd,
                    format_args!("cannot inspect the lock of '{}'", worktree.display()),
                ));
            }
            Ok(_) => {}
        }
        let text = tokio::fs::read_to_string(&lock).await.unwrap_or_default();
        let reason = js_trim(&text);
        Err(if is_creation_lock_reason(reason) {
            refuse(
                cwd,
                format_args!(
                    "cannot remove a locked working tree ({reason}). If T3 worktree creation was interrupted, confirm this is still your lock and that Git and all hooks have stopped. Save any local work, run 'git worktree unlock -- .' from the worktree root, then retry cleanup."
                ),
            )
        } else if reason.is_empty() {
            refuse(
                cwd,
                "cannot remove a locked working tree;\nuse 'remove -f -f' to override or unlock first",
            )
        } else {
            refuse(
                cwd,
                format_args!(
                    "cannot remove a locked working tree, lock reason: {reason}\nuse 'remove -f -f' to override or unlock first"
                ),
            )
        })
    }

    /// Git's refusals of an unforced removal: submodules and changed files.
    async fn refuse_unclean(
        &self,
        request: &RemoveWorktree,
        worktree: &Path,
        admin: &Path,
        submodules: Option<CountToo>,
    ) -> Result<()> {
        let cwd = request.cwd.as_path();
        // Bound, so `core.worktree` cannot point the checks elsewhere.
        let env = Env::from([
            ("GIT_DIR".into(), worktree.join(".git").into_os_string()),
            ("GIT_WORK_TREE".into(), worktree.into()),
        ]);
        let unclean = || {
            refuse(
                cwd,
                format_args!(
                    "'{}' contains modified or untracked files, use --force to delete it",
                    worktree.display()
                ),
            )
        };
        let index = self
            .removal_output(worktree, &["ls-files", "--stage", "-z"], &env)
            .await?;
        match submodule_work(worktree, admin, &index).await {
            None => {}
            // Git itself does not look there and removes them.
            Some(UnsavedWork::InSubmodule(_)) => return Err(unclean()),
            Some(_) => {
                let Some(count) = submodules else {
                    return Err(refuse(
                        cwd,
                        "working trees containing submodules cannot be moved or removed",
                    ));
                };
                if let SubmoduleWork::Keep(reason) = self.submodules(worktree, count).await {
                    return Err(refuse(
                        cwd,
                        format_args!("'{}' stays: {reason}", worktree.display()),
                    ));
                }
            }
        }
        let untracked = if request.allow_untracked {
            "--untracked-files=no"
        } else {
            "--untracked-files=normal"
        };
        let exec = Exec::new(
            OPERATION,
            worktree,
            NO_MONITOR.iter().chain(&[
                "status",
                "--porcelain",
                untracked,
                "--ignore-submodules=none",
            ]),
        )
        .env(&env)
        .max_output(STATUS_MAX_BYTES)
        .truncate()
        .timeout(REMOVE_TIMEOUT);
        let status = self.run_git(exec).await?;
        if !status.stdout.is_empty() || status.stdout_truncated {
            return Err(unclean());
        }
        Ok(())
    }

    /// Unlocks the registration carrying `reason`, or removes it if asked.
    /// One without an `index` is not unlocked: git writes it when all files
    /// are there, so the lock is what says that they are not.
    pub(crate) async fn release_registration(
        &self,
        cwd: &Path,
        reason: &str,
        remove: bool,
    ) -> Result<()> {
        let Some(common) = self.common_dir(cwd).await? else {
            return Ok(());
        };
        let Ok(mut entries) = tokio::fs::read_dir(common.join("worktrees")).await else {
            return Ok(());
        };
        let line = |text: &str| {
            let text = text.strip_suffix('\n').unwrap_or(text);
            text.strip_suffix('\r').unwrap_or(text).to_owned()
        };
        while let Ok(Some(entry)) = entries.next_entry().await {
            let admin = entry.path();
            let locked = tokio::fs::read_to_string(admin.join("locked"))
                .await
                .unwrap_or_default();
            if line(&locked) != reason {
                continue;
            }
            // `gitdir` is relative with `worktree.useRelativePaths`.
            let Ok(gitdir) = tokio::fs::read_to_string(admin.join("gitdir")).await else {
                continue;
            };
            let back = resolve_path(&admin, &line(&gitdir));
            let Some(registered) = back.parent() else {
                continue;
            };
            if remove {
                // Removed with its lock still on: unlocked first, a kill in
                // between would leave part of a tree that reads as whole.
                let request = RemoveWorktree {
                    cwd: cwd.to_owned(),
                    path: registered.to_owned(),
                    force: true,
                    allow_untracked: false,
                };
                // Boxed: a removal can end in a prune, never back here.
                let held = Some(reason);
                let done = Box::pin(self.remove_worktree_inner(&request, None, None, held)).await;
                self.invalidate_refs(cwd).await;
                done?;
            } else if tokio::fs::try_exists(admin.join("index"))
                .await
                .unwrap_or(false)
            {
                let exec = Exec::new(
                    "GitVcsDriver.createWorktree.unlock",
                    cwd,
                    [
                        "worktree".as_ref(),
                        "unlock".as_ref(),
                        "--".as_ref(),
                        registered.as_os_str(),
                    ],
                );
                self.run_git(exec).await?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// The folder of a worktree with `.git`, `a` and `z/file`, and a place aside.
    fn place() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let (tree, aside) = (root.path().join("wt"), root.path().join("wt.removing-0"));
        std::fs::create_dir_all(tree.join("z")).unwrap();
        for file in [".git", "a", "z/file"] {
            std::fs::write(tree.join(file), "mine").unwrap();
        }
        (root, tree, aside)
    }

    fn allow(folder: &Path, mode: u32) {
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    /// Else the files that are left aside would look like all of them, and be
    /// deleted.
    #[test]
    fn git_comes_back_first() {
        let (_root, tree, aside) = place();
        std::fs::rename(&tree, &aside).unwrap();
        // As when it is killed: the first move that fails ends it.
        allow(&aside.join("z"), 0o555);
        std::fs::create_dir(&tree).unwrap();
        put_back(&aside, &tree).unwrap_err();
        allow(&aside.join("z"), 0o755);
        assert!(tree.join(".git").exists() && aside.join("z/file").exists());
        let removing = Removing {
            aside: aside.clone(),
            metadata: tree.join("mine"),
        };
        assert_eq!(look_aside(&tree, &removing).unwrap(), Aside::Partly);
    }

    /// The move itself does not replace a file that comes after every look.
    #[test]
    fn nothing_is_replaced_on_the_way_back() {
        let (_root, tree, aside) = place();
        std::fs::rename(&tree, &aside).unwrap();
        std::fs::create_dir(&tree).unwrap();
        std::fs::write(tree.join("a"), "new").unwrap();
        let error = move_tree(&aside, &tree, Way::Back, &mut Vec::new()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
        look_and_rename(&aside.join("a"), &tree.join("a")).unwrap_err();
        assert_eq!(std::fs::read_to_string(tree.join("a")).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(aside.join("a")).unwrap(), "mine");
        look_and_rename(&aside.join("a"), &tree.join("b")).unwrap();
        assert!(tree.join("b").exists());
    }

    /// Also when it had moved all of them.
    #[test]
    fn a_folder_that_cannot_go_gets_its_files_back() {
        for stuck in ["wt/z", "wt/.."] {
            let (root, tree, _) = place();
            let aside = tempfile::tempdir().unwrap();
            let stuck = root.path().join(stuck);
            allow(&stuck, 0o555);
            let aside = aside.path().join("aside");
            let error = remove_folder(&tree, &aside).unwrap_err();
            assert!(!error.to_string().contains("aside"), "{error}");
            allow(&stuck, 0o755);
            for file in [".git", "a", "z/file"] {
                assert!(tree.join(file).exists(), "{file}");
            }
            assert!(!aside.exists());
        }
    }

    #[test]
    fn files_that_cannot_go_back_are_named() {
        let (_root, tree, aside) = place();
        allow(&tree.join("z"), 0o555);
        // Something new is in the way of the file that was moved first.
        std::fs::create_dir(&aside).unwrap();
        let mut links = Vec::new();
        move_tree(&tree, &aside, Way::Aside, &mut links).unwrap_err();
        std::fs::create_dir_all(tree.join("a/in the way")).unwrap();
        let error = move_back(&tree, &aside, &io::Error::other("why")).unwrap_err();
        allow(&tree.join("z"), 0o755);
        let text = error.to_string();
        let place = format!(
            "could not put back the files moved to '{}'",
            aside.display()
        );
        assert!(text.starts_with(&place) && text.contains("why"), "{text}");
        assert!(aside.join("a").exists());
    }
}
