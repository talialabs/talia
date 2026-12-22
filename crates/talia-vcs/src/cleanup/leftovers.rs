//! What a removal leaves behind when it ends half-way: git's metadata of a
//! worktree that is gone (`noteLeftover` and `retryLeftovers` of
//! `storageCleanup.ts`), and files that were moved aside when the server was
//! killed. It is written down right before a folder moves, when every check has
//! passed, and finished by the next sweep. Whatever changed since is left alone.

use std::io::{self, ErrorKind};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use talia_git::{
    Aside, Removing, delete_aside, is_home_in_worktree, look_aside, put_back, resolve_path,
};
use talia_kernel::{Cause, FinishedRemoval, Finishing, cause};
use tokio::sync::Mutex;

use crate::at_risk::occupied;
use crate::feature::Services;
use crate::restore::real_location;
use crate::tasks::store;

/// Which file or folder it is, also when another has its name or number later:
/// device, inode and birth in nanoseconds, where the file system knows it. As
/// text, since JSON numbers would be rounded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Identity(String);

/// A worktree as it was right before its removal.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Seen {
    folder: Identity,
    metadata: Identity,
    head: String,
    index: Option<(i64, i64, u64)>,
}

/// As in upstream's file, with more added. A note without that is not this
/// server's and stays.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Note {
    #[serde(rename = "adminDir")]
    metadata: PathBuf,
    /// What the report says of the removal.
    entry: Value,
    mine: Option<Mine>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Mine {
    /// The worktree's real path.
    path: PathBuf,
    aside: PathBuf,
    seen: Seen,
    /// All files are gone or [`Aside::Whole`]. Else a worktree that is not in
    /// its place may have been moved by the user.
    #[serde(rename = "filesGone")]
    files_gone: bool,
}

impl Note {
    fn is_of(&self, aside: &Path) -> bool {
        self.mine.as_ref().is_some_and(|mine| mine.aside == aside)
    }
}

pub(crate) struct Leftovers {
    file: PathBuf,
    one: Mutex<()>,
}

impl Leftovers {
    pub fn new(state: &Path) -> Self {
        Self {
            file: state.join("storage-cleanup-leftovers.json"),
            one: Mutex::new(()),
        }
    }

    /// Only a missing file is empty: one that cannot be read may hold notes.
    async fn read(&self) -> io::Result<Vec<Note>> {
        let failed = |error: io::Error| {
            io::Error::new(error.kind(), format!("{}: {error}", self.file.display()))
        };
        match tokio::fs::read(&self.file).await {
            Ok(text) => serde_json::from_slice(&text).map_err(|error| failed(error.into())),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(failed(error)),
        }
    }

    async fn change(&self, change: impl FnOnce(&mut Vec<Note>)) -> io::Result<()> {
        let _one = self.one.lock().await;
        let mut notes = self.read().await?;
        change(&mut notes);
        if notes.is_empty() {
            return match tokio::fs::remove_file(&self.file).await {
                Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            };
        }
        let text = talia_json::to_string_pretty(&notes).map_err(io::Error::other)?;
        let next = self.file.with_extension("json.next");
        tokio::fs::write(&next, text + "\n").await?;
        tokio::fs::rename(&next, &self.file).await
    }

    async fn forget(&self, aside: &Path) -> io::Result<()> {
        let forget = |notes: &mut Vec<Note>| notes.retain(|note| !note.is_of(aside));
        self.change(forget).await
    }

    async fn files_are_gone(&self, aside: &Path) -> io::Result<()> {
        let mark = |notes: &mut Vec<Note>| {
            let notes = notes.iter_mut().filter(|note| note.is_of(aside));
            for mine in notes.filter_map(|note| note.mine.as_mut()) {
                mine.files_gone = true;
            }
        };
        self.change(mark).await
    }
}

