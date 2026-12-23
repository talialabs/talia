//! Putting a folder back to a checkpoint, and dropping the refs of discarded
//! ones (`CheckpointService.restore`, `deleteStaleRefs`).

use std::path::{Path, PathBuf};

use talia_contracts::OrchestrationV2CheckpointStatus as Status;
use talia_git::{
    Capture, GitDriver, Restore, RestoredFiles, SavedFolder, Submodules, begun_ref, made_anew_ref,
    pre_rewind_ref, rewound_ref, turn_start_ref,
};
use talia_model::*;
use tokio_util::sync::CancellationToken;

use crate::service::{Checkpoints, folder};
use crate::undo::name_of;

#[derive(Debug, thiserror::Error)]
#[error("Failed to restore checkpoint {checkpoint_id} for scope {scope_id}.")]
pub struct RestoreError {
    pub scope_id: CheckpointScopeId,
    pub checkpoint_id: CheckpointId,
    /// The name of the repository, unless it is the thread's own folder.
    pub repository: Option<String>,
    pub source: RestoreFailure,
}

#[derive(Debug, thiserror::Error)]
pub enum RestoreFailure {
    #[error("Checkpoint status is {}.", .0.as_str())]
    NotReady(Status),
    #[error("Checkpoint ref is unavailable.")]
    RefGone,
    /// Nothing was touched.
    #[error("The files could not be saved first.")]
    NotSaved(#[source] Box<talia_git::Error>),
    /// An earlier attempt was cut off, and these files changed since. This one
    /// touched nothing.
    #[error("{} changed since the rewind was interrupted.", .0.join(", "))]
    ChangedSince(Vec<String>),
    /// Everything was put back.
    #[error("The submodule {name} could not be restored.")]
    Submodule {
        name: String,
        source: Box<talia_git::Error>,
    },
    /// Folders are partly restored. How they were before is only in these refs.
    #[error("{} could not be put back.", names(.kept))]
    NotPutBack {
        kept: Vec<KeptSnapshot>,
        source: Box<RestoreFailure>,
    },
    #[error(transparent)]
    Git(Box<talia_git::Error>),
}

impl From<talia_git::Error> for RestoreFailure {
    fn from(error: talia_git::Error) -> Self {
        Self::Git(Box::new(error))
    }
}

/// How a folder was before a rewind that left it neither so nor restored. Its
/// submodules have a ref of the same name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptSnapshot {
    pub before: String,
    /// As in [`RestoreError`].
    pub repository: Option<String>,
}

/// Where the snapshots are, for a sentence.
pub(crate) fn names(kept: &[KeptSnapshot]) -> String {
    let names = kept.iter().map(|it| match &it.repository {
        None => it.before.clone(),
        Some(name) => format!("{} in {name}", it.before),
    });
    names.collect::<Vec<_>>().join(" and ")
}

/// A folder, and the checkpoint it goes back to.
#[derive(Clone, Copy)]
pub struct RestoreTarget<'a> {
    pub scope: &'a CheckpointScope,
    pub checkpoint: &'a Checkpoint,
    /// Folders in it that have checkpoints of their own, and are not changed with
    /// it.
    pub exclude_paths: &'a [String],
}

impl RestoreTarget<'_> {
    fn failed(&self, source: impl Into<RestoreFailure>) -> RestoreError {
        let ordinal = self.checkpoint.ordinal_within_scope;
        RestoreError::new(self.scope, ordinal, source.into())
    }
}

impl RestoreError {
    pub(crate) fn new(scope: &CheckpointScope, ordinal: u64, source: RestoreFailure) -> Self {
        Self {
            scope_id: scope.id.clone(),
            checkpoint_id: derive::checkpoint(&scope.id, &ordinal.to_string()),
            repository: repository_name(scope),
            source,
        }
    }
}

/// `None` for the thread's own folder.
pub(crate) fn repository_name(scope: &CheckpointScope) -> Option<String> {
    scope.repository_path.as_ref()?;
    name_of(scope).map(|name| name.to_string())
}

