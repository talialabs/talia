//! A folder during a rewind: how it was before it, and the way back there.
//!
//! Nobody holds back the person's editor or terminal meanwhile, nor after a stop of
//! the server until the rewind goes on. What they write is in no snapshot, so the
//! folder is looked at again before git writes over anything.

use std::path::{Path, PathBuf};

use talia_git::{GitDriver, Restore, RestoredFiles, SavedFolder, Submodules};
use tokio_util::sync::CancellationToken;

use crate::restore::{KeptSnapshot, RestoreFailure, RestoreTarget, repository_name};
use crate::service::folder;

/// A folder, and what earlier attempts at the same rewind left in it.
pub(crate) struct Attempt<'a> {
    pub target: RestoreTarget<'a>,
    /// The ref for how it is now.
    pub before: String,
    /// All that rewinds left, which goes once this one has succeeded.
    pub left: Vec<String>,
    /// [`talia_git::rewound_ref`]
    pub done: String,
    pub is_done: bool,
    /// [`talia_git::made_anew_ref`]
    pub anew: String,
    pub is_made_anew: bool,
    /// [`talia_git::begun_ref`]: how the folder was before the first attempt.
    pub begun: String,
    pub has_begun: bool,
    /// [`talia_git::ignored_ref`]
    pub ignored: String,
}

impl Attempt<'_> {
    fn cwd(&self) -> &Path {
        folder(self.target.scope)
    }

    pub async fn mark_done(&self, git: &GitDriver) {
        let marked = async {
            // In one step, or a stop between them would do it a third time.
            if !{ git.rename_checkpoint_ref(self.cwd(), &self.anew, &self.done) }.await? {
                let checkpoint = &self.target.checkpoint.r#ref;
                { git.mark_checkpoint(self.cwd(), checkpoint, &self.done) }.await?;
            }
            Ok::<_, talia_git::Error>(())
        };
        if let Err(error) = marked.await {
            let error = &error as &dyn std::error::Error;
            tracing::warn!(cwd = %self.cwd().display(), error, "a rewind that is done has no mark");
        }
    }

    /// What was missing when the server stopped after the last folder was back.
    pub async fn finish(&self, git: &GitDriver) {
        if !self.is_done {
            self.mark_done(git).await;
        }
        let left = { self.left.iter() }.filter(|name| **name != self.done);
        let left: Vec<_> = left.cloned().collect();
        let _ = git.delete_checkpoint_refs(self.cwd(), &left).await;
    }
}

/// Its files are saved.
pub(crate) struct Saved<'a> {
    pub attempt: Attempt<'a>,
    /// With its submodules.
    folders: Vec<SavedFolder>,
}

