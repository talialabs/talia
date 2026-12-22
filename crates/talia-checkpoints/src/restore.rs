//! Putting a folder back to a checkpoint, and dropping the refs of discarded
//! ones (`CheckpointService.restore`, `deleteStaleRefs`).

use std::path::Path;

use talia_contracts::OrchestrationV2CheckpointStatus as Status;
use talia_git::{Capture, GitDriver, Restore, Submodules, turn_start_ref};
use talia_model::*;
use tokio_util::sync::CancellationToken;

use crate::records::pre_rewind_ref;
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
    pub async fn restore(
        &self,
        scope: &CheckpointScope,
        checkpoint: &Checkpoint,
    ) -> Result<(), RestoreError> {
        let restored = self.restore_folder(scope, checkpoint).await;
        restored.map_err(|source| RestoreError {
            scope_id: scope.id.clone(),
            checkpoint_id: derive::checkpoint(
                &scope.id,
                &checkpoint.ordinal_within_scope.to_string(),
            ),
            source,
        })
    }

    async fn restore_folder(
        &self,
        scope: &CheckpointScope,
        checkpoint: &Checkpoint,
    ) -> Result<(), RestoreFailure> {
        if checkpoint.status != Status::Ready {
            return Err(RestoreFailure::NotReady(checkpoint.status));
        }
        let (git, cwd) = (self.git(), folder(scope));
        if !git.has_checkpoint_ref(cwd, &checkpoint.r#ref).await? {
            return Err(RestoreFailure::RefGone);
        }
        let _writer = self.writer(scope).await;
        // One that an earlier rewind left is the only copy of how the folder was
        // then, and not how it is now. Upstream puts that one back when this one
        // fails too, and what was done since is lost.
        let first = pre_rewind_ref(&self.ref_of(scope, 0));
        let mut before = first.clone();
        let mut left = Vec::new();
        while git.has_checkpoint_ref(cwd, &before).await? {
            left.push(before);
            before = format!("{first}-{}", left.len() + 1);
        }
        if !left.is_empty() {
            tracing::info!(cwd = %scope.cwd, ?left, "an earlier rewind left how the folder was then");
        }
        let saved = git.save_files(cwd, &before, &checkpoint.r#ref).await?;
        let own = Submodules::Saved(saved.clone());
        let done = put(git, scope, &checkpoint.r#ref, own).await;
        // From here on also when the restore was cancelled.
        let git = git.with_cancel(CancellationToken::new());
        if let Err(stopped) = &done
            && let Err(error) = put(&git, scope, &before, Submodules::These(saved.clone())).await
        {
            // The snapshot stays: it can be the only copy.
            let error = RestoreFailure::from(error);
            tracing::warn!(
                cwd = %scope.cwd,
                before,
                error = &error as &dyn std::error::Error,
                "a failed rewind could not put a folder back"
            );
            // With a locked index neither did anything, and the next try can do it.
            if matches!(stopped, Stopped::InRoot(_)) && is_as_saved(&git, cwd, &before).await {
                return done.map_err(Stopped::into);
            }
            return done.map_err(|stopped| RestoreFailure::NotPutBack {
                before,
                source: Box::new(stopped.into()),
            });
        }
        let done = done.map_err(Stopped::into);
        // The earlier ones go once a rewind has succeeded.
        let mut over = if done.is_ok() { left } else { Vec::new() };
        over.push(before);
        // Upstream too says nothing when this fails.
        let _ = git.delete_checkpoint_refs(cwd, &over).await;
        for submodule in &saved {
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

/// Where a restore ended.
enum Stopped {
    InRoot(RestoreFailure),
    /// The root was restored.
    InSubmodule(talia_git::Error),
}

impl From<Stopped> for RestoreFailure {
    fn from(stopped: Stopped) -> Self {
        match stopped {
            Stopped::InRoot(failure) => failure,
            Stopped::InSubmodule(error) => error.into(),
        }
    }
}

/// Whether the folder without its submodules is as `before` has it.
async fn is_as_saved(git: &GitDriver, cwd: &Path, before: &str) -> bool {
    let now = Capture {
        cwd: cwd.to_owned(),
        checkpoint_ref: format!("{before}-now"),
        previous_checkpoint_ref: Some(before.to_owned()),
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
) -> Result<(), Stopped> {
    let has_submodules = matches!(&submodules, Submodules::Saved(saved) if !saved.is_empty());
    let restore = Restore {
        cwd: folder(scope).to_owned(),
        checkpoint_ref: checkpoint_ref.to_owned(),
        submodules,
        ..Restore::default()
    };
    let failed = git.restore_checkpoint(&restore).await;
    let failed = failed.map_err(|error| match error.is_cancelled() && has_submodules {
        // It does not say where.
        true => Stopped::InSubmodule(error),
        false => Stopped::InRoot(error.into()),
    })?;
    let failed = failed.ok_or(Stopped::InRoot(RestoreFailure::RefGone))?;
    // Upstream says nothing of a submodule that failed, and drops the snapshot.
    match failed.into_iter().next() {
        Some(error) => Err(Stopped::InSubmodule(error)),
        None => Ok(()),
    }
}