/// `None` when nothing is there. Of a link itself.
fn identity(path: &Path) -> io::Result<Option<Identity>> {
    let found = match std::fs::symlink_metadata(path) {
        Ok(found) => found,
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let born = found.created().ok();
    let born = born.and_then(|at| at.duration_since(UNIX_EPOCH).ok());
    let born = born.map_or_else(|| "?".to_owned(), |at| at.as_nanos().to_string());
    let (device, inode) = (found.dev(), found.ino());
    Ok(Some(Identity(format!("{device}:{inode}:{born}"))))
}

fn if_there<T>(found: io::Result<T>) -> io::Result<Option<T>> {
    match found {
        Ok(found) => Ok(Some(found)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn index_of(metadata: &Path) -> io::Result<Option<(i64, i64, u64)>> {
    let index = if_there(std::fs::symlink_metadata(metadata.join("index")))?;
    Ok(index.map(|it| (it.mtime(), it.mtime_nsec(), it.size())))
}

fn look(folder: &Path, metadata: &Path) -> io::Result<Seen> {
    let there = |path: &Path| identity(path)?.ok_or_else(|| io::Error::from(ErrorKind::NotFound));
    Ok(Seen {
        folder: there(folder)?,
        metadata: there(metadata)?,
        head: std::fs::read_to_string(metadata.join("HEAD"))?,
        index: index_of(metadata)?,
    })
}

/// What is left to do.
enum Step {
    Nothing,
    /// The server ended while files moved.
    PutBack,
    /// All files had been moved.
    Delete {
        aside: bool,
        metadata: bool,
    },
    Stay(String),
}

/// `path` in the entry of a report.
pub(crate) fn entry_at(entry: &Value, path: &str) -> Value {
    let mut entry = entry.clone();
    if let Value::Object(fields) = &mut entry {
        fields.insert("path".to_owned(), path.into());
    }
    entry
}

impl Services {
    /// `folder` is a real path, and its removal begins now.
    pub(super) async fn note_removal(
        &self,
        folder: &Path,
        removing: &Removing,
        entry: &Value,
    ) -> io::Result<()> {
        let metadata = &removing.metadata;
        if !is_of_a_linked_worktree(metadata) {
            return Err(io::Error::other("not a linked worktree"));
        }
        let note = Note {
            metadata: metadata.clone(),
            entry: entry.clone(),
            mine: Some(Mine {
                path: folder.to_owned(),
                aside: removing.aside.clone(),
                seen: look(folder, metadata)?,
                files_gone: false,
            }),
        };
        self.leftovers.change(|notes| notes.push(note)).await
    }

    /// After a removal, however it ended: the note stays as long as something
    /// is left.
    pub(super) async fn settle_note(
        &self,
        removing: &Removing,
        files_gone: bool,
    ) -> io::Result<()> {
        if identity(&removing.aside)?.is_some() {
            return Ok(());
        }
        if files_gone && identity(&removing.metadata)?.is_some() {
            return self.leftovers.files_are_gone(&removing.aside).await;
        }
        self.leftovers.forget(&removing.aside).await
    }

    /// Finishes what earlier removals left, or says what it would do.
    pub(super) async fn finish_removals(
        &self,
        dry_run: bool,
    ) -> Result<Vec<FinishedRemoval>, Cause> {
        // A copy of real data leads to real repositories.
        if self.worktrees.parent().is_none_or(is_home_in_worktree) {
            return Ok(Vec::new());
        }
        let mut finished = Vec::new();
        for note in self.leftovers.read().await.map_err(cause)? {
            let Some(mine) = note.mine else { continue };
            let removing = Removing {
                aside: mine.aside.clone(),
                metadata: note.metadata,
            };
            let _lease = self.leases.undo(&mine.path.to_string_lossy(), true).await;
            let step = match self.step_for(&mine, &removing).await {
                Ok(step) => step,
                Err(error) => {
                    finished.push(FinishedRemoval {
                        entry: note.entry,
                        outcome: Finishing::Failed,
                        reason: error.to_string(),
                    });
                    continue;
                }
            };
            let (outcome, reason) = said_of(&step);
            let mut said = outcome.map(|outcome| FinishedRemoval {
                entry: note.entry,
                outcome,
                reason,
            });
            let is_over = matches!(step, Step::Nothing | Step::PutBack | Step::Delete { .. });
            if !dry_run && is_over {
                match self.finish(&mine, &removing, step).await {
                    Ok(()) => {
                        let forgotten = self.leftovers.forget(&mine.aside).await;
                        forgotten.map_err(cause)?;
                    }
                    Err(reason) => {
                        if let Some(said) = &mut said {
                            said.outcome = Finishing::Failed;
                            said.reason = reason;
                        }
                    }
                }
            }
            finished.extend(said);
        }
        Ok(finished)
    }

    async fn step_for(&self, mine: &Mine, removing: &Removing) -> io::Result<Step> {
        let folder = mine.path.as_path();
        // Settings can have changed since, and a note can be a copy.
        let task = store::find_containing(&self.store, &folder.to_string_lossy()).await;
        let root = task.map_err(io::Error::other)?.map(|task| task.root);
        let root = root.as_deref().map_or(folder, Path::new);
        if real_location(folder).await != folder {
            return Ok(Step::Stay(super::OUTSIDE.to_owned()));
        }
        let real = real_location(root).await;
        if let Some(reason) = self.not_ours(root, &real, false).await {
            return Ok(Step::Stay(reason.to_owned()));
        }
        let aside = look_aside(folder, removing)?;
        if aside != Aside::Gone
            && let Some(reason) = occupied(&removing.aside).await
        {
            return Ok(Step::Stay(reason));
        }
        if identity(folder)?.as_ref() == Some(&mine.seen.folder) {
            return Ok(match aside {
                Aside::Gone => Step::Nothing,
                Aside::Partly | Aside::Whole => Step::PutBack,
            });
        }
        if aside == Aside::Partly {
            // Its other files are where the user put them.
            return Ok(Step::Stay(format!(
                "an interrupted removal had moved some of its files to {}, and the folder is not in its place",
                removing.aside.display()
            )));
        }
        let files_gone = mine.files_gone || aside == Aside::Whole;
        let step = Step::Delete {
            aside: aside == Aside::Whole,
            metadata: files_gone
                && self
                    .is_left_over(folder, &removing.metadata, &mine.seen)
                    .await?,
        };
        Ok(match step {
            Step::Delete {
                aside: false,
                metadata: false,
            } => Step::Nothing,
            step => step,
        })
    }

    async fn finish(&self, mine: &Mine, removing: &Removing, step: Step) -> Result<(), String> {
        if matches!(step, Step::Delete { .. }) {
            // Killed after the files went, only the note can tell.
            let noted = self.leftovers.files_are_gone(&mine.aside).await;
            noted.map_err(|error| error.to_string())?;
        }
        let (folder, removing) = (mine.path.clone(), removing.clone());
        let done = tokio::task::spawn_blocking(move || finish(&folder, &removing, &step)).await;
        done.map_err(|error| error.to_string())?
    }

    /// Whether git's metadata is still that of the removed worktree and of no
    /// other (`removeLeftover`, which looks only at the last of these). A git
    /// that failed may have deleted some of it.
    async fn is_left_over(&self, folder: &Path, metadata: &Path, seen: &Seen) -> io::Result<bool> {
        if !is_of_a_linked_worktree(metadata)
            || identity(metadata)?.as_ref() != Some(&seen.metadata)
        {
            return Ok(false);
        }
        if identity(&metadata.join("locked"))?.is_some() {
            return Ok(false);
        }
        let head = if_there(std::fs::read_to_string(metadata.join("HEAD")))?;
        let index = index_of(metadata)?;
        if head.is_some_and(|head| head != seen.head) || index.is_some_and(|_| index != seen.index)
        {
            return Ok(false);
        }
        let Some(file) = if_there(std::fs::read_to_string(metadata.join("gitdir")))? else {
            return Ok(true);
        };
        let file = resolve_path(metadata, file.trim());
        if file != folder.join(".git") {
            return Ok(false);
        }
        if identity(&file)?.is_none() {
            return Ok(true);
        }
        let current = self.workflow.git.admin_of(folder).await;
        let current = std::fs::canonicalize(current.map_err(io::Error::other)?)?;
        Ok(current != std::fs::canonicalize(metadata)?)
    }
}

fn is_of_a_linked_worktree(metadata: &Path) -> bool {
    let parent = metadata.parent().and_then(Path::file_name);
    parent.is_some_and(|name| name == "worktrees")
}

fn said_of(step: &Step) -> (Option<Finishing>, String) {
    let (outcome, reason) = match step {
        Step::Nothing => return (None, String::new()),
        Step::Stay(reason) => return (Some(Finishing::Kept), reason.clone()),
        Step::PutBack => (
            Finishing::Kept,
            "an interrupted removal had moved some of its files, which are put back",
        ),
        Step::Delete { aside: false, .. } => (
            Finishing::Removed,
            "deleted git metadata an earlier cleanup left behind",
        ),
        Step::Delete { .. } => (Finishing::Removed, "finished an interrupted removal"),
    };
    (Some(outcome), reason.to_owned())
}

fn finish(folder: &Path, removing: &Removing, step: &Step) -> Result<(), String> {
    let Removing { aside, metadata } = removing;
    // Goes only if it is empty.
    let _ = std::fs::remove_dir(aside);
    match *step {
        Step::Nothing | Step::Stay(_) => Ok(()),
        Step::PutBack => put_back(aside, folder).map_err(|error| {
            let aside = aside.display();
            format!(
                "files that an interrupted removal moved to {aside} could not be put back: {error}"
            )
        }),
        Step::Delete {
            aside: has_files,
            metadata: has_metadata,
        } => {
            if has_files {
                delete_aside(aside).map_err(|error| {
                    format!("{} could not be deleted: {error}", aside.display())
                })?;
            }
            if has_metadata {
                std::fs::remove_dir_all(metadata).map_err(|error| {
                    let metadata = metadata.display();
                    format!("git metadata at {metadata} could not be deleted: {error}")
                })?;
            }
            Ok(())
        }
    }
}
