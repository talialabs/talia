//! Makes the worktree of a thread again for an undo
//! (`CheckpointRollbackService.ts:283-375,460-475`). Unlike the start of a
//! turn, an undo that puts files back also replaces a folder that a failed
//! removal left with files in it.
//!
//! As in upstream the project's setup does not run there, and a branch that is
//! gone is not made anew. In the folder of a task every checkout that is gone is
//! made again, and one that something else is in the place of ends the undo.
//!
//! The server can be killed at any point, and a move or a removal can fail. So
//! that nothing is lost then, a folder is only ever renamed until it is known to
//! have nothing that is only there, and what is in an [`Aside`] says how far an
//! undo came with it.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, BufReader, ErrorKind, Read as _, Write as _};
use std::ops::Bound;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use talia_git::{
    CountToo, GitDriver, Invoke, NewWorktree, SubmoduleWork, UnsavedWork, WorktreeSettings,
};
use talia_kernel::{Cause, FolderLease, MissingWorktree, ReplacedFolder, cause};
use talia_model::{Thread, ThreadId};
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

use crate::feature::{Services, Shared};
use crate::restore_tasks::Again;

const PREFIX: &str = ".replaced-";
/// At most as many random letters and digits end the name of an [`Aside`].
const RANDOM: usize = 8;

// What is in an `Aside`:

/// A file with the id of the thread whose worktree it is.
const THREAD: &str = "thread";
/// The folder that was in the place of the worktree.
const FOLDER: &str = "folder";
/// A file, once all of [`FOLDER`] that the new checkout lacks was moved there.
/// What is left are the [`SUPERSEDED`].
const MERGED: &str = "merged";
/// A list of the files in [`FOLDER`] of which the worktree had another version
/// when a merge began, as git writes lists of paths. The undo after it may have
/// deleted that: moved by a later merge, which only has to bring what could not be
/// moved before, they would come back. This also goes for a worktree made anew.
const SUPERSEDED: &str = "superseded";
/// A new checkout that gave way to [`FOLDER`], as git made it.
const CHECKOUT: &str = "checkout";
/// The same with something else in it: somebody's work, or what a hook made, also
/// where git ignores it. The server never deletes it.
const CHANGED: &str = "changed";
/// The rest of a [`FOLDER`] with an ignored file that differs from the one in the
/// worktree, say an `.env` that a hook wrote anew. Or all of it, when there could be
/// no list of the [`SUPERSEDED`]. The server never deletes it.
const KEPT: &str = "kept";

/// A folder beside the worktree, so that the moves stay on one filesystem:
/// `.replaced-<name of the worktree>-<random>`.
#[derive(Clone, Debug)]
struct Aside(PathBuf);

/// Whose files an undo keeps in a folder.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct SetAside {
    pub worktree: PathBuf,
    pub thread: String,
}

/// For a folder that an undo made beside a worktree: whose it is.
pub(crate) fn set_aside(folder: &Path) -> Option<SetAside> {
    let name = folder.file_name()?.to_str()?;
    // No dash is in the random part.
    let (name, _) = name.strip_prefix(PREFIX)?.rsplit_once('-')?;
    Some(SetAside {
        worktree: folder.with_file_name(name),
        thread: fs::read_to_string(folder.join(THREAD)).ok()?,
    })
}

/// What earlier undos of this thread set aside and could not finish with, as
/// when the server was killed. The newest first: its files are the latest.
async fn earlier_asides(worktree: &Path, thread: &ThreadId) -> Vec<Aside> {
    asides(worktree, thread, &[FOLDER, CHECKOUT]).await
}

/// Those of this thread that have one of `any`.
async fn asides(worktree: &Path, thread: &ThreadId, any: &'static [&'static str]) -> Vec<Aside> {
    let its = SetAside {
        worktree: worktree.to_owned(),
        thread: thread.to_string(),
    };
    let find = move || {
        let beside = its.worktree.parent().map(fs::read_dir);
        let Some(Ok(beside)) = beside else {
            return Vec::new();
        };
        let beside = beside.flatten().map(|entry| Aside(entry.path()));
        let mut found: Vec<_> = beside
            .filter(|aside| any.iter().any(|name| aside.has(name)))
            .filter(|aside| set_aside(&aside.0).as_ref() == Some(&its))
            .collect();
        let made = |aside: &Aside| fs::metadata(aside.0.join(THREAD))?.modified();
        found.sort_by_key(|aside| (made(aside).ok(), aside.0.clone()));
        found.reverse();
        found
    };
    tokio::task::spawn_blocking(find).await.unwrap_or_default()
}