/// See [`Checkpoints::unfinished`].
pub(crate) struct Unfinished {
    /// It has put the files back.
    pub is_done: bool,
    /// The folder is not the one any more in which it did.
    pub is_made_anew: bool,
    /// The refs of how the folder was before rewinds that did not end.
    pub snapshots: Vec<String>,
}

/// A folder during a restore: its files are saved.
struct Saved<'a> {
    target: RestoreTarget<'a>,
    /// The ref of how it was.
    before: String,
    /// [`begun_ref`], unless an earlier attempt began and was cut off. Then the
    /// folder stays half restored when this one fails.
    begun: Option<String>,
    /// What earlier rewinds left, which goes once this one has succeeded.
    left: Vec<String>,
    folders: Vec<SavedFolder>,
    submodules: Vec<PathBuf>,
}

impl Checkpoints {
    /// Puts files and index back to a checkpoint. A restore that fails or is
    /// cancelled puts back the contents from before it, in submodules too. What
    /// was staged is not staged any more in either case: a checkpoint does not
    /// know it. Do not drop the future, which puts nothing back: cancel it.
    ///
    /// Once it has succeeded, it does nothing for the same `request` again: the
    /// server can stop before the effect has ended, and the person work in the
    /// folder until it runs again. The mark of that goes with the next rewind.
    ///
    /// Gives the submodules that went back with it, unless it was done before. Of
    /// several folders that can be so for some.
    pub async fn restore(
        &self,
        request: &str,
        scope: &CheckpointScope,
        checkpoint: &Checkpoint,
        exclude_paths: &[String],
    ) -> Result<Option<Vec<PathBuf>>, RestoreError> {
        let target = RestoreTarget {
            scope,
            checkpoint,
            exclude_paths,
        };
        self.restore_all(request, &[target]).await
    }

