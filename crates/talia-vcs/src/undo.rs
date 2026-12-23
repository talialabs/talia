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

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, BufReader, ErrorKind, Read as _, Write as _};
use std::iter;
use std::ops::Bound;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use rustix::fs::{CWD, RenameFlags, renameat_with};
use rustix::io::Errno;
use talia_git::{
    CountToo, Done, GitDriver, Invoke, NewWorktree, SubmoduleWork, UnsavedWork, WorktreeSettings,
    resolve_path,
};
use talia_kernel::{
    Cause, FolderLease, KeptByUndos, MissingWorktree, ReplacedFolder, UndoAttempt, WorktreeLocked,
    cause,
};
use talia_model::{CommandId, Thread, ThreadId};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::feature::{Services, Shared};
use crate::launches::commands_for_link;
use crate::restore_tasks::Again;

const PREFIX: &str = ".replaced-";
/// At most as many random letters and digits end the name of an [`Aside`].
const RANDOM: usize = 8;

// What is in an `Aside`:

/// A file with the id of the thread whose worktree it is.
const THREAD: &str = "thread";
/// A file with the id of the undo that made this. Its next attempt goes on with it.
const REQUEST: &str = "request";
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
/// A new checkout that gave way to [`FOLDER`], and is still as git made it.
const CHECKOUT: &str = "checkout";
/// The same with something else in it: somebody's work, or what a hook made, also
/// where git ignores it. Or before that is known. The server never deletes it.
const CHANGED: &str = "changed";
/// The repositories of the submodules in [`CHANGED`]. Where git has them they go with
/// what it knows of the worktree, at the next prune. Those of a later checkout are in
/// `modules-2` and so on, see [`further`].
const MODULES: &str = "modules";
/// A link to what git knows of the worktree, before that gets our [`LOCK`] and until it
/// is gone again.
const RECORD: &str = "record";
/// In git's file `locked`, which keeps a prune from what git knows of a worktree, with
/// the random part of the name of the [`Aside`] after it. The file of a person has
/// something else in it.
const LOCK: &str = "an undo of talia moves this checkout";
/// Before the random part of the name of an [`Aside`]: a ref on the commit that is
/// checked out in [`CHANGED`], if no branch is. The server never deletes it, and one of
/// another commit gets a further name, see [`further`].
const COMMIT_REFS: &str = "refs/talia/undo/";
/// The name of `.git` in [`CHANGED`]: it names what the repository knows of the
/// worktree, which the next checkout there gets. A commit would land in that.
const GIT_WAS: &str = ".git-was";
/// A file with what git said, once it made a checkout only in part and that waits
/// in its place for the last attempt of the undo.
const FAILED: &str = "failed";
/// The rest of a [`FOLDER`] with an ignored file that differs from the one in the
/// worktree, say an `.env` that a hook wrote anew. Or all of it, when there could be
/// no list of the [`SUPERSEDED`]. The server never deletes it.
const KEPT: &str = "kept";
/// A file with the id of the undo whose message named this to the person as kept.
/// From then on [`FOLDER`] becomes [`KEPT`] and is not deleted.
const TOLD: &str = "told";
/// A file that does the same, once something in [`FOLDER`] was left out of a merge
/// that may be nowhere else: beside a folder of the worktree that cannot be read,
/// or in a repository of its own of which the worktree has another.
const UNSURE: &str = "unsure";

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
    asides(worktree, Some(thread), &[FOLDER, CHECKOUT]).await
}