impl Aside {
    /// Moves the folder at `worktree` into a new one.
    fn set(worktree: &Path, thread: &ThreadId, random: &str) -> io::Result<Self> {
        let name = worktree.file_name().unwrap_or_default().to_string_lossy();
        let aside = Self(worktree.with_file_name(format!("{PREFIX}{name}-{random}")));
        fs::create_dir(&aside.0)?;
        let moved = fs::write(aside.0.join(THREAD), thread.as_str())
            .and_then(|()| fs::rename(worktree, aside.0.join(FOLDER)));
        moved.map(|()| aside.clone()).inspect_err(|_| {
            let _ = aside.remove_if_done();
        })
    }

    fn has(&self, name: &str) -> bool {
        fs::symlink_metadata(self.0.join(name)).is_ok()
    }

    /// Gives [`FOLDER`] its place again. The new checkout there is moved here first.
    fn put_back(&self, worktree: &Path, is_clean: bool) -> io::Result<()> {
        let folder = self.0.join(FOLDER);
        fs::symlink_metadata(&folder)?;
        let checkout = self.0.join(if is_clean { CHECKOUT } else { CHANGED });
        unless_gone(fs::rename(worktree, checkout))?;
        fs::rename(folder, worktree)?;
        self.remove_if_done()
    }

    fn merge(&self, worktree: &Path) -> io::Result<()> {
        if self.has(MERGED) {
            return Ok(());
        }
        let folder = self.0.join(FOLDER);
        if self.has(FOLDER) {
            let superseded = self.note_superseded(worktree).or_else(|error| {
                // The undo goes on, and the next one could not tell what it deleted.
                fs::rename(&folder, self.0.join(KEPT))?;
                Err(error)
            })?;
            move_missing(&folder, worktree, Path::new(""), &superseded)?;
        }
        fs::write(self.0.join(MERGED), "")
    }

    /// Those of earlier merges and of now, on disk before anything moves.
    fn note_superseded(&self, worktree: &Path) -> io::Result<BTreeSet<PathBuf>> {
        let (list, new) = (self.0.join(SUPERSEDED), self.0.join("superseded.new"));
        let known = match fs::read(&list) {
            Err(error) if error.kind() == ErrorKind::NotFound => Vec::new(),
            known => known?,
        };
        let known = known.split(|byte| *byte == 0).filter(|it| !it.is_empty());
        let mut superseded = known.map(|it| OsStr::from_bytes(it).into()).collect();
        let folder = self.0.join(FOLDER);
        find_superseded(&folder, worktree, Path::new(""), &mut superseded)?;
        let mut file = fs::File::create(&new)?;
        let mut paths = Vec::new();
        for path in &superseded {
            push_path(&mut paths, path);
        }
        file.write_all(&paths)?;
        file.sync_all()?;
        fs::rename(new, list)?;
        Ok(superseded)
    }

    /// The files here that are not the same in the worktree, as git reads a list
    /// of paths.
    fn others(&self, worktree: &Path) -> io::Result<Vec<u8>> {
        let mut others = Vec::new();
        if self.has(FOLDER) {
            find_others(&self.0.join(FOLDER), worktree, Path::new(""), &mut others)?;
        }
        Ok(others)
    }

    fn drop_folder(&self, keeps: bool) -> io::Result<()> {
        let folder = self.0.join(FOLDER);
        unless_gone(if keeps {
            fs::rename(folder, self.0.join(KEPT))
        } else {
            fs::remove_dir_all(folder)
        })?;
        self.remove_if_done()
    }

    /// Removes what nobody needs once [`FOLDER`] is not here any more.
    fn remove_if_done(&self) -> io::Result<()> {
        unless_gone(fs::remove_dir_all(self.0.join(CHECKOUT)))?;
        unless_gone(fs::remove_file(self.0.join(MERGED)))?;
        unless_gone(fs::remove_file(self.0.join(SUPERSEDED)))?;
        if self.has(KEPT) || self.has(CHANGED) {
            self.warn(None);
            return Ok(());
        }
        unless_gone(fs::remove_file(self.0.join(THREAD)))?;
        fs::remove_dir(&self.0)
    }

