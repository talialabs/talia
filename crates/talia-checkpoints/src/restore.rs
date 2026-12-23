//! Putting a folder back to a checkpoint, and dropping the refs of discarded
//! ones (`CheckpointService.restore`, `deleteStaleRefs`).

use std::path::{Path, PathBuf};

use talia_contracts::OrchestrationV2CheckpointStatus as Status;
use talia_git::{
    Capture, GitDriver, Restore, RestoredFiles, Submodules, pre_rewind_ref, rewound_ref,
    turn_start_ref,
};
use talia_model::*;
use tokio_util::sync::CancellationToken;

use crate::service::{Checkpoints, folder};

#[derive(Debug, thiserror::Error)]
#[error("Failed to restore checkpoint {checkpoint_id} for scope {scope_id}.")]
pub struct RestoreError {
    pub scope_id: CheckpointScopeId,
    pub checkpoint_id: CheckpointId,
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
    /// Everything was put back.
    #[error("The submodule {name} could not be restored.")]
    Submodule {
        name: String,
        source: Box<talia_git::Error>,
    },
    /// The folder is partly restored. How it was before is only in the ref
    /// `before`, and in that of its submodules.
    #[error("The folder could not be put back. How it was is in {before}.")]
    NotPutBack {
        before: String,
        source: Box<RestoreFailure>,
    },
    #[error(transparent)]
    Git(#[from] talia_git::Error),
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
    /// `exclude_paths`: folders in it that have checkpoints of their own, and stay
    /// as they are. Gives the submodules that went back with it, unless it was done
    /// before.
    pub async fn restore(
        &self,
        request: &str,
        scope: &CheckpointScope,
        checkpoint: &Checkpoint,
        exclude_paths: &[String],
    ) -> Result<Option<Vec<PathBuf>>, RestoreError> {
        let restored = self.restore_folder(request, scope, checkpoint, exclude_paths);
        let restored = restored.await;
        restored.map_err(|source| RestoreError {
            scope_id: scope.id.clone(),
            checkpoint_id: derive::checkpoint(
                &scope.id,
                &checkpoint.ordinal_within_scope.to_string(),
            ),
            source,
        })
    }

    /// Makes [`Self::restore`] put the files back again for the same request, for
    /// a folder that is made anew: the mark outlives it. That folder can be gone, so
    /// git looks in `repository`, of which it is a worktree.
    pub async fn forget_restore(
        &self,
        request: &str,
        scope: &CheckpointScope,
        repository: &Path,
    ) -> Result<(), talia_git::Error> {
        let done = rewound_ref(&self.ref_of(scope, 0), request);
        let _writer = self.writer(scope).await;
        let git = self.git();
        git.delete_checkpoint_refs(repository, &[done]).await
    }

    /// Whether the rewind `request` has put the files back, and the refs of how
    /// the folder was before rewinds that did not end.
    pub(crate) async fn unfinished(
        &self,
        request: &str,
        scope: &CheckpointScope,
    ) -> Result<(bool, Vec<String>), talia_git::Error> {
        let name = self.ref_of(scope, 0);
        let first = pre_rewind_ref(&name);
        let mut refs = { self.git().list_checkpoint_refs(folder(scope), &first) }.await?;
        let is_done = refs.contains(&rewound_ref(&name, request));
        refs.retain(|name| snapshot_number(&first, name).is_some());
        Ok((is_done, refs))
    }

    async fn restore_folder(
        &self,
        request: &str,
        scope: &CheckpointScope,
        checkpoint: &Checkpoint,
        exclude_paths: &[String],
    ) -> Result<Option<Vec<PathBuf>>, RestoreFailure> {
        if checkpoint.status != Status::Ready {
            return Err(RestoreFailure::NotReady(checkpoint.status));
        }
        let (git, cwd) = (self.git(), folder(scope));
        let checkpoint_name = self.ref_of(scope, 0);
        let first = pre_rewind_ref(&checkpoint_name);
        let is_done = rewound_ref(&checkpoint_name, request);
        if git.has_checkpoint_ref(cwd, &is_done).await? {
            return Ok(None);
        }
        if !git.has_checkpoint_ref(cwd, &checkpoint.r#ref).await? {
            return Err(RestoreFailure::RefGone);
        }
        let _writer = self.writer(scope).await;
        // One that an earlier rewind left is the only copy of how the folder was
        // then, and not how it is now. Upstream puts that one back when this one
        // fails too, and what was done since is lost.
        let refs = git.list_checkpoint_refs(cwd, &first).await?;
        let number = |name: &String| snapshot_number(&first, name);
        // The others are marks of rewinds that are done.
        let (mut left, marks): (Vec<_>, Vec<_>) =
            refs.into_iter().partition(|name| number(name).is_some());
        let before = match left.iter().filter_map(number).max() {
            Some(last) => format!("{first}-{}", last + 1),
            None => first.clone(),
        };
        if !left.is_empty() {
            tracing::info!(cwd = %scope.cwd, ?left, "an earlier rewind left how the folder was then");
        }
        let saved = git.save_files(cwd, &before, &checkpoint.r#ref, exclude_paths);
        let saved = saved.await;
        let saved = saved.map_err(|error| match error.is_cancelled() {
            true => error.into(),
            false => RestoreFailure::NotSaved(Box::new(error)),
        })?;
        let submodules: Vec<_> = { saved.iter().skip(1) }
            .map(|folder| folder.cwd.clone())
            .collect();
        let own = Submodules::Saved(saved);
        let done = put(git, scope, &checkpoint.r#ref, own, exclude_paths).await;
        // From here on also when the restore was cancelled.
        let git = git.with_cancel(CancellationToken::new());
        let (done, over) = match done {
            Ok(mut restored) => {
                let restored_too = std::mem::take(&mut restored.submodules);
                let marked = git.mark_checkpoint(cwd, &checkpoint.r#ref, &is_done);
                if let Err(error) = marked.await {
                    let error = &error as &dyn std::error::Error;
                    tracing::warn!(cwd = %scope.cwd, error, "a rewind that is done has no mark");
                }
                git.remove_exposed(cwd, restored).await;
                // The earlier ones go once a rewind has succeeded.
                left.push(before);
                left.extend(marks);
                (Ok(Some(restored_too)), left)
            }
            Err(stopped) => {
                let back = Submodules::These(submodules.clone());
                if let Err(error) = put(&git, scope, &before, back, exclude_paths).await {
                    // Neither went into a submodule.
                    let is_in_root =
                        matches!((&stopped, &error), (Stopped::InRoot(_), Stopped::InRoot(_)));
                    let error = RestoreFailure::from(error);
                    tracing::warn!(
                        cwd = %scope.cwd,
                        before,
                        error = &error as &dyn std::error::Error,
                        "a failed rewind could not put a folder back"
                    );
                    // With a locked index neither did anything, and the next try can
                    // do it.
                    let is_untouched =
                        is_in_root && is_as_saved(&git, cwd, &before, exclude_paths).await;
                    if !is_untouched {
                        // The snapshot stays: it can be the only copy.
                        return Err(RestoreFailure::NotPutBack {
                            before,
                            source: Box::new(stopped.into()),
                        });
                    }
                }
                (Err(stopped.into()), vec![before])
            }
        };
        // Upstream too says nothing when this fails.
        let _ = git.delete_checkpoint_refs(cwd, &over).await;
        for submodule in &submodules {
            let _ = git.delete_checkpoint_refs(submodule, &over).await;
        }
        done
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