    /// [`Self::restore`] for several folders: all or none. Nothing is touched
    /// before the files of all of them are saved.
    pub async fn restore_all(
        &self,
        request: &str,
        targets: &[RestoreTarget<'_>],
    ) -> Result<Option<Vec<PathBuf>>, RestoreError> {
        for target in targets {
            let status = target.checkpoint.status;
            if status != Status::Ready {
                return Err(target.failed(RestoreFailure::NotReady(status)));
            }
        }
        let git = self.git();
        // The marks come after the last folder. So one that is done need not have
        // them in all if the server stopped meanwhile, but in none before.
        let (mut is_done, mut anew) = (false, Vec::new());
        for target in targets {
            let of_folder = self.unfinished(request, target.scope).await;
            let of_folder = of_folder.map_err(|error| target.failed(error))?;
            is_done |= of_folder.is_done;
            if of_folder.is_made_anew {
                anew.push(*target);
            }
        }
        let all = targets;
        let targets = match is_done || !anew.is_empty() {
            true => anew.as_slice(),
            false => all,
        };
        if targets.is_empty() {
            return Ok(None);
        }
        for target in targets {
            let name = &target.checkpoint.r#ref;
            let is_there = git.has_checkpoint_ref(folder(target.scope), name).await;
            if !is_there.map_err(|error| target.failed(error))? {
                return Err(target.failed(RestoreFailure::RefGone));
            }
        }
        // In one order, because another rewind can take several too.
        let mut in_order: Vec<_> = targets.iter().map(|it| it.scope).collect();
        in_order.sort_by_key(|scope| scope.cwd.as_str());
        let mut writers = Vec::new();
        for scope in in_order {
            writers.push(self.writer(scope).await);
        }
        let mut saved = Vec::new();
        for target in targets {
            match self.save(request, *target).await {
                Ok(folder) => saved.push(folder),
                Err(source) => {
                    drop_snapshots(git, &saved).await;
                    return Err(target.failed(source));
                }
            }
        }
        let mut restored = Vec::new();
        for folder in &mut saved {
            let RestoreTarget {
                scope,
                checkpoint,
                exclude_paths,
            } = folder.target;
            let own = Submodules::Saved(std::mem::take(&mut folder.folders));
            match put(git, scope, &checkpoint.r#ref, own, exclude_paths).await {
                Ok(files) => restored.push(files),
                Err(stopped) => {
                    let (target, at) = (folder.target, restored.len());
                    let source = put_all_back(git, &saved, at, stopped).await;
                    return Err(target.failed(source));
                }
            }
        }
        // From here on also when the restore was cancelled.
        let git = &git.with_cancel(CancellationToken::new());
        for RestoreTarget {
            scope, checkpoint, ..
        } in targets
        {
            let (cwd, name) = (folder(scope), self.ref_of(scope, 0));
            let mark = rewound_ref(&name, request);
            let marked = async {
                // In one step, or a stop between them would do it a third time.
                let anew = made_anew_ref(&name, request);
                if !git.rename_checkpoint_ref(cwd, &anew, &mark).await? {
                    git.mark_checkpoint(cwd, &checkpoint.r#ref, &mark).await?;
                }
                Ok::<_, talia_git::Error>(())
            };
            if let Err(error) = marked.await {
                let error = &error as &dyn std::error::Error;
                tracing::warn!(cwd = %scope.cwd, error, "a rewind that is done has no mark");
            }
        }
        let mut submodules = Vec::new();
        for (target, mut files) in targets.iter().zip(restored) {
            submodules.append(&mut files.submodules);
            git.remove_exposed(folder(target.scope), files).await;
        }
        drop_snapshots(git, &saved).await;
        for folder in &saved {
            delete_refs(git, folder, &folder.left).await;
        }
        Ok((targets.len() == all.len()).then_some(submodules))
    }

    /// Makes [`Self::restore`] put the files back again for the same request, only in
    /// this folder, which is made anew: the mark outlives it. That folder can be
    /// gone, so git looks in `repository`, of which it is a worktree.
    pub async fn forget_restore(
        &self,
        request: &str,
        scope: &CheckpointScope,
        repository: &Path,
    ) -> Result<(), talia_git::Error> {
        let name = self.ref_of(scope, 0);
        let (done, anew) = (rewound_ref(&name, request), made_anew_ref(&name, request));
        let _writer = self.writer(scope).await;
        let git = self.git();
        git.rename_checkpoint_ref(repository, &done, &anew).await?;
        // Nor is it half restored.
        let begun = begun_ref(&name, request);
        git.delete_checkpoint_refs(repository, &[begun]).await
    }

    /// What the rewind `request` did in the folder before.
    pub(crate) async fn unfinished(
        &self,
        request: &str,
        scope: &CheckpointScope,
    ) -> Result<Unfinished, talia_git::Error> {
        let name = self.ref_of(scope, 0);
        let first = pre_rewind_ref(&name);
        let mut refs = { self.git().list_checkpoint_refs(folder(scope), &first) }.await?;
        let is_done = refs.contains(&rewound_ref(&name, request));
        let is_made_anew = refs.contains(&made_anew_ref(&name, request));
        refs.retain(|name| snapshot_number(&first, name).is_some());
        Ok(Unfinished {
            is_done,
            is_made_anew,
            snapshots: refs,
        })
    }

    /// Saves the files of a folder before it goes back.
    async fn save<'a>(
        &self,
        request: &str,
        target: RestoreTarget<'a>,
    ) -> Result<Saved<'a>, RestoreFailure> {
        let (git, cwd) = (self.git(), folder(target.scope));
        let first = pre_rewind_ref(&self.ref_of(target.scope, 0));
        // One that an earlier rewind left is the only copy of how the folder was
        // then, and not how it is now. Upstream puts that one back when this one
        // fails too, and what was done since is lost.
        let left = git.list_checkpoint_refs(cwd, &first).await?;
        // The others are marks.
        let last = { left.iter() }.max_by_key(|name| snapshot_number(&first, name).unwrap_or(0));
        let last = last.and_then(|name| Some((name.clone(), snapshot_number(&first, name)?)));
        let before = match &last {
            Some((_, number)) => {
                tracing::info!(cwd = %cwd.display(), ?left, "an earlier rewind left how the folder was then");
                format!("{first}-{}", number + 1)
            }
            None => first,
        };
        let name = &target.checkpoint.r#ref;
        let folders = git.save_files(cwd, &before, name, target.exclude_paths);
        let folders = folders.await.map_err(|error| match error.is_cancelled() {
            true => error.into(),
            false => RestoreFailure::NotSaved(Box::new(error)),
        })?;
        let submodules = folders.iter().skip(1).map(|it| it.cwd.clone());
        let begun = begun_ref(&self.ref_of(target.scope, 0), request);
        let was_cut_off = left.contains(&begun);
        let saved = Saved {
            target,
            before,
            begun: (!was_cut_off).then_some(begun),
            left,
            submodules: submodules.collect(),
            folders,
        };
        let may_begin = async {
            // What the attempt that was cut off left is of its snapshot or of the
            // checkpoint, file by file. All else somebody did since, who does not
            // expect that the undo goes on.
            if let Some((last, _)) = last.filter(|_| was_cut_off) {
                let since = work_since(git, &saved, &last).await?;
                if !since.is_empty() {
                    return Err(RestoreFailure::ChangedSince(since));
                }
            }
            if let Some(begun) = &saved.begun {
                git.mark_checkpoint(cwd, &saved.before, begun).await?;
            }
            Ok(())
        };
        if let Err(failure) = may_begin.await {
            let git = git.with_cancel(CancellationToken::new());
            delete_refs(&git, &saved, std::slice::from_ref(&saved.before)).await;
            return Err(failure);
        }
        Ok(saved)
    }