    fn warn(&self, error: Option<&io::Error>) {
        tracing::warn!(
            error = error.map(tracing::field::display),
            set_aside = %self.0.display(),
            "an undo left files of a worktree set aside"
        );
    }
}

fn unless_gone(done: io::Result<()>) -> io::Result<()> {
    match done {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        done => done,
    }
}

fn push_path(paths: &mut Vec<u8>, path: &Path) {
    paths.extend_from_slice(path.as_os_str().as_bytes());
    paths.push(0);
}

/// Adds the files `below` of which `to` has another version. A folder that cannot
/// be read may have one of everything that `to` has there.
fn find_superseded(
    from: &Path,
    to: &Path,
    below: &Path,
    superseded: &mut BTreeSet<PathBuf>,
) -> io::Result<()> {
    let entries = fs::read_dir(from.join(below)).and_then(Iterator::collect::<io::Result<Vec<_>>>);
    let Ok(entries) = entries else {
        return add_files(to, below, superseded);
    };
    for entry in entries {
        let path = below.join(entry.file_name());
        match fs::symlink_metadata(to.join(&path)) {
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error),
            Ok(there) if there.is_dir() && entry.file_type()?.is_dir() => {
                find_superseded(from, to, &path, superseded)?;
            }
            Ok(_) => {
                superseded.insert(path);
            }
        }
    }
    Ok(())
}

fn add_files(to: &Path, below: &Path, files: &mut BTreeSet<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(to.join(below))? {
        let entry = entry?;
        let path = below.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            add_files(to, &path, files)?;
        } else {
            files.insert(path);
        }
    }
    Ok(())
}

/// Moves what `to` does not have and never had. What cannot be moved stays, and
/// does not keep the rest from it.
fn move_missing(
    from: &Path,
    to: &Path,
    below: &Path,
    superseded: &BTreeSet<PathBuf>,
) -> io::Result<()> {
    let mut all = Ok(());
    for entry in fs::read_dir(from.join(below))? {
        let moved = entry.and_then(|entry| {
            let path = below.join(entry.file_name());
            move_if_missing(from, to, &path, entry.file_type()?.is_dir(), superseded)
        });
        all = all.and(moved);
    }
    all
}

fn move_if_missing(
    from: &Path,
    to: &Path,
    path: &Path,
    is_dir: bool,
    superseded: &BTreeSet<PathBuf>,
) -> io::Result<()> {
    if superseded.contains(path) {
        return Ok(());
    }
    let (source, target) = (from.join(path), to.join(path));
    match fs::symlink_metadata(&target) {
        Err(error) if error.kind() == ErrorKind::NotFound => {
            // What is in a folder comes right after it.
            let after = (Bound::Excluded(path), Bound::Unbounded);
            let next = superseded.range::<Path, _>(after).next();
            if !is_dir || !next.is_some_and(|next| next.starts_with(path)) {
                return fs::rename(source, target);
            }
            // The undo deleted the folder with these files in it.
            fs::DirBuilder::new().mode(0o700).create(&target)?;
            let moved = move_missing(from, to, path, superseded);
            // It stays if anything came.
            if fs::remove_dir(&target).is_err() {
                let mode = fs::metadata(source)?.permissions().mode();
                fs::set_permissions(target, fs::Permissions::from_mode(mode | 0o700))?;
            }
            moved
        }
        Err(error) => Err(error),
        Ok(there) if there.is_dir() && is_dir => move_missing(from, to, path, superseded),
        Ok(_) => Ok(()),
    }
}

fn find_others(from: &Path, to: &Path, below: &Path, others: &mut Vec<u8>) -> io::Result<()> {
    for entry in fs::read_dir(from.join(below))? {
        let entry = entry?;
        let path = below.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            find_others(from, to, &path, others)?;
        } else if !is_same(&from.join(&path), &to.join(&path)).unwrap_or(false) {
            push_path(others, &path);
        }
    }
    Ok(())
}