impl<'a> Saved<'a> {
    pub async fn of(git: &GitDriver, attempt: Attempt<'a>) -> Result<Self, RestoreFailure> {
        let (cwd, before) = (attempt.cwd(), &attempt.before);
        let target = &attempt.target;
        let saving = git.save_files(cwd, before, &target.checkpoint.r#ref, target.exclude_paths);
        match saving.await {
            Ok(folders) => Ok(Self { attempt, folders }),
            Err(error) => {
                // The folder itself can be saved, and a submodule not.
                let git = git.with_cancel(CancellationToken::new());
                let _ = { git.delete_checkpoint_refs(cwd, std::slice::from_ref(before)) }.await;
                Err(not_saved(error))
            }
        }
    }

    /// Its refs but for the marks of the end.
    pub fn refs(&self) -> [&String; 3] {
        let Attempt {
            before,
            begun,
            ignored,
            ..
        } = &self.attempt;
        [before, begun, ignored]
    }

    /// Marks that from now on the folder can be half restored. The folder itself
    /// comes last.
    pub async fn begin(&self, git: &GitDriver) -> Result<(), talia_git::Error> {
        let Attempt {
            before,
            begun,
            ignored,
            ..
        } = &self.attempt;
        for own in self.folders.iter().rev() {
            git.keep_ignored(own, ignored).await?;
            git.mark_checkpoint(&own.cwd, before, begun).await?;
        }
        Ok(())
    }

    /// The files that somebody changed since the first attempt was cut off. What
    /// that left is of its snapshot or of the checkpoint, file by file. All else
    /// somebody did who does not expect that the rewind goes on. Empty when nobody
    /// knows, `None` when it can go on.
    pub async fn changed_since(
        &self,
        git: &GitDriver,
    ) -> Result<Option<Vec<String>>, talia_git::Error> {
        let Attempt {
            target,
            before,
            begun,
            ..
        } = &self.attempt;
        if !self.attempt.has_begun {
            // What is in a new checkout is nobody's work.
            return Ok((!self.attempt.is_made_anew).then(Vec::new));
        }
        let checkpoint = target.checkpoint.r#ref.as_str();
        let mut since = Vec::new();
        for own in &self.folders {
            // Not what is ignored now: the first attempt can have put the old
            // `.gitignore` back.
            let first = git.kept_ignored(&own.cwd, &self.attempt.ignored).await?;
            let states = [begun.as_str(), checkpoint];
            let names = left_by_nobody(git, &first, before, &states).await?;
            since.extend(self.names(own, &names));
        }
        Ok((!since.is_empty()).then_some(since))
    }

    /// Fails when somebody changed a file since it was saved.
    pub async fn changed_during(&self, git: &GitDriver) -> Result<(), RestoreFailure> {
        let now = self.now();
        let looked = async {
            self.save_again(git, &now).await.map_err(not_saved)?;
            let mut changed = Vec::new();
            for own in &self.folders {
                let names = git.new_files(own, &now, &[&self.attempt.before]).await?;
                changed.extend(self.names(own, &names));
            }
            match changed.is_empty() {
                true => Ok(()),
                false => Err(RestoreFailure::ChangedDuring(changed)),
            }
        };
        let looked = looked.await;
        let git = git.with_cancel(CancellationToken::new());
        delete_refs(&git, self, &[now]).await;
        looked
    }

    fn now(&self) -> String {
        format!("{}-now", self.attempt.before)
    }

    async fn save_again(&self, git: &GitDriver, name: &str) -> Result<(), talia_git::Error> {
        let target = &self.attempt.target;
        let checkpoint = target.checkpoint.r#ref.as_str();
        git.save_again(&self.folders, name, checkpoint, target.exclude_paths)
            .await
    }

    /// Relative to the folder.
    fn names(&self, own: &SavedFolder, files: &[PathBuf]) -> Vec<String> {
        let below = own.cwd.strip_prefix(self.attempt.cwd());
        let below = below.unwrap_or(Path::new(""));
        let names = files.iter().map(|name| below.join(name));
        names.map(|name| name.display().to_string()).collect()
    }

    /// Makes the folder as it was before. Gives the files that somebody changed
    /// meanwhile, and leaves them.
    async fn put_back(&self, git: &GitDriver) -> Result<Vec<String>, RestoreFailure> {
        let (now, back) = (self.now(), format!("{}-back", self.attempt.before));
        let done = async {
            self.save_again(git, &now).await?;
            let before = &self.attempt.before;
            let checkpoint = self.attempt.target.checkpoint.r#ref.as_str();
            let (mut changed, mut is_as_before, mut failure) = (Vec::new(), true, None);
            for (at, own) in self.folders.iter().enumerate() {
                let files = left_by_nobody(git, own, &now, &[before, checkpoint]).await?;
                is_as_before &= git.has_same_files(&own.cwd, before, &now).await?;
                let mut from = before;
                if !files.is_empty() {
                    let overlay = git.overlay_checkpoint(&own.cwd, &back, before, (&now, &files));
                    overlay.await?;
                    from = &back;
                }
                changed.extend(self.names(own, &files));
                let restore = Restore {
                    cwd: own.cwd.clone(),
                    checkpoint_ref: from.clone(),
                    // Whatever git lists by now.
                    submodules: Submodules::These(Vec::new()),
                    exclude_paths: match at {
                        0 => self.attempt.target.exclude_paths.to_vec(),
                        _ => Vec::new(),
                    },
                    ..Restore::default()
                };
                match git.restore_checkpoint(&restore).await {
                    Ok(Some(_)) => {}
                    Ok(None) => failure = Some(RestoreFailure::RefGone),
                    Err(error) => failure = Some(error.into()),
                }
            }
            match failure {
                // With a locked index neither way did anything, and the next try
                // can do it.
                Some(failure) if !is_as_before => Err(failure),
                _ => Ok(changed),
            }
        };
        let done = done.await;
        delete_refs(git, self, &[now, back]).await;
        done
    }
}

fn not_saved(error: talia_git::Error) -> RestoreFailure {
    match error.is_cancelled() {
        true => error.into(),
        false => RestoreFailure::NotSaved(Box::new(error)),
    }
}

/// The files of the snapshot `now` that a rewind to the checkpoint, the last of
/// `states`, did not leave so, complete or in the middle.
async fn left_by_nobody(
    git: &GitDriver,
    saved: &SavedFolder,
    now: &str,
    states: &[&str; 2],
) -> Result<Vec<PathBuf>, talia_git::Error> {
    let mut files = Vec::new();
    for name in git.new_files(saved, now, states).await? {
        let mut is_cut_short = false;
        for state in states {
            is_cut_short |= git.is_cut_short(&saved.cwd, now, state, &name).await?;
        }
        if !is_cut_short {
            files.push(name);
        }
    }
    Ok(files)
}

pub(crate) async fn delete_refs(git: &GitDriver, saved: &Saved<'_>, refs: &[String]) {
    // Git need not list the submodules any more.
    for own in &saved.folders {
        // Upstream too says nothing when this fails.
        let _ = git.delete_checkpoint_refs(&own.cwd, refs).await;
    }
}

/// For folders that are as before this attempt. What an earlier one left stays.
pub(crate) async fn drop_snapshots(git: &GitDriver, saved: &[Saved<'_>]) {
    // Also when the restore was cancelled.
    let git = git.with_cancel(CancellationToken::new());
    for folder in saved {
        let refs = match folder.attempt.has_begun {
            true => vec![folder.attempt.before.clone()],
            false => folder.refs().map(String::clone).to_vec(),
        };
        delete_refs(&git, folder, &refs).await;
    }
}

/// The way back for the first folders, as many as were `touched`. One that cannot
/// be put back does not stop the others, and keeps its snapshot.
pub(crate) async fn put_all_back(
    git: &GitDriver,
    saved: &[Saved<'_>],
    touched: usize,
    stopped: RestoreFailure,
) -> RestoreFailure {
    let git = git.with_cancel(CancellationToken::new());
    let (touched, untouched) = saved.split_at(touched);
    drop_snapshots(&git, untouched).await;
    let mut kept = Vec::new();
    for folder in touched.iter().rev() {
        let changed = match folder.put_back(&git).await {
            Ok(changed) if changed.is_empty() => {
                drop_snapshots(&git, std::slice::from_ref(folder)).await;
                continue;
            }
            Ok(changed) => changed,
            Err(error) => {
                tracing::warn!(
                    cwd = %folder.attempt.cwd().display(),
                    before = folder.attempt.before,
                    error = &error as &dyn std::error::Error,
                    "a failed rewind could not put a folder back"
                );
                Vec::new()
            }
        };
        // The snapshot stays: it can be the only copy.
        kept.push(KeptSnapshot {
            before: folder.attempt.before.clone(),
            repository: repository_name(folder.attempt.target.scope),
            changed,
        });
    }
    kept.reverse();
    match kept.is_empty() {
        true => stopped,
        false => RestoreFailure::NotPutBack {
            kept,
            source: Box::new(stopped),
        },
    }
}

/// Puts the folder and its submodules back to the checkpoint.
pub(crate) async fn put(
    git: &GitDriver,
    saved: &Saved<'_>,
) -> Result<RestoredFiles, RestoreFailure> {
    let (target, cwd) = (&saved.attempt.target, saved.attempt.cwd());
    let restore = Restore {
        cwd: cwd.to_owned(),
        checkpoint_ref: target.checkpoint.r#ref.to_string(),
        submodules: Submodules::Saved(saved.folders.clone()),
        exclude_paths: target.exclude_paths.to_vec(),
        ..Restore::default()
    };
    let restored = git.restore_checkpoint(&restore).await?;
    let mut restored = restored.ok_or(RestoreFailure::RefGone)?;
    // Upstream says nothing of a submodule that failed, and drops the snapshot.
    if restored.failed.is_empty() {
        return Ok(restored);
    }
    let source = restored.failed.remove(0);
    let name = match &source {
        talia_git::Error::Exit(exit) => exit.at.cwd.strip_prefix(cwd).ok(),
        _ => None,
    };
    Err(match name.filter(|name| *name != Path::new("")) {
        Some(name) => RestoreFailure::Submodule {
            name: name.display().to_string(),
            source: Box::new(source),
        },
        None => source.into(),
    })
}
