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
use talia_git::{is_home_in_worktree, moved_aside, put_back, resolve_path};
use talia_kernel::{Cause, FinishedRemoval, Finishing, cause};
use tokio::sync::Mutex;

use crate::at_risk::occupied;
use crate::feature::Services;
use crate::restore::real_location;

/// Which file or folder it is, also when another has its name or number later.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Identity {
    device: u64,
    inode: u64,
    /// In nanoseconds, where the file system knows it.
    born: Option<u64>,
}

/// A worktree as it was right before its removal.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Seen {
    folder: Identity,
    metadata: Identity,
    head: String,
    index: Option<(i64, i64, u64)>,
}

/// As in upstream's file, with `path` and `seen` added. A note without them is
/// not this server's and stays.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Note {
    #[serde(rename = "adminDir")]
    metadata: PathBuf,
    /// What the report says of the removal.
    entry: Value,
    /// The real one.
    path: Option<PathBuf>,
    seen: Option<Seen>,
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
        match tokio::fs::read(&self.file).await {
            Ok(text) => Ok(serde_json::from_slice(&text)?),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error),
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

    async fn forget(&self, metadata: &Path) -> io::Result<()> {
        let forget = |notes: &mut Vec<Note>| notes.retain(|note| note.metadata != metadata);
        self.change(forget).await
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
    Ok(Some(Identity {
        device: found.dev(),
        inode: found.ino(),
        born: born.and_then(|at| u64::try_from(at.as_nanos()).ok()),
    }))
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
    /// The server ended while files moved: the worktree is still there, and the
    /// rest of its files is here.
    PutBack(PathBuf),
    /// All files had been moved: the folder is gone, or another one.
    Delete {
        aside: Vec<PathBuf>,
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
    /// `folder` is a real path, and its removal begins now. The answer is git's
    /// metadata of it.
    pub(super) async fn note_removal(&self, folder: &Path, entry: &Value) -> io::Result<PathBuf> {
        let metadata = self.workflow.git.admin_of(folder).await;
        let metadata = metadata.map_err(io::Error::other)?;
        if !is_of_a_linked_worktree(&metadata) {
            return Err(io::Error::other("not a linked worktree"));
        }
        let note = Note {
            metadata: metadata.clone(),
            entry: entry.clone(),
            path: Some(folder.to_owned()),
            seen: Some(look(folder, &metadata)?),
        };
        let add = |notes: &mut Vec<Note>| {
            notes.retain(|it| it.metadata != note.metadata);
            notes.push(note);
        };
        self.leftovers.change(add).await?;
        Ok(metadata)
    }

    /// After a removal, however it ended. The note stays if anything is left of
    /// a folder that is not there as it was.
    pub(super) async fn settle_note(&self, folder: &Path, metadata: &Path) -> io::Result<()> {
        let is_done = moved_aside(folder)?.is_empty()
            && (identity(folder)?.is_some() || identity(metadata)?.is_none());
        if is_done {
            self.leftovers.forget(metadata).await?;
        }
        Ok(())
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
            let (Some(path), Some(seen)) = (&note.path, &note.seen) else {
                continue;
            };
            let _lease = self.leases.undo(&path.to_string_lossy(), true).await;
            let step = self.step_for(path, &note.metadata, seen).await;
            let is_done = !dry_run && !matches!(step, Ok(Step::Stay(_)) | Err(_));
            let (outcome, reason) = match step {
                Ok(Step::Nothing) => (None, String::new()),
                Ok(Step::Stay(reason)) => (Some(Finishing::Kept), reason),
                Ok(step) if dry_run => said_of(&step),
                Ok(step) => {
                    let said = said_of(&step);
                    let metadata = note.metadata.clone();
                    let path = path.clone();
                    let done = move || finish(&path, &metadata, step);
                    match tokio::task::spawn_blocking(done).await.map_err(cause)? {
                        Ok(()) => said,
                        Err(reason) => {
                            finished.push(FinishedRemoval {
                                entry: note.entry,
                                outcome: Finishing::Failed,
                                reason,
                            });
                            continue;
                        }
                    }
                }
                Err(error) => (Some(Finishing::Failed), error.to_string()),
            };
            if is_done {
                self.leftovers.forget(&note.metadata).await.map_err(cause)?;
            }
            finished.extend(outcome.map(|outcome| FinishedRemoval {
                entry: note.entry,
                outcome,
                reason,
            }));
        }
        Ok(finished)
    }

    async fn step_for(&self, folder: &Path, metadata: &Path, seen: &Seen) -> io::Result<Step> {
        // Settings can have changed since, and a note can be a copy.
        let mut roots = self.own_worktree_roots().await;
        roots.extend(self.named_worktree_roots().await);
        let real = real_location(folder).await;
        if real != folder || !roots.iter().any(|it| real != *it && real.starts_with(it)) {
            return Ok(Step::Stay(super::OUTSIDE.to_owned()));
        }
        let mut aside = moved_aside(folder)?;
        for part in &aside {
            if let Some(reason) = occupied(part).await {
                return Ok(Step::Stay(reason));
            }
        }
        if identity(folder)? == Some(seen.folder) {
            return Ok(match (aside.pop(), aside.is_empty()) {
                (None, _) => Step::Nothing,
                (Some(part), true) => Step::PutBack(part),
                (Some(_), false) => Step::Stay("its files are in several folders".to_owned()),
            });
        }
        let metadata = self.is_left_over(folder, metadata, seen).await?;
        Ok(match aside.is_empty() && !metadata {
            true => Step::Nothing,
            false => Step::Delete { aside, metadata },
        })
    }

    /// Whether git's metadata is still that of the removed worktree and of no
    /// other (`removeLeftover`, which looks only at the last of these). A git
    /// that failed may have deleted some of it.
    async fn is_left_over(&self, folder: &Path, metadata: &Path, seen: &Seen) -> io::Result<bool> {
        if !is_of_a_linked_worktree(metadata) || identity(metadata)? != Some(seen.metadata) {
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
        Step::Nothing | Step::Stay(_) => return (None, String::new()),
        Step::PutBack(_) => (
            Finishing::Kept,
            "an interrupted removal had moved some of its files, which are put back",
        ),
        Step::Delete { aside, .. } if aside.is_empty() => (
            Finishing::Removed,
            "deleted git metadata an earlier cleanup left behind",
        ),
        Step::Delete { .. } => (Finishing::Removed, "finished an interrupted removal"),
    };
    (Some(outcome), reason.to_owned())
}

fn finish(folder: &Path, metadata: &Path, step: Step) -> Result<(), String> {
    match step {
        Step::Nothing | Step::Stay(_) => Ok(()),
        Step::PutBack(aside) => put_back(&aside, folder).map_err(|error| {
            let aside = aside.display();
            format!(
                "files that an interrupted removal moved to {aside} could not be put back: {error}"
            )
        }),
        Step::Delete {
            aside,
            metadata: has_metadata,
        } => {
            for part in aside {
                std::fs::remove_dir_all(&part)
                    .map_err(|error| format!("{} could not be deleted: {error}", part.display()))?;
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