fn is_same(one: &Path, other: &Path) -> io::Result<bool> {
    let (kind, other_kind) = (fs::symlink_metadata(one)?, fs::symlink_metadata(other)?);
    if kind.is_symlink() && other_kind.is_symlink() {
        return Ok(fs::read_link(one)? == fs::read_link(other)?);
    }
    if !kind.is_file() || !other_kind.is_file() || kind.len() != other_kind.len() {
        return Ok(false);
    }
    let mut one = BufReader::new(fs::File::open(one)?).bytes();
    let mut other = BufReader::new(fs::File::open(other)?).bytes();
    loop {
        match (one.next().transpose()?, other.next().transpose()?) {
            (None, None) => return Ok(true),
            (one, other) if one == other => {}
            _ => return Ok(false),
        }
    }
}

/// Where an undo makes a worktree again.
struct Place {
    worktree: PathBuf,
    git: GitDriver,
    /// Until every folder is where it belongs.
    _lease: Option<Arc<FolderLease>>,
    giving_back: Arc<RwLock<()>>,
}

impl Place {
    /// Whether the checkout has only what git put there. False in doubt.
    async fn is_clean(&self) -> bool {
        if !tokio::fs::try_exists(&self.worktree).await.unwrap_or(true) {
            return true;
        }
        let is_clean = self.has_only_what_git_made().await;
        is_clean.unwrap_or_else(|error| {
            tracing::warn!(%error, worktree = %self.worktree.display(), "a new checkout could not be read");
            false
        })
    }

    async fn has_only_what_git_made(&self) -> talia_git::Result<bool> {
        let work = self.git.unsaved_work(&self.worktree).await?;
        if !matches!(work, None | Some(UnsavedWork::Submodule)) {
            return Ok(false);
        }
        // Also a `node_modules`, which `ignored_file` passes over.
        let args = [
            "--no-optional-locks",
            "status",
            "--porcelain",
            "-z",
            "--untracked-files=normal",
            "--ignored",
        ];
        let status = Invoke::new("CheckpointRollback.isClean", &self.worktree, args);
        if !self.git.run(status).await?.stdout.is_empty() {
            return Ok(false);
        }
        if work.is_none() {
            return Ok(true);
        }
        let Ok(real) = tokio::fs::canonicalize(&self.worktree).await else {
            return Ok(false);
        };
        let count = CountToo {
            ignored: true,
            snapshots: true,
        };
        let submodules = self.git.submodules(&real, count).await;
        Ok(matches!(submodules, SubmoduleWork::Clean(_)))
    }

    async fn put_back(self: Arc<Self>, aside: Aside) {
        let is_clean = self.is_clean().await;
        let work = move |place: &Self| {
            let done = aside.put_back(&place.worktree, is_clean);
            done.unwrap_or_else(|error| aside.warn(Some(&error)));
        };
        self.block(work).await;
    }

    /// Removes what is left of a folder that was merged.
    async fn finish(self: Arc<Self>, aside: Aside) -> io::Result<()> {
        if !aside.has(MERGED) {
            aside.warn(None);
            return Ok(());
        }
        let of = aside.clone();
        let others = Arc::clone(&self).block(move |place| of.others(&place.worktree));
        let others = others
            .await
            .unwrap_or_else(|| Err(ErrorKind::Other.into()))?;
        let keeps = !others.is_empty() && self.has_ignored(&others).await;
        let dropped = self.block(move |_| aside.drop_folder(keeps));
        dropped.await.unwrap_or(Ok(()))
    }

    /// Whether git ignores one of these files, so that no checkpoint has it. True
    /// in doubt.
    async fn has_ignored(&self, files: &[u8]) -> bool {
        let args = ["check-ignore", "-z", "--stdin"];
        let ignored = Invoke::new("CheckpointRollback.ignored", &self.worktree, args)
            .stdin(files)
            .max_output(1)
            .allow_failure();
        // 1 says that there is none.
        !matches!(self.git.run(ignored).await, Ok(done) if done.exit_code == 1)
    }

    /// Runs to its end even if nobody waits for it.
    async fn block<T: Send + 'static>(
        self: Arc<Self>,
        work: impl FnOnce(&Self) -> T + Send + 'static,
    ) -> Option<T> {
        tokio::task::spawn_blocking(move || work(&self)).await.ok()
    }
}

/// See [`ReplacedFolder`].
struct Replaced {
    place: Arc<Place>,
    /// Set aside by this undo, until it is merged.
    own: Option<Aside>,
    /// To merge and to remove. Those of earlier undos never take the place of the
    /// worktree: it may be better than they are, or have been worked in.
    asides: Vec<Aside>,
}

