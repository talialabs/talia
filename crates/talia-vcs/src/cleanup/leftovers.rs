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
    Aside, Removing, drop_aside, empty_aside, is_home_in_worktree, look_aside, put_back,
    resolve_path, written_since,
};
use talia_kernel::{Cause, FinishedRemoval, Finishing, FolderLease, cause};
use tokio::sync::Mutex;

use crate::at_risk::occupied;
use crate::feature::Services;
use crate::restore::real_location;
use crate::tasks::{Folder, store};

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

    /// A file that cannot be read may hold notes, so it is no empty record. One
    /// without a byte holds none: a power cut can leave that, no write here does.
    /// What it was about stays on disk, and folders set aside are still listed as
    /// unused (`unused.rs`).
    async fn read(&self) -> io::Result<Vec<Note>> {
        let failed = |error: io::Error| {
            io::Error::new(error.kind(), format!("{}: {error}", self.file.display()))
        };
        match tokio::fs::read(&self.file).await {
            Ok(text) if text.is_empty() => Ok(Vec::new()),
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
        let text = text + "\n";
        // Synced: the note has to be there after a power cut, and the files move
        // right after it is written.
        let file = self.file.clone();
        let write = move || talia_settings::write_atomically(&file, text.as_bytes());
        blocking(write).await
    }

    async fn forget(&self, aside: &Path) -> io::Result<()> {
        let forget = |notes: &mut Vec<Note>| notes.retain(|note| !note.is_of(aside));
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
        /// Else only `.git` is left of them.
        files: bool,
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
        let note = Note {
            metadata: metadata.clone(),
            entry: entry.clone(),
            mine: Some(Mine {
                path: folder.to_owned(),
                aside: removing.aside.clone(),
                seen: look(folder, metadata)?,
            }),
        };
        self.leftovers.change(|notes| notes.push(note)).await
    }

    /// After a removal, however it ended: the note stays as long as something
    /// is left.
    pub(super) async fn settle_note(&self, removing: &Removing) -> io::Result<()> {
        if identity(&removing.aside)?.is_some() {
            return Ok(());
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
            let held = async {
                let (leases, task) = self.hold(&mine.path).await?;
                let step = self.step_for(&mine, &removing, task).await?;
                Ok::<_, io::Error>((leases, step))
            };
            let (_leases, step) = match held.await {
                Ok(held) => held,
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

    /// Nobody uses the folder from here on. With the folder of the task that it is
    /// in, whose checkouts are made anew by who has the whole folder.
    async fn hold(&self, folder: &Path) -> io::Result<(Vec<FolderLease>, Option<Folder>)> {
        let folder = folder.to_string_lossy();
        let task = || store::find_containing(&self.store, &folder);
        let mut found = task().await.map_err(io::Error::other)?;
        loop {
            let leases = match &found {
                Some(task) => self.hold_task(task).await,
                None => vec![self.leases.undo(&folder, true).await],
            };
            // It can have changed while this waited.
            let now = task().await.map_err(io::Error::other)?;
            if now == found {
                return Ok((leases, found));
            }
            found = now;
        }
    }

    async fn step_for(
        &self,
        mine: &Mine,
        removing: &Removing,
        task: Option<Folder>,
    ) -> io::Result<Step> {
        let folder = mine.path.as_path();
        let stay = |reason: &str| Ok(Step::Stay(reason.to_owned()));
        // Settings can have changed since, and a note can be a copy.
        let root = task.map(|task| task.root);
        let root = root.as_deref().map_or(folder, Path::new);
        if real_location(folder).await != folder {
            return stay(super::OUTSIDE);
        }
        let real = real_location(root).await;
        if let Some(reason) = self.not_ours(root, &real, false).await {
            return stay(reason);
        }
        let found = look_aside(folder, removing)?;
        let is_in_place = identity(folder)?.as_ref() == Some(&mine.seen.folder);
        // Not begun, taken back, or the user has the files.
        if found == Aside::Gone {
            return Ok(Step::Nothing);
        }
        if let Some(reason) = occupied(&self.processes, &removing.aside).await {
            return Ok(Step::Stay(reason));
        }
        let has_git = identity(&folder.join(".git"))?.is_some();
        // With a `.git` at both places somebody made a worktree in the folder.
        if is_in_place && !(has_git && found != Aside::Partly) {
            return Ok(match occupied(&self.processes, folder).await {
                Some(reason) => Step::Stay(reason),
                None => Step::PutBack,
            });
        }
        if found == Aside::Partly {
            // Its other files are where the user put them.
            return Ok(Step::Stay(format!(
                "an interrupted removal had moved some of its files to {}, and the folder is not in its place",
                removing.aside.display()
            )));
        }
        // Looked at first: the rest takes longer, and it is asked again at the end.
        let metadata = &removing.metadata;
        let metadata = self.is_left_over(folder, metadata, &mine.seen).await?;
        if found == Aside::Whole
            && let Some(reason) = self.work_aside(mine, removing).await?
        {
            return Ok(Step::Stay(format!(
                "an interrupted removal had moved its files to {}, which {reason}",
                removing.aside.display()
            )));
        }
        Ok(Step::Delete {
            files: found == Aside::Whole,
            metadata,
        })
    }

    /// What anyone did with the files aside since the removal, whose checks they
    /// had passed.
    async fn work_aside(&self, mine: &Mine, removing: &Removing) -> io::Result<Option<String>> {
        let Removing { aside, metadata } = removing;
        let named = aside.to_string_lossy();
        if let Err(stop) = self.users_of(aside, &named, &[]).await {
            return Ok(Some(format!("stay: {}", stop.into_reason())));
        }
        // Another worktree can have it by now: then its files are compared.
        let is_the_same = identity(metadata)?.as_ref() == Some(&mine.seen.metadata);
        if is_the_same && !is_as_seen(&mine.path, metadata, &mine.seen)? {
            return Ok(Some("somebody has worked with since".to_owned()));
        }
        let known = self.workflow.git.has_only_known_files(aside, metadata);
        match known.await {
            Ok(true) => {}
            Ok(false) => return Ok(Some("have changes since".to_owned())),
            Err(error) => {
                tracing::debug!(%error, "git cannot compare files that a removal moved");
                return Ok(Some("git cannot compare".to_owned()));
            }
        }
        // Git does not name the ignored ones that are new.
        let aside = aside.clone();
        let written = tokio::task::spawn_blocking(move || written_since(&aside)).await;
        let written = written.map_err(io::Error::other)?;
        Ok(match written {
            Ok(None) => None,
            Ok(Some(file)) => Some(format!("have a new file ({})", file.display())),
            Err(error) => Some(format!("cannot be inspected ({error})")),
        })
    }

    async fn finish(&self, mine: &Mine, removing: &Removing, step: Step) -> Result<(), String> {
        let Removing { aside, metadata } = removing;
        let could_not = |what: &Path, error: io::Error| {
            format!("{} could not be deleted: {error}", what.display())
        };
        match step {
            Step::Stay(_) => Ok(()),
            // It is there if nothing moved.
            Step::Nothing => match std::fs::remove_dir(aside) {
                Err(error) if error.kind() != ErrorKind::NotFound => Err(could_not(aside, error)),
                _ => Ok(()),
            },
            Step::PutBack => {
                let (from, to) = (aside.clone(), mine.path.clone());
                let done = blocking(move || put_back(&from, &to)).await;
                done.map_err(|error| {
                    let aside = aside.display();
                    format!(
                        "files that an interrupted removal moved to {aside} could not be put back: {error}"
                    )
                })
            }
            Step::Delete {
                files,
                metadata: has_metadata,
            } => {
                if files {
                    let from = aside.clone();
                    let done = blocking(move || empty_aside(&from)).await;
                    done.map_err(|error| could_not(aside, error))?;
                }
                if has_metadata {
                    let failed = |error: io::Error| {
                        let metadata = metadata.display();
                        format!("git metadata at {metadata} could not be deleted: {error}")
                    };
                    // The files took their time, and git asks nobody here.
                    let is_left = self.is_left_over(&mine.path, metadata, &mine.seen).await;
                    if is_left.map_err(failed)? {
                        let from = metadata.clone();
                        let done = blocking(move || std::fs::remove_dir_all(from)).await;
                        done.map_err(failed)?;
                    }
                }
                drop_aside(aside).map_err(|error| could_not(aside, error))
            }
        }
    }

    /// Whether git's metadata is still that of the removed worktree and of no
    /// other (`removeLeftover`, which looks only at the last of these).
    async fn is_left_over(&self, folder: &Path, metadata: &Path, seen: &Seen) -> io::Result<bool> {
        if !is_of_a_linked_worktree(metadata)
            || identity(metadata)?.as_ref() != Some(&seen.metadata)
            || identity(&metadata.join("locked"))?.is_some()
            || !is_as_seen(folder, metadata, seen)?
        {
            return Ok(false);
        }
        if identity(&folder.join(".git"))?.is_none() {
            return Ok(true);
        }
        let current = self.workflow.git.admin_of(folder).await;
        let current = std::fs::canonicalize(current.map_err(io::Error::other)?)?;
        Ok(current != std::fs::canonicalize(metadata)?)
    }
}

/// Whether nobody used the metadata since, or moved its worktree. A git that
/// failed may have deleted some of it.
fn is_as_seen(folder: &Path, metadata: &Path, seen: &Seen) -> io::Result<bool> {
    let head = if_there(std::fs::read_to_string(metadata.join("HEAD")))?;
    let index = index_of(metadata)?;
    if head.is_some_and(|head| head != seen.head) || index.is_some_and(|_| index != seen.index) {
        return Ok(false);
    }
    let file = if_there(std::fs::read_to_string(metadata.join("gitdir")))?;
    Ok(file.is_none_or(|file| resolve_path(metadata, file.trim()) == folder.join(".git")))
}

async fn blocking(work: impl FnOnce() -> io::Result<()> + Send + 'static) -> io::Result<()> {
    let done = tokio::task::spawn_blocking(work).await;
    done.map_err(io::Error::other)?
}

fn is_of_a_linked_worktree(metadata: &Path) -> bool {
    let parent = metadata.parent().and_then(Path::file_name);
    parent.is_some_and(|name| name == "worktrees")
}

fn said_of(step: &Step) -> (Option<Finishing>, String) {
    let (outcome, reason) = match step {
        Step::Nothing
        | Step::Delete {
            files: false,
            metadata: false,
        } => return (None, String::new()),
        Step::Stay(reason) => return (Some(Finishing::Kept), reason.clone()),
        Step::PutBack => (
            Finishing::Kept,
            "an interrupted removal had moved some of its files, which are put back",
        ),
        Step::Delete { files: false, .. } => (
            Finishing::Removed,
            "deleted git metadata an earlier cleanup left behind",
        ),
        Step::Delete { .. } => (Finishing::Removed, "finished an interrupted removal"),
    };
    (Some(outcome), reason.to_owned())
}