    /// The refs of checkpoints that a rewind discarded.
    pub async fn delete_stale_refs(
        &self,
        scope: &CheckpointScope,
        checkpoints: &[Checkpoint],
    ) -> Result<(), talia_git::Error> {
        let refs = checkpoints.iter().flat_map(|checkpoint| {
            let name = checkpoint.r#ref.to_string();
            let start = (checkpoint.ordinal_within_scope > 1).then(|| turn_start_ref(&name));
            [Some(name), start].into_iter().flatten()
        });
        let mut refs: Vec<_> = refs.collect();
        if self.is_imported(scope) {
            // The others are still those of the server it came from.
            let name = self.ref_of(scope, 0);
            let own = name.strip_suffix('0').unwrap_or(&name);
            refs.retain(|name| name.starts_with(own));
        }
        let _writer = self.writer(scope).await;
        let git = self.git();
        git.delete_checkpoint_refs(folder(scope), &refs).await
    }
}

/// The number in the name of a folder's snapshot from before a rewind.
fn snapshot_number(first: &str, name: &str) -> Option<u64> {
    match name.strip_prefix(first)?.strip_prefix('-') {
        Some(number) => number.parse().ok(),
        None => Some(1),
    }
}

/// The files that are neither as in the snapshot `last` nor as in the checkpoint.
async fn work_since(
    git: &GitDriver,
    saved: &Saved<'_>,
    last: &str,
) -> Result<Vec<String>, RestoreFailure> {
    let root = folder(saved.target.scope);
    let states = [last, saved.target.checkpoint.r#ref.as_str()];
    let mut since = Vec::new();
    for folder in &saved.folders {
        let names = git.differ_from_all(&folder.cwd, &saved.before, &states);
        let below = folder.cwd.strip_prefix(root).unwrap_or(Path::new(""));
        let names = names.await?.into_iter();
        since.extend(names.map(|name| below.join(name).display().to_string()));
    }
    Ok(since)
}

async fn delete_refs(git: &GitDriver, saved: &Saved<'_>, refs: &[String]) {
    let cwd = folder(saved.target.scope);
    for cwd in std::iter::once(cwd).chain(saved.submodules.iter().map(PathBuf::as_path)) {
        // Upstream too says nothing when this fails.
        let _ = git.delete_checkpoint_refs(cwd, refs).await;
    }
}

async fn drop_snapshots(git: &GitDriver, saved: &[Saved<'_>]) {
    // Also when the restore was cancelled.
    let git = git.with_cancel(CancellationToken::new());
    for folder in saved {
        let refs: Vec<_> = { folder.begun.iter() }
            .chain([&folder.before])
            .cloned()
            .collect();
        delete_refs(&git, folder, &refs).await;
    }
}

/// The way back for the folders up to `last`, in which the restore stopped. One
/// that cannot be put back does not stop the others, and keeps its snapshot.
async fn put_all_back(
    git: &GitDriver,
    saved: &[Saved<'_>],
    last: usize,
    stopped: Stopped,
) -> RestoreFailure {
    let git = git.with_cancel(CancellationToken::new());
    let mut kept = Vec::new();
    let (touched, untouched) = saved.split_at(last + 1);
    drop_snapshots(&git, untouched).await;
    for (at, folder) in touched.iter().enumerate().rev() {
        let RestoreTarget {
            scope,
            exclude_paths,
            ..
        } = folder.target;
        let (cwd, before) = (crate::service::folder(scope), &folder.before);
        let own = Submodules::These(folder.submodules.clone());
        if let Err(error) = put(&git, scope, before, own, exclude_paths).await {
            // Neither went into a submodule.
            let is_in_root = matches!(error, Stopped::InRoot(_)) && {
                at == last && matches!(stopped, Stopped::InRoot(_))
            };
            let error = RestoreFailure::from(error);
            tracing::warn!(
                cwd = %scope.cwd,
                before,
                error = &error as &dyn std::error::Error,
                "a failed rewind could not put a folder back"
            );
            // With a locked index neither did anything, and the next try can do it.
            if !(is_in_root && is_as_saved(&git, cwd, before, exclude_paths).await) {
                // The snapshot stays: it can be the only copy.
                kept.push(KeptSnapshot {
                    before: before.clone(),
                    repository: repository_name(scope),
                });
                continue;
            }
        }
        drop_snapshots(&git, std::slice::from_ref(folder)).await;
    }
    kept.reverse();
    let source = stopped.into();
    match kept.is_empty() {
        true => source,
        false => RestoreFailure::NotPutBack {
            kept,
            source: Box::new(source),
        },
    }
}

/// Where a restore ended.
enum Stopped {
    InRoot(RestoreFailure),
    /// The root was restored.
    InSubmodule(RestoreFailure),
}

impl From<Stopped> for RestoreFailure {
    fn from(stopped: Stopped) -> Self {
        match stopped {
            Stopped::InRoot(failure) | Stopped::InSubmodule(failure) => failure,
        }
    }
}

/// Whether the folder without its submodules is as `before` has it.
async fn is_as_saved(git: &GitDriver, cwd: &Path, before: &str, exclude_paths: &[String]) -> bool {
    let now = Capture {
        cwd: cwd.to_owned(),
        checkpoint_ref: format!("{before}-now"),
        previous_checkpoint_ref: Some(before.to_owned()),
        exclude_paths: exclude_paths.to_vec(),
        ..Capture::default()
    };
    let compared = git.capture_checkpoint(&now).await;
    let _ = git.delete_checkpoint_refs(cwd, &[now.checkpoint_ref]).await;
    matches!(compared, Ok(Some(range)) if range.unchanged)
}

async fn put(
    git: &GitDriver,
    scope: &CheckpointScope,
    checkpoint_ref: &str,
    submodules: Submodules,
    exclude_paths: &[String],
) -> Result<RestoredFiles, Stopped> {
    let has_submodules = matches!(&submodules, Submodules::Saved(saved) if saved.len() > 1);
    let restore = Restore {
        cwd: folder(scope).to_owned(),
        checkpoint_ref: checkpoint_ref.to_owned(),
        submodules,
        exclude_paths: exclude_paths.to_vec(),
        ..Restore::default()
    };
    let restored = git.restore_checkpoint(&restore).await;
    let restored = restored.map_err(|error| match error.is_cancelled() && has_submodules {
        // It does not say where.
        true => Stopped::InSubmodule(error.into()),
        false => Stopped::InRoot(error.into()),
    })?;
    let mut restored = restored.ok_or(Stopped::InRoot(RestoreFailure::RefGone))?;
    // Upstream says nothing of a submodule that failed, and drops the snapshot.
    if restored.failed.is_empty() {
        return Ok(restored);
    }
    let source = restored.failed.remove(0);
    let name = match &source {
        talia_git::Error::Exit(exit) => exit.at.cwd.strip_prefix(folder(scope)).ok(),
        _ => None,
    };
    Err(Stopped::InSubmodule(
        match name.filter(|name| *name != Path::new("")) {
            Some(name) => RestoreFailure::Submodule {
                name: name.display().to_string(),
                source: Box::new(source),
            },
            None => source.into(),
        },
    ))
}