#[async_trait]
impl ReplacedFolder for Replaced {
    async fn merge(&mut self) {
        self.asides.splice(..0, self.own.take());
        let asides = self.asides.clone();
        let merge = move |place: &Place| {
            for aside in asides {
                if let Err(error) = aside.merge(&place.worktree) {
                    aside.warn(Some(&error));
                }
            }
        };
        Arc::clone(&self.place).block(merge).await;
    }

    async fn discard(mut self: Box<Self>) {
        let (place, asides) = (Arc::clone(&self.place), std::mem::take(&mut self.asides));
        let finish = async move {
            for aside in asides {
                if let Err(error) = Arc::clone(&place).finish(aside.clone()).await {
                    aside.warn(Some(&error));
                }
            }
        };
        let _ = tokio::spawn(finish).await;
    }
}

impl Drop for Replaced {
    fn drop(&mut self) {
        for aside in &self.asides {
            aside.warn(None);
        }
        let Some(own) = self.own.take() else {
            return;
        };
        // Cut off with the server, it goes on in the next undo.
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                // Free but for the moment in which `kept_by_undos` asks.
                let going_back = Arc::clone(&self.place.giving_back).try_read_owned();
                let put_back = Arc::clone(&self.place).put_back(own);
                runtime.spawn(async move {
                    put_back.await;
                    drop(going_back);
                });
            }
            Err(_) => own.warn(None),
        }
    }
}

impl Services {
    /// What is there instead of the worktree that the thread needs. `None` when
    /// it is there, or when this server would not have made it.
    pub(crate) async fn missing_for_undo(
        &self,
        thread: &Thread,
        restores_files: bool,
    ) -> Option<MissingWorktree> {
        let (Some(path), Some(_)) = (&thread.worktree_path, &thread.branch) else {
            return None;
        };
        let worktree = Path::new(path.as_str());
        // In doubt it is there.
        let there =
            |path: PathBuf| async move { tokio::fs::try_exists(path).await.unwrap_or(true) };
        if let Some(folder) = self.task_over(path.as_str()).await {
            // What is gone, and whether another checkout is in its place, is seen
            // when it is made again.
            let is_its = self.is_managed_worktree(&folder.root).await;
            let is_own_gone = folder.project_is_worktree && !there(worktree.join(".git")).await;
            return is_its.then_some(MissingWorktree::OfTask { is_own_gone });
        }
        let missing = if !there(worktree.to_owned()).await {
            MissingWorktree::Gone
        } else if restores_files && !there(worktree.join(".git")).await {
            MissingWorktree::Leftover
        } else if restores_files && !earlier_asides(worktree, &thread.id).await.is_empty() {
            MissingWorktree::SetAside
        } else {
            return None;
        };
        let is_its = !self.is_task_folder(path.as_str()).await
            && self.is_managed_worktree(path.as_str()).await
            && self.project(&thread.project_id).await.is_some();
        is_its.then_some(missing)
    }

    /// The folders with files of this thread that undos moved out of the way and
    /// nothing will delete by itself. Waits for one that goes back just now.
    pub(crate) async fn kept_by_undos(&self, thread: &Thread) -> Vec<String> {
        let Some(path) = &thread.worktree_path else {
            return Vec::new();
        };
        drop(self.giving_back.write().await);
        let kept = asides(
            Path::new(path.as_str()),
            &thread.id,
            &[FOLDER, KEPT, CHANGED],
        );
        let kept = kept.await.into_iter();
        kept.map(|aside| aside.0.to_string_lossy().into_owned())
            .collect()
    }