/// Those of this thread, or of all, that have one of `any`.
async fn asides(
    worktree: &Path,
    thread: Option<&ThreadId>,
    any: &'static [&'static str],
) -> Vec<Aside> {
    let (worktree, thread) = (worktree.to_owned(), thread.map(ThreadId::to_string));
    let find = move || {
        let is_its = |it: SetAside| {
            it.worktree == worktree && thread.as_ref().is_none_or(|thread| it.thread == *thread)
        };
        let beside = worktree.parent().map(fs::read_dir);
        let Some(Ok(beside)) = beside else {
            return Vec::new();
        };
        let beside = beside.flatten().map(|entry| Aside(entry.path()));
        let mut found: Vec<_> = beside
            .filter(|aside| any.iter().any(|name| aside.has(name)))
            .filter(|aside| set_aside(&aside.0).is_some_and(is_its))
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
    fn set(
        worktree: &Path,
        thread: &ThreadId,
        request: &CommandId,
        random: &str,
    ) -> io::Result<Self> {
        let name = worktree.file_name().unwrap_or_default().to_string_lossy();
        let aside = Self(worktree.with_file_name(format!("{PREFIX}{name}-{random}")));
        fs::create_dir(&aside.0)?;
        let moved = fs::write(aside.0.join(THREAD), thread.as_str())
            .and_then(|()| fs::write(aside.0.join(REQUEST), request.as_str()))
            .and_then(|()| fs::rename(worktree, aside.0.join(FOLDER)));
        moved.map(|()| aside.clone()).inspect_err(|_| {
            let _ = aside.remove_if_done();
        })
    }

    fn has(&self, name: &str) -> bool {
        fs::symlink_metadata(self.0.join(name)).is_ok()
            || (name == MODULES && self.has_further_modules())
    }

    /// A person can have deleted the first of them.
    fn has_further_modules(&self) -> bool {
        let is_one = |it: &fs::DirEntry| {
            let name = it.file_name();
            let number = name.to_str().and_then(|name| name.strip_prefix(MODULES));
            let number = number.and_then(|number| number.strip_prefix('-'));
            number.is_some_and(|number| number.parse::<usize>().is_ok())
        };
        all_in(&self.0).is_ok_and(|all| all.iter().any(is_one))
    }

    /// Moves the new checkout from the place of [`FOLDER`]. `clean` is what was in it
    /// when git was asked and it had only git's files: somebody can have worked in it
    /// since, until it was moved. Git is not asked again, because a submodule names
    /// the place where it was.
    fn take_checkout(&self, worktree: &Path, clean: Option<&Listing>) -> io::Result<()> {
        fs::symlink_metadata(self.0.join(FOLDER))?;
        let changed = self.0.join(CHANGED);
        let locked = self.lock(worktree);
        let moved = locked.and_then(|()| unless_gone(fs::rename(worktree, &changed)));
        moved.inspect_err(|_| {
            if let Err(error) = self.unlock() {
                self.warn(Some(&error));
            }
        })?;
        if clean.is_some_and(|clean| listing(&changed).is_ok_and(|now| now == *clean)) {
            fs::rename(changed, self.0.join(CHECKOUT))?;
        }
        Ok(())
    }

    /// Keeps every prune from what git knows of the checkout at `worktree`, until
    /// [`Self::unlock`].
    fn lock(&self, worktree: &Path) -> io::Result<()> {
        let was_at = as_git_writes(worktree);
        let record = git_folder(&worktree.join(".git"), &was_at);
        let Some(record) = record.filter(|record| is_record_of(record, &was_at)) else {
            return Ok(());
        };
        // First, so that a lock can be found after a kill. An earlier one is of a
        // checkout that never came here.
        unless_gone(fs::remove_file(self.0.join(RECORD)))?;
        symlink(&record, self.0.join(RECORD))?;
        let new = record.join("talia-lock");
        write_synced(&new, self.its_lock().as_bytes())?;
        match rename_new(&new, &record.join("locked")) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                if lock_on(&record)?.starts_with(LOCK.as_bytes()) {
                    // For a checkout that never moved, since it is still here.
                    fs::rename(new, record.join("locked"))
                } else {
                    // Of a person: it stays.
                    fs::remove_file(new)
                }
            }
            done => done,
        }
    }

    fn its_lock(&self) -> String {
        format!("{LOCK} {}", self.random())
    }

    /// The end of its name.
    fn random(&self) -> String {
        let name = self.0.file_name().unwrap_or_default().to_string_lossy();
        let random = name.rsplit_once('-').map_or("", |(_, random)| random);
        random.to_owned()
    }

    /// Whether this made the [`LOCK`] there, and not another one, also of a clone.
    fn has_locked(&self, record: &Path) -> io::Result<bool> {
        let lock = lock_on(record)?;
        // Earlier versions did not say which one made it.
        Ok(lock == self.its_lock().as_bytes()
            || (lock == LOCK.as_bytes() && !self.is_one_of_many()?))
    }

    /// Whether another one beside it has a [`RECORD`]. True in doubt.
    fn is_one_of_many(&self) -> io::Result<bool> {
        let name = self.0.file_name().unwrap_or_default().as_bytes();
        let its = name.strip_suffix(self.random().as_bytes()).unwrap_or(name);
        let beside = all_in(self.0.parent().unwrap_or(&self.0))?;
        Ok(beside.iter().any(|it| {
            it.file_name() != OsStr::from_bytes(name)
                && it.file_name().as_bytes().starts_with(its)
                && may_be_there(&it.path().join(RECORD))
        }))
    }

    /// Whether another one says in the [`LOCK`] that it made it.
    fn has_other_locked(&self, record: &Path) -> io::Result<bool> {
        let lock = lock_on(record)?;
        Ok(lock.starts_with(LOCK.as_bytes())
            && lock != LOCK.as_bytes()
            && lock != self.its_lock().as_bytes())
    }

    /// What [`RECORD`] leads to can be on a disk that is away, and a clone can be in its
    /// place: the link stays then.
    fn unlock(&self) -> io::Result<()> {
        let link = self.0.join(RECORD);
        if let Ok(record) = fs::read_link(&link) {
            if !may_be_there(&record) || self.has_other_locked(&record)? {
                return Ok(());
            }
            if self.has_locked(&record)? {
                unless_gone(fs::remove_file(record.join("locked")))?;
            }
        }
        unless_gone(fs::remove_file(link))
    }

    /// Lets [`RECORD`] lead to what the git folder `common` has of the worktree, if the
    /// repository was moved since. A clone can have one of the same name: only the lock
    /// tells them apart. False if nothing but `.git` says where it was, and that is in
    /// another repository: it has to stay as it is until that is back.
    fn follow(&self, common: &Path, worktree: &Path) -> io::Result<bool> {
        let (link, new) = (self.0.join(RECORD), self.0.join("record.new"));
        let Ok(named) = fs::read_link(&link) else {
            let git = self.0.join(CHANGED).join(".git");
            let named = git_folder(&git, &as_git_writes(worktree));
            let named = named.filter(|named| !may_be_there(named));
            let common = fs::canonicalize(common)?;
            return Ok(named.is_none_or(|named| named.starts_with(common)));
        };
        let record = common.join("worktrees");
        let record = record.join(named.file_name().unwrap_or_default());
        if !may_be_there(&named) && self.has_locked(&record)? {
            unless_gone(fs::remove_file(&new))?;
            symlink(record, &new)?;
            fs::rename(new, link)?;
        }
        Ok(true)
    }

    /// Gives [`FOLDER`] its place again, where nothing is.
    fn put_back(&self, worktree: &Path) -> io::Result<()> {
        fs::rename(self.0.join(FOLDER), worktree)?;
        self.remove_if_done()
    }

    /// Whether an earlier attempt of `request` made this and got no further than
    /// the checkout.
    fn waits_for(&self, request: &CommandId) -> bool {
        let further = [MERGED, SUPERSEDED, CHECKOUT, CHANGED, TOLD];
        fs::read_to_string(self.0.join(REQUEST)).is_ok_and(|it| it == request.as_str())
            && self.has(FOLDER)
            && !further.iter().any(|name| self.has(name))
    }

    /// What git still has of the checkout that was at `worktree` and gave way. `None` if
    /// that cannot be told now: then all has to stay as it is, for another look.
    fn attached(&self, worktree: &Path) -> io::Result<Option<Attached>> {
        let (changed, was_at) = (self.0.join(CHANGED), as_git_writes(worktree));
        let link = fs::read_link(self.0.join(RECORD)).ok();
        let git = changed.join(".git");
        let git = match fs::symlink_metadata(&git) {
            // A folder is a repository of its own.
            Ok(kind) => (!kind.is_dir()).then_some(git),
            // Moved away by a person, or done with before.
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            // It may still have to be done.
            Err(error) if link.is_some() => return Err(error),
            Err(_) => None,
        };
        let is_needed = git.is_some() || !self.has(CHECKOUT);
        let named = git.as_ref().and_then(|git| git_folder(git, &was_at));
        let mut record = None;
        if let Some(named) = link.or_else(|| named.clone()).filter(|_| is_needed) {
            let is_its = is_record_of(&named, &was_at)
                || is_record_of(&named, &as_git_writes(&changed))
                || self.has_locked(&named)?;
            if is_its && !self.has_other_locked(&named)? {
                match is_used_at(&named, worktree, &was_at) {
                    Some(true) => {}
                    Some(false) => record = Some(named),
                    None => return Ok(None),
                }
            }
        }
        Ok(Some(Attached {
            git,
            named,
            was_at,
            record,
        }))
    }

    /// Takes [`CHANGED`] from git, see [`GIT_WAS`]. The repositories of its
    /// submodules come here first; the submodules name the place where they were.
    fn detach(&self, attached: Attached) -> io::Result<()> {
        if let Some(record) = &attached.record {
            self.save_modules(&record.join("modules"))?;
        }
        if let Some(git) = attached.git {
            let changed = self.0.join(CHANGED);
            // The submodules name the same, also when it was moved.
            if let Some(named) = attached.named
                && let Err(error) = detach_below(&changed, &attached.was_at, Path::new(""), &named)
            {
                self.warn(Some(&error));
            }
            // Last: with it here all of this is done again.
            fs::rename(git, changed.join(GIT_WAS))?;
        }
        self.unlock()
    }

    /// Under the first name that is free. A copy that was cut off before `from` was gone
    /// has everything that is still there: nothing else is deleted for being saved.
    fn save_modules(&self, from: &Path) -> io::Result<()> {
        // Only this is nothing to save: a file can vanish while the rest is copied.
        if !may_be_there(from) {
            return Ok(());
        }
        for nth in 1.. {
            let to = self.0.join(further(MODULES, nth));
            if !may_be_there(&to) {
                return move_folder(from, &to);
            }
            if is_in(from, &to)? {
                return unless_gone(fs::remove_dir_all(from));
            }
        }
        Ok(())
    }

    /// See [`COMMIT_REFS`].
    fn commit_ref(&self) -> String {
        format!("{COMMIT_REFS}{}", self.random())
    }

    /// Before a message names this as kept.
    fn tell(&self, request: &CommandId) -> io::Result<()> {
        if !self.has(TOLD) {
            write_synced(&self.0.join(TOLD), request.as_str().as_bytes())?;
        }
        Ok(())
    }

    /// Whether the message of another undo has named it.
    fn is_told_by_other(&self, request: &CommandId) -> bool {
        let told = fs::read_to_string(self.0.join(TOLD));
        // Empty: the server was killed before the message.
        told.is_ok_and(|told| !told.is_empty() && told != request.as_str())
    }

    fn merge(&self, worktree: &Path) -> io::Result<()> {
        if self.has(MERGED) {
            return Ok(());
        }
        let folder = self.0.join(FOLDER);
        if self.has(FOLDER) && self.has(TOLD) {
            // In the worktree the undo could delete what the person looks for here.
            fs::rename(&folder, self.0.join(KEPT))?;
        }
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
        let earlier = self.superseded()?;
        let mut superseded = Superseded {
            files: earlier.clone(),
            is_unsure: false,
        };
        superseded.find(&self.0.join(FOLDER), worktree, Path::new(""))?;
        // Of an earlier merge, which was cut off.
        let noted_at = self
            .has(SUPERSEDED)
            .then(|| fs::metadata(&list)?.modified());
        let noted_at = noted_at.transpose()?;
        // What came since, a program can have written after that merge.
        if superseded.is_unsure || (noted_at.is_some() && superseded.files != earlier) {
            write_synced(&self.0.join(UNSURE), b"")?;
        }
        let mut paths = Vec::new();
        for path in &superseded.files {
            push_path(&mut paths, path);
        }
        write_synced(&new, &paths)?;
        if let Some(noted_at) = noted_at {
            // Else what was written since would be older than the list.
            let new = fs::File::options().write(true).open(&new)?;
            new.set_modified(noted_at)?;
            new.sync_all()?;
        }
        fs::rename(new, list)?;
        Ok(superseded.files)
    }

    fn superseded(&self) -> io::Result<BTreeSet<PathBuf>> {
        let known = match fs::read(self.0.join(SUPERSEDED)) {
            Err(error) if error.kind() == ErrorKind::NotFound => Vec::new(),
            known => known?,
        };
        Ok(paths_in(&known).map(Path::to_owned).collect())
    }

    /// Whether a file of [`FOLDER`] is one of the [`SUPERSEDED`], and as it was then. A
    /// merge changes no ctime of those: it does not move them, nor what is in them.
    fn is_as_noted(&self, path: &Path, superseded: &BTreeSet<PathBuf>) -> io::Result<bool> {
        let Some(listed) = path.ancestors().find(|it| superseded.contains(*it)) else {
            return Ok(false);
        };
        let list = fs::metadata(self.0.join(SUPERSEDED))?;
        // A folder that was moved into a listed one brings files that are older.
        for it in path.ancestors().take_while(|it| it.starts_with(listed)) {
            let it = fs::symlink_metadata(self.0.join(FOLDER).join(it))?;
            // The clock has steps: in the same one it may have been written after.
            if (it.ctime(), it.ctime_nsec()) >= (list.mtime(), list.mtime_nsec()) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The files here that are not the same in the worktree, as git reads a list
    /// of paths. `None` if one of them is not as the merge left it: a program that
    /// runs in the folder wrote it since.
    fn others(&self, worktree: &Path) -> io::Result<Option<Vec<u8>>> {
        let mut others = Vec::new();
        if self.has(FOLDER) {
            find_others(&self.0.join(FOLDER), worktree, Path::new(""), &mut others)?;
        }
        let superseded = self.superseded()?;
        for path in paths_in(&others) {
            if !self.is_as_noted(path, &superseded)? {
                return Ok(None);
            }
        }
        Ok(Some(others))
    }

    /// Whether [`FOLDER`] is not to be deleted, whatever its files are.
    fn is_spared(&self) -> bool {
        (self.has(TOLD) || self.has(UNSURE)) && has_files(&self.0.join(FOLDER)).unwrap_or(true)
    }

    fn drop_folder(&self, keeps: bool) -> io::Result<()> {
        let folder = self.0.join(FOLDER);
        // Asked again: it can have been named meanwhile.
        unless_gone(if keeps || self.is_spared() {
            fs::rename(folder, self.0.join(KEPT))
        } else {
            fs::remove_dir_all(folder)
        })?;
        self.remove_if_done()
    }

    /// Removes what nobody needs once [`FOLDER`] is not here any more.
    fn remove_if_done(&self) -> io::Result<()> {
        if self.has(RECORD) {
            // What only git has could not be saved yet, and this says where it is.
            self.warn(None);
            return Ok(());
        }
        unless_gone(fs::remove_dir_all(self.0.join(CHECKOUT)))?;
        for file in [MERGED, SUPERSEDED, UNSURE, REQUEST, FAILED] {
            unless_gone(fs::remove_file(self.0.join(file)))?;
        }
        // The last can be all there is, if a person took the checkout away.
        if [KEPT, CHANGED, MODULES].iter().any(|name| self.has(name)) {
            self.warn(None);
            return Ok(());
        }
        unless_gone(fs::remove_file(self.0.join(TOLD)))?;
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

fn paths_in(paths: &[u8]) -> impl Iterator<Item = &Path> {
    let paths = paths.split(|byte| *byte == 0).filter(|it| !it.is_empty());
    paths.map(|it| Path::new(OsStr::from_bytes(it)))
}

/// What is in a folder: of a file also what tells one that was written since.
type Listing = BTreeMap<PathBuf, Option<[i128; 5]>>;

fn listing(folder: &Path) -> io::Result<Listing> {
    let (mut all, mut folders) = (Listing::new(), vec![PathBuf::new()]);
    while let Some(below) = folders.pop() {
        for entry in all_in(&folder.join(&below))? {
            let (path, kind) = (below.join(entry.file_name()), entry.metadata()?);
            let is_dir = kind.is_dir();
            let time = |seconds: i64, nanos: i64| (i128::from(seconds) << 32) | i128::from(nanos);
            let file = [
                kind.ino().into(),
                kind.len().into(),
                kind.mode().into(),
                time(kind.mtime(), kind.mtime_nsec()),
                time(kind.ctime(), kind.ctime_nsec()),
            ];
            all.insert(path.clone(), (!is_dir).then_some(file));
            folders.extend(is_dir.then_some(path));
        }
    }
    Ok(all)
}

/// A rename that replaces nothing.
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        // Not on every filesystem. A plain rename of a folder replaces no more than
        // an empty one.
        Err(Errno::INVAL | Errno::NOSYS | Errno::NOTSUP) => link_new(from, to),
        done => Ok(done?),
    }
}

fn link_new(from: &Path, to: &Path) -> io::Result<()> {
    if fs::symlink_metadata(from)?.is_dir() {
        return fs::rename(from, to);
    }
    fs::hard_link(from, to)?;
    fs::remove_file(from)
}

/// The `nth` name for the same thing, from 1: what has the earlier ones stays.
fn further(name: &str, nth: usize) -> String {
    match nth {
        1 => name.to_owned(),
        _ => format!("{name}-{nth}"),
    }
}

/// Whether a copy, as [`copy_folder`] makes it, has all of the folder.
fn is_in(folder: &Path, copy: &Path) -> io::Result<bool> {
    for entry in all_in(folder)? {
        let (kind, its) = (entry.file_type()?, copy.join(entry.file_name()));
        let is_in = if kind.is_dir() {
            fs::symlink_metadata(&its).is_ok_and(|its| its.is_dir()) && is_in(&entry.path(), &its)?
        } else {
            !(kind.is_file() || kind.is_symlink()) || is_same(&entry.path(), &its).unwrap_or(false)
        };
        if !is_in {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The repository can be on another disk than its worktrees. A copy has its name
/// once it is whole. `to` is not there.
fn move_folder(from: &Path, to: &Path) -> io::Result<()> {
    match fs::rename(from, to) {
        Err(error) if error.kind() == ErrorKind::CrossesDevices => copy_whole(from, to),
        done => done,
    }
}

fn copy_whole(from: &Path, to: &Path) -> io::Result<()> {
    let part = to.with_extension("part");
    unless_gone(fs::remove_dir_all(&part))?;
    copy_folder(from, &part)?;
    fs::rename(part, to)?;
    // Before the source goes.
    sync(to.parent().unwrap_or(to))?;
    unless_gone(fs::remove_dir_all(from))
}

/// Without sockets and pipes: nothing is in them, and to open one can take forever.
fn copy_folder(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir(to)?;
    for entry in all_in(from)? {
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_folder(&source, &target)?;
        } else if kind.is_symlink() {
            symlink(fs::read_link(source)?, target)?;
        } else if kind.is_file() {
            fs::copy(source, &target)?;
            sync(&target)?;
        }
    }
    sync(to)
}

fn sync(path: &Path) -> io::Result<()> {
    fs::File::open(path)?.sync_all()
}

fn write_synced(file: &Path, contents: &[u8]) -> io::Result<()> {
    let mut file = fs::File::create(file)?;
    file.write_all(contents)?;
    file.sync_all()
}

/// True in doubt.
fn may_be_there(path: &Path) -> bool {
    !fs::symlink_metadata(path).is_err_and(|error| error.kind() == ErrorKind::NotFound)
}

/// Whether anything but folders is in it.
fn has_files(folder: &Path) -> io::Result<bool> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() || has_files(&entry.path())? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn all_in(folder: &Path) -> io::Result<Vec<fs::DirEntry>> {
    fs::read_dir(folder)?.collect()
}

/// What a file `.git` that was in the folder `was_in` names.
fn git_folder(file: &Path, was_in: &Path) -> Option<PathBuf> {
    let named = fs::read_to_string(file).ok()?;
    let named = named
        .strip_prefix("gitdir: ")?
        .trim_end_matches(['\r', '\n']);
    (!named.is_empty()).then(|| resolve_path(was_in, named))
}

const ABSOLUTE: &str = "--path-format=absolute";

/// What git said to [`ABSOLUTE`] `--git-common-dir`. Before 2.31 it does not know the first
/// and prints that back, and the path can be relative to `repository`.
fn common_dir_in(said: &str, repository: &Path) -> PathBuf {
    let said = said.strip_suffix('\n').unwrap_or(said);
    let old = said.strip_prefix(ABSOLUTE);
    let old = old.and_then(|said| said.strip_prefix('\n'));
    old.map_or_else(|| said.into(), |old| resolve_path(repository, old))
}

/// A worktree whose folder may be gone, as git writes its path.
pub(crate) fn as_git_writes(worktree: &Path) -> PathBuf {
    let parent = worktree.parent().map(fs::canonicalize);
    match (parent, worktree.file_name()) {
        (Some(Ok(parent)), Some(name)) => parent.join(name),
        _ => worktree.to_owned(),
    }
}

/// Whether git has there what it knows of the worktree at `was_at`. Git can have
/// written its path before a folder above it became a link.
pub(crate) fn is_record_of(record: &Path, was_at: &Path) -> bool {
    let names = fs::read_to_string(record.join("gitdir"));
    let names = names.map(|names| resolve_path(record, names.trim_end_matches('\n')));
    names.is_ok_and(|names| {
        names == was_at.join(".git") || names.parent().map(as_git_writes).as_deref() == Some(was_at)
    })
}

/// Whether a checkout is at `worktree` that has this record. `None` if its `.git` is
/// there and does not say, as a folder or one that cannot be read.
fn is_used_at(record: &Path, worktree: &Path, was_at: &Path) -> Option<bool> {
    let git = worktree.join(".git");
    if !may_be_there(&git) {
        return Some(false);
    }
    let real = |path: &Path| fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    git_folder(&git, was_at).map(|named| real(&named) == real(record))
}

/// Empty if there is none.
fn lock_on(record: &Path) -> io::Result<Vec<u8>> {
    match fs::read(record.join("locked")) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        lock => lock,
    }
}

/// What the git folder `common` has of the worktree, if a [`LOCK`] is on that.
fn locked_record(common: &Path, worktree: &Path) -> Option<PathBuf> {
    let was_at = as_git_writes(worktree);
    let records = all_in(&common.join("worktrees")).ok()?;
    let mut records = records.iter().map(fs::DirEntry::path);
    records.find(|it| {
        let is_ours = lock_on(it).is_ok_and(|lock| lock.starts_with(LOCK.as_bytes()));
        is_ours && is_record_of(it, &was_at)
    })
}

/// For a shell.
pub(crate) fn quoted(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', r"'\''"))
}

/// See [`Aside::attached`].
struct Attached {
    /// In [`CHANGED`], and what it names.
    git: Option<PathBuf>,
    named: Option<PathBuf>,
    was_at: PathBuf,
    /// Where git has what it knows of the worktree. `None` when that is gone, or is of
    /// a worktree made since, which got the same.
    record: Option<PathBuf>,
}

/// Renames each `.git` below that names something in the git folder `of`. What
/// cannot be renamed does not keep the rest from it.
fn detach_below(changed: &Path, was_at: &Path, below: &Path, of: &Path) -> io::Result<()> {
    let mut all = Ok(());
    for entry in all_in(&changed.join(below))? {
        let path = below.join(entry.file_name());
        let kind = entry.file_type()?;
        let done = if kind.is_dir() && entry.file_name() != ".git" {
            detach_below(changed, was_at, &path, of)
        } else if below.as_os_str().is_empty() || entry.file_name() != ".git" {
            Ok(())
        } else {
            let names = git_folder(&entry.path(), &was_at.join(below));
            match names.is_some_and(|names| names.starts_with(of)) {
                true => fs::rename(entry.path(), entry.path().with_file_name(GIT_WAS)),
                false => Ok(()),
            }
        };
        all = all.and(done);
    }
    all
}

/// The files, and the folders that a merge leaves out as a whole.
struct Superseded {
    files: BTreeSet<PathBuf>,
    /// Among them is one that may have files which are nowhere else.
    is_unsure: bool,
}

impl Superseded {
    /// Adds the files `below` of which `to` has another version. A folder that
    /// cannot be read may have one of everything that `to` has there.
    fn find(&mut self, from: &Path, to: &Path, below: &Path) -> io::Result<()> {
        let Ok(entries) = all_in(&from.join(below)) else {
            return self.add_all(to, below);
        };
        for entry in entries {
            let path = below.join(entry.file_name());
            match fs::symlink_metadata(to.join(&path)) {
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(_) => self.leave_out(path),
                Ok(there) if there.is_dir() && entry.file_type()?.is_dir() => {
                    if has_two_repositories(&from.join(&path), &to.join(&path)) {
                        self.leave_out(path);
                    } else {
                        self.find(from, to, &path)?;
                    }
                }
                Ok(_) => {
                    self.files.insert(path);
                }
            }
        }
        Ok(())
    }

    fn add_all(&mut self, to: &Path, below: &Path) -> io::Result<()> {
        let Ok(entries) = all_in(&to.join(below)) else {
            self.leave_out(below.to_owned());
            return Ok(());
        };
        for entry in entries {
            let path = below.join(entry.file_name());
            if entry.file_type()?.is_dir() {
                self.add_all(to, &path)?;
            } else {
                self.files.insert(path);
            }
        }
        Ok(())
    }

    fn leave_out(&mut self, path: PathBuf) {
        self.is_unsure = true;
        self.files.insert(path);
    }
}

/// Merged file by file, two repositories are none. Two files `.git` that name the
/// same one, as in a submodule, are no reason.
fn has_two_repositories(one: &Path, other: &Path) -> bool {
    let (one, other) = (one.join(".git"), other.join(".git"));
    may_be_there(&one) && may_be_there(&other) && !is_same(&one, &other).unwrap_or(false)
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
    match fs::symlink_metadata(to.join(path)) {
        Err(error) if error.kind() == ErrorKind::NotFound => {
            move_new(from, to, path, is_dir, superseded)
        }
        Err(error) => Err(error),
        Ok(there) if there.is_dir() && is_dir => move_missing(from, to, path, superseded),
        Ok(_) => Ok(()),
    }
}

/// Where nothing was a moment ago.
fn move_new(
    from: &Path,
    to: &Path,
    path: &Path,
    is_dir: bool,
    superseded: &BTreeSet<PathBuf>,
) -> io::Result<()> {
    let (source, target) = (from.join(path), to.join(path));
    // What is in a folder comes right after it.
    let after = (Bound::Excluded(path), Bound::Unbounded);
    let next = superseded.range::<Path, _>(after).next();
    let is_made = is_dir && next.is_some_and(|next| next.starts_with(path));
    let arrived = if is_made {
        // The undo deleted the folder with these files in it.
        fs::DirBuilder::new().mode(0o700).create(&target)
    } else {
        rename_new(&source, &target)
    };
    match arrived {
        // The agent made it meanwhile.
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {
            return move_if_missing(from, to, path, is_dir, superseded);
        }
        arrived => arrived?,
    }
    if !is_made {
        return Ok(());
    }
    let moved = move_missing(from, to, path, superseded);
    // It stays if anything came.
    if fs::remove_dir(&target).is_err() {
        let mode = fs::metadata(source)?.permissions().mode();
        fs::set_permissions(target, fs::Permissions::from_mode(mode | 0o700))?;
    }
    moved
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

/// The worktrees whose folder goes back just now.
pub(crate) type GivingBack = Arc<watch::Sender<Vec<PathBuf>>>;

/// Until dropped, a folder goes back to the worktree.
struct GoingBack {
    all: GivingBack,
    worktree: PathBuf,
}

impl GoingBack {
    fn new(all: &GivingBack, worktree: &Path) -> Self {
        all.send_modify(|all| all.push(worktree.to_owned()));
        Self {
            all: Arc::clone(all),
            worktree: worktree.to_owned(),
        }
    }
}

impl Drop for GoingBack {
    fn drop(&mut self) {
        self.all.send_modify(|all| {
            if let Some(at) = all.iter().position(|it| *it == self.worktree) {
                all.swap_remove(at);
            }
        });
    }
}

/// Where an undo makes a worktree again.
struct Place {
    worktree: PathBuf,
    git: GitDriver,
    /// Until every folder is where it belongs.
    _lease: Option<Arc<FolderLease>>,
    giving_back: GivingBack,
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
            main_keeps: false,
        };
        let submodules = self.git.submodules(&real, count).await;
        Ok(matches!(submodules, SubmoduleWork::Clean(_)))
    }

    /// With `next`, another attempt of the undo comes, and gets a checkout that has
    /// more than git's files as it is: every attempt would leave one otherwise,
    /// with all that a hook installs in it.
    async fn put_back(self: Arc<Self>, aside: Aside, next: Option<ForNext>) {
        let before = Arc::clone(&self).block(|place| listing(&place.worktree));
        let before = before.await.and_then(Result::ok);
        let is_clean = self.is_clean().await;
        let its = aside.clone();
        let take = move |place: &Self| {
            if let Some(next) = next.filter(|_| !is_clean) {
                match next.leave(&its) {
                    Ok(()) => return Ok(false),
                    Err(error) => its.warn(Some(&error)),
                }
            }
            let clean = before.as_ref().filter(|_| is_clean);
            its.take_checkout(&place.worktree, clean).map(|()| true)
        };
        match Arc::clone(&self).block(take).await {
            Some(Ok(true)) => {}
            Some(Ok(false)) | None => return aside.warn(None),
            Some(Err(error)) => return aside.warn(Some(&error)),
        }
        // The next undo tries this again before git forgets anything.
        if let Err(error) = detach(&self.git, &aside, &self.worktree).await {
            aside.warn(Some(&io::Error::other(error.to_string())));
        }
        let put_back = move |place: &Self| {
            let done = aside.put_back(&place.worktree);
            done.unwrap_or_else(|error| aside.warn(Some(&error)));
        };
        self.block(put_back).await;
    }

    /// Removes what is left of a folder that was merged.
    async fn finish(self: Arc<Self>, aside: Aside) -> io::Result<()> {
        if !aside.has(MERGED) {
            aside.warn(None);
            return Ok(());
        }
        let (of, again) = (aside.clone(), aside.clone());
        // None of them when it is kept anyway.
        let others = Arc::clone(&self).block(move |place| match of.is_spared() {
            true => Ok(Some(Vec::new())),
            false => of.others(&place.worktree),
        });
        let others = others
            .await
            .unwrap_or_else(|| Err(ErrorKind::Other.into()))?;
        let keeps = match &others {
            Some(others) => !others.is_empty() && self.has_ignored(others).await,
            None => true,
        };
        let dropped = self.block(move |place| {
            // Written while git was asked.
            let is_new = || again.others(&place.worktree).map(|now| now != others);
            let keeps = keeps || (!again.is_spared() && is_new()?);
            aside.drop_folder(keeps)
        });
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

/// Takes [`CHANGED`] of `aside`, which was at `worktree`, from git, with all that is
/// only in there. Until this has worked our [`LOCK`] keeps git from forgetting it.
async fn detach(git: &GitDriver, aside: &Aside, worktree: &Path) -> Result<(), Cause> {
    let (its, was_at) = (aside.clone(), worktree.to_owned());
    let look = tokio::task::spawn_blocking(move || its.attached(&was_at));
    let Some(attached) = look.await.map_err(cause)?.map_err(cause)? else {
        return Ok(());
    };
    if let Some(record) = &attached.record
        && let Head::Commit(commit) = head_of(git, record).await?
    {
        save_commit(git, record, &aside.commit_ref(), &commit).await?;
    }
    let its = aside.clone();
    let detach = tokio::task::spawn_blocking(move || its.detach(attached));
    detach.await.map_err(cause)?.map_err(cause)
}

/// Under the first name that is free or has it already.
async fn save_commit(
    git: &GitDriver,
    record: &Path,
    name: &str,
    commit: &str,
) -> Result<(), Cause> {
    // Lets git refuse to replace anything.
    let nothing = "0".repeat(commit.len());
    for nth in 1.. {
        let name = further(name, nth);
        let made = run_in(git, record, &["update-ref", &name, commit, &nothing]).await?;
        if made.exit_code == 0 {
            break;
        }
        let there = run_in(git, record, &["rev-parse", "-q", "--verify", &name]).await?;
        match there.exit_code {
            0 if there.stdout.trim() == commit => break,
            0 => {}
            _ => return said(made).map(drop),
        }
    }
    Ok(())
}

/// Runs git with what it has of a worktree, whose folder may be gone.
async fn run_in(git: &GitDriver, record: &Path, args: &[&str]) -> Result<Done, Cause> {
    let mut at = OsString::from("--git-dir=");
    at.push(record);
    let args = iter::once(&*at).chain(args.iter().map(OsStr::new));
    let ran = Invoke::new("CheckpointRollback.keepCommit", record, args);
    git.run(ran.allow_failure()).await.map_err(cause)
}

fn said(ran: Done) -> Result<String, Cause> {
    match ran.exit_code {
        0 => Ok(ran.stdout.trim().to_owned()),
        _ => Err(cause(ran.stderr.trim().to_owned())),
    }
}

/// What is checked out in a worktree.
enum Head {
    Branch,
    Commit(String),
}

async fn head_of(git: &GitDriver, record: &Path) -> Result<Head, Cause> {
    let branch = run_in(git, record, &["symbolic-ref", "-q", "HEAD"]).await?;
    if branch.exit_code != 1 {
        return said(branch).map(|_| Head::Branch);
    }
    let commit = run_in(git, record, &["rev-parse", "--verify", "HEAD"]).await?;
    said(commit).map(Head::Commit)
}

/// What the next attempt of an undo has to know.
#[derive(Default)]
struct ForNext {
    /// Why git made the checkout only in part.
    failed: Option<String>,
}

impl ForNext {
    fn leave(self, aside: &Aside) -> io::Result<()> {
        match self.failed {
            Some(why) => fs::write(aside.0.join(FAILED), why),
            None => Ok(()),
        }
    }
}

/// See [`ReplacedFolder`].
struct Replaced {
    place: Arc<Place>,
    /// Set aside by this undo, until it is merged.
    own: Option<Aside>,
    /// If there is another attempt.
    next: Option<ForNext>,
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
                let going_back = GoingBack::new(&self.place.giving_back, &self.place.worktree);
                let put_back = Arc::clone(&self.place).put_back(own, self.next.take());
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
        } else if restores_files && self.unfinished_in(worktree).await.is_some() {
            // Refused when it is to be made again.
            MissingWorktree::SetAside
        } else {
            return None;
        };
        let is_its = !self.is_task_folder(path.as_str()).await
            && self.is_managed_worktree(path.as_str()).await
            && self.project(&thread.project_id).await.is_some();
        is_its.then_some(missing)
    }

    /// See [`WorktreeRestore::kept_by_undos`](talia_kernel::WorktreeRestore). Waits
    /// for a folder that goes back just now.
    pub(crate) async fn kept_by_undos(
        &self,
        thread: &Thread,
        request_id: &CommandId,
        only_new: bool,
        most: usize,
    ) -> KeptByUndos {
        let Some(path) = &thread.worktree_path else {
            return KeptByUndos::default();
        };
        let worktree = Path::new(path.as_str());
        let mut giving_back = self.giving_back.subscribe();
        let is_done = |all: &Vec<PathBuf>| !all.iter().any(|it| it == worktree);
        drop(giving_back.wait_for(is_done).await);
        let kept = asides(
            worktree,
            Some(&thread.id),
            &[FOLDER, KEPT, CHANGED, MODULES],
        )
        .await;
        let request_id = request_id.clone();
        let tell = move || {
            let (known, mut kept): (Vec<_>, Vec<_>) =
                { kept.into_iter() }.partition(|aside| aside.is_told_by_other(&request_id));
            if !only_new {
                kept.extend(known);
            }
            let mut found = KeptByUndos::default();
            for aside in kept {
                if found.named.len() == most {
                    found.more += 1;
                    continue;
                }
                match aside.tell(&request_id) {
                    // The next undo may delete it. Nothing deletes the others.
                    Err(error) if aside.has(FOLDER) => aside.warn(Some(&error)),
                    _ => found.named.push(aside.0.to_string_lossy().into_owned()),
                }
            }
            found
        };
        tokio::task::spawn_blocking(tell).await.unwrap_or_default()
    }

    /// To be done before a checkout is made at `worktree`: the server can have been
    /// killed before it was. Also for other threads, whose lock would be in the way.
    pub(crate) async fn detach_changed(
        &self,
        repository: &Path,
        worktree: &Path,
    ) -> Result<(), Cause> {
        let asides = asides(worktree, None, &[CHANGED, RECORD]).await;
        if asides.is_empty() {
            return Ok(());
        }
        // If its disk is away, what is there would look as if it were gone.
        let common = self.git_folder_of(repository).await?;
        for aside in asides {
            let (its, common, was_at) = (aside.clone(), common.clone(), worktree.to_owned());
            let follow = tokio::task::spawn_blocking(move || its.follow(&common, &was_at));
            let detached = match follow.await.map_err(cause)? {
                Ok(true) => detach(&self.workflow.git, &aside, worktree).await,
                Ok(false) => Ok(()),
                Err(error) => Err(cause(error)),
            };
            detached.map_err(|error| {
                let aside = aside.0.display();
                cause(format!(
                    "what is only in {aside} could not be saved: {error}"
                ))
            })?;
        }
        Ok(())
    }

    /// The one that all worktrees of `repository` share.
    pub(crate) async fn git_folder_of(&self, repository: &Path) -> Result<PathBuf, Cause> {
        let args = ["rev-parse", ABSOLUTE, "--git-common-dir"];
        let common = Invoke::new("CheckpointRollback.commonDir", repository, args);
        let common = self.workflow.git.run(common).await.map_err(cause)?;
        Ok(common_dir_in(&common.stdout, repository))
    }

    /// What to say of `error`, with which git made no checkout at `worktree`: git only
    /// names a lock. An [`Aside`] for our [`LOCK`] would have been found before.
    pub(crate) async fn why_not_made(
        &self,
        repository: &Path,
        worktree: &Path,
        error: Cause,
    ) -> Cause {
        let Ok(common) = self.git_folder_of(repository).await else {
            return error;
        };
        let its = worktree.to_owned();
        let locked = tokio::task::spawn_blocking(move || locked_record(&common, &its)).await;
        let Ok(Some(record)) = locked else {
            return error;
        };
        let repository = quoted(repository);
        let mut keep = String::new();
        match head_of(&self.workflow.git, &record).await {
            Ok(Head::Branch) => {}
            Ok(Head::Commit(commit)) => keep.push_str(&format!(
                " Commits that were made there without a branch would be lost, so keep them \
                 first: `git -C {repository} branch rescued {commit}`."
            )),
            Err(error) => keep.push_str(&format!(
                " Commits that were made there without a branch would be lost, and git cannot \
                 say whether there are any: {error}."
            )),
        }
        let modules = record.join("modules");
        if tokio::fs::try_exists(&modules).await.unwrap_or(true) {
            keep.push_str(&format!(
                " What was only in its submodules, such as branches and stashes, would be lost \
                 too: copy {} first.",
                quoted(&modules)
            ));
        }
        let name = worktree.file_name().unwrap_or_default().display();
        cause(WorktreeLocked(format!(
            "An earlier undo in the worktree {} was cut off, and the folder \
             {PREFIX}{name}-… with what it set aside was not found beside it or cannot be \
             read. Nothing was changed. If that folder was moved or its disk is away, bring \
             it back and try again. Only if it is really gone, unlock the worktree; git then \
             deletes what it still has of that checkout.{keep} To unlock it: \
             `git -C {repository} worktree unlock {}`.",
            worktree.display(),
            quoted(worktree)
        )))
    }

    async fn check_out_for_undo(
        &self,
        thread: &Thread,
        missing: MissingWorktree,
        lease: Option<Arc<FolderLease>>,
        attempt: UndoAttempt,
        (git, stop): (&GitDriver, &CancellationToken),
    ) -> Result<Option<Replaced>, Cause> {
        let (Some(path), Some(branch)) = (&thread.worktree_path, &thread.branch) else {
            return Ok(None);
        };
        if let MissingWorktree::OfTask { .. } = missing {
            if let Some(folder) = self.task_over(path.as_str()).await {
                let commands = commands_for_link(thread);
                let made = self.restore_checkouts(&folder, branch, commands, git, Again::ForUndo);
                made.await.map_err(cause)?;
            }
            return Ok(None);
        }
        let Some(project) = self.project(&thread.project_id).await else {
            return Ok(None);
        };
        let worktree = PathBuf::from(path.as_str());
        let root = Path::new(&project.workspace_root);
        let unfinished = match self.unfinished_in(&worktree).await {
            None => self.unfinished_gone(root, &worktree).await,
            found => found,
        };
        if let Some(why) = unfinished {
            return Err(cause(WorktreeLocked(why)));
        }
        self.detach_changed(Path::new(&project.workspace_root), &worktree)
            .await?;
        let mut asides = earlier_asides(&worktree, &thread.id).await;
        let request = attempt.request_id;
        let mut own = None;
        if missing != MissingWorktree::Leftover
            && let Some(at) = asides.iter().position(|it| it.waits_for(&request))
        {
            own = Some(asides.remove(at));
        }
        let mut replaced = Replaced {
            asides,
            own,
            next: attempt.will_retry.then(ForNext::default),
            place: Arc::new(Place {
                worktree: worktree.clone(),
                // Without the stop of the caller: a folder goes back after that.
                git: self.workflow.git.clone(),
                _lease: lease,
                giving_back: Arc::clone(&self.giving_back),
            }),
        };
        let own = replaced.own.clone();
        let is_there = missing == MissingWorktree::SetAside;
        let look = move || {
            let failed = own?.0.join(FAILED);
            if !is_there {
                // Of a checkout that is gone.
                let _ = fs::remove_file(&failed);
            }
            fs::read_to_string(failed).ok()
        };
        let failure = tokio::task::spawn_blocking(look).await.map_err(cause)?;
        if is_there {
            if let Some(why) = failure {
                if let Some(next) = &mut replaced.next {
                    next.failed = Some(why.clone());
                }
                return Err(cause(why));
            }
        } else {
            tracing::warn!(thread = %thread.id, worktree = %path, %branch, ?missing, "recreating the worktree of an undo");
            let repository = &project.workspace_root;
            self.can_check_out(repository, path, branch, git).await?;
            if missing == MissingWorktree::Leftover {
                let random = self.env.uuids.v4();
                let random = random.chars().filter(|it| *it != '-');
                let random: String = random.take(RANDOM).collect();
                let (worktree, thread) = (worktree.clone(), thread.id.clone());
                let set = move || Aside::set(&worktree, &thread, &request, &random);
                let set = tokio::task::spawn_blocking(set).await.map_err(cause)?;
                replaced.own = Some(set.map_err(cause)?);
            }
            // What was set aside goes back when this fails.
            let made = self.check_out_branch(repository, path, branch, git).await;
            if let Err(error) = made {
                if stop.is_cancelled() {
                    // Not git's fault: the next attempt makes another.
                    replaced.next = None;
                } else if let Some(next) = &mut replaced.next {
                    next.failed = Some(error.to_string());
                }
                return Err(error);
            }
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
        match git.create_worktree(&request, &settings, None).await {
            Ok(_) => Ok(()),
            Err(error) => {
                let worktree = Path::new(worktree);
                Err(self.why_not_made(cwd, worktree, cause(error)).await)
            }
        }
    }
}

impl Shared {
    /// A caller that goes away ends git; what was set aside goes back then too.
    pub(crate) async fn make_again(
        &self,
        thread: &Thread,
        missing: MissingWorktree,
        lease: Option<Arc<FolderLease>>,
        attempt: UndoAttempt,
    ) -> Result<Option<Box<dyn ReplacedFolder>>, Cause> {
        let (services, thread) = (self.clone(), thread.clone());
        let stop = CancellationToken::new();
        let _stopping = stop.clone().drop_guard();
        let made = tokio::spawn(async move {
            let services = services.get();
            let git = services.workflow.git.with_cancel(stop.clone());
            // Also without a folder set aside the lease lasts until git is done.
            let _lease = lease.clone();
            services
                .check_out_for_undo(&thread, missing, lease, attempt, (&git, &stop))
                .await
        });
        let replaced = made.await.map_err(cause)??;
        Ok(replaced.map(|replaced| Box::new(replaced) as Box<dyn ReplacedFolder>))
    }
}

#[cfg(test)]
mod tests;