    async fn check_out_for_undo(
        &self,
        thread: &Thread,
        missing: MissingWorktree,
        lease: Option<Arc<FolderLease>>,
        git: &GitDriver,
    ) -> Result<Option<Replaced>, Cause> {
        let (Some(path), Some(branch)) = (&thread.worktree_path, &thread.branch) else {
            return Ok(None);
        };
        if let MissingWorktree::OfTask { .. } = missing {
            if let Some(folder) = self.task_over(path.as_str()).await {
                let made = self.restore_checkouts(&folder, branch, git, Again::ForUndo);
                made.await.map_err(cause)?;
            }
            return Ok(None);
        }
        let Some(project) = self.project(&thread.project_id).await else {
            return Ok(None);
        };
        let worktree = PathBuf::from(path.as_str());
        let mut replaced = Replaced {
            asides: earlier_asides(&worktree, &thread.id).await,
            own: None,
            place: Arc::new(Place {
                worktree: worktree.clone(),
                // Without the stop of the caller: a folder goes back after that.
                git: self.workflow.git.clone(),
                _lease: lease,
                giving_back: Arc::clone(&self.giving_back),
            }),
        };
        if missing != MissingWorktree::SetAside {
            tracing::warn!(thread = %thread.id, worktree = %path, %branch, ?missing, "recreating the worktree of an undo");
            let repository = &project.workspace_root;
            self.can_check_out(repository, path, branch, git).await?;
            if missing == MissingWorktree::Leftover {
                let random = self.env.uuids.v4();
                let random = random.chars().filter(|it| *it != '-');
                let random: String = random.take(RANDOM).collect();
                let (worktree, thread) = (worktree.clone(), thread.id.clone());
                let set = move || Aside::set(&worktree, &thread, &random);
                let set = tokio::task::spawn_blocking(set).await.map_err(cause)?;
                replaced.own = Some(set.map_err(cause)?);
            }
            // What was set aside goes back when this fails.
            let made = self.check_out_branch(repository, path, branch, git);
            made.await?;
        }
        let is_empty = replaced.own.is_none() && replaced.asides.is_empty();
        Ok((!is_empty).then_some(replaced))
    }

    /// What a new checkout needs. Before anything moves, and before the prune, which
    /// drops each registration whose folder is out of reach: a disk that is away has
    /// no parent to make.
    pub(crate) async fn can_check_out(
        &self,
        repository: &str,
        worktree: &str,
        branch: &str,
        git: &GitDriver,
    ) -> Result<(), Cause> {
        let cwd = Path::new(repository);
        if let Some(parent) = Path::new(worktree).parent() {
            tokio::fs::create_dir_all(parent).await.map_err(cause)?;
        }
        let branches = git.list_local_branch_names(cwd).await.map_err(cause)?;
        if !branches.iter().any(|name| *name == branch) {
            let pushed = git.resolve_published_branch_ref(cwd, branch);
            if pushed.await.map_err(cause)?.is_none() {
                return Err(cause(format!("there is no branch {branch}")));
            }
        }
        Ok(())
    }

    /// Checks `branch` of `repository` out at `worktree`, where nothing is, after
    /// [`Self::can_check_out`].
    pub(crate) async fn check_out_branch(
        &self,
        repository: &str,
        worktree: &str,
        branch: &str,
        git: &GitDriver,
    ) -> Result<(), Cause> {
        let cwd = Path::new(repository);
        let settings = WorktreeSettings {
            // Putting files back needs the lock of the index.
            refresh_index_before_returning: true,
            ..self.worktree_settings(repository).await
        };
        let request = NewWorktree {
            cwd: cwd.to_owned(),
            ref_name: branch.to_owned(),
            path: Some(worktree.to_owned()),
            ..NewWorktree::default()
        };
        git.prune_worktrees(cwd).await.map_err(cause)?;
        let made = git.create_worktree(&request, &settings, None).await;
        made.map(drop).map_err(cause)
    }
}

impl Shared {
    /// A caller that goes away ends git; what was set aside goes back then too.
    pub(crate) async fn make_again(
        &self,
        thread: &Thread,
        missing: MissingWorktree,
        lease: Option<Arc<FolderLease>>,
    ) -> Result<Option<Box<dyn ReplacedFolder>>, Cause> {
        let (services, thread) = (self.clone(), thread.clone());
        let stop = CancellationToken::new();
        let _stopping = stop.clone().drop_guard();
        let made = tokio::spawn(async move {
            let services = services.get();
            let git = services.workflow.git.with_cancel(stop);
            // Also without a folder set aside the lease lasts until git is done.
            let _lease = lease.clone();
            services
                .check_out_for_undo(&thread, missing, lease, &git)
                .await
        });
        let replaced = made.await.map_err(cause)??;
        Ok(replaced.map(|replaced| Box::new(replaced) as Box<dyn ReplacedFolder>))
    }
}
