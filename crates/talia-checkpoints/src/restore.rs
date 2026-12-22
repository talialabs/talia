//! Putting a folder back to a checkpoint, and dropping the refs of discarded
//! ones (`CheckpointService.restore`, `deleteStaleRefs`).

use talia_contracts::OrchestrationV2CheckpointStatus as Status;
use talia_git::{Capture, GitDriver, Restore, turn_start_ref};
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
        let capture = Capture {
            cwd: cwd.to_owned(),
            checkpoint_ref: before.clone(),
            ..Capture::default()
        };
        git.capture_checkpoint(&capture).await?;
        let done = put(git, scope, &checkpoint.r#ref, Some(&before)).await;
        // From here on also when the restore was cancelled.
        let git = git.with_cancel(CancellationToken::new());
        if done.is_err()
            && let Err(error) = put(&git, scope, &before, None).await
        {
            // The snapshot stays: it is the only copy.
            tracing::warn!(
                cwd = %scope.cwd,
                before,
                error = &error as &dyn std::error::Error,
                "a failed rewind left a folder partly restored"
            );
            return done;
        }
        // The earlier ones go once a rewind has succeeded.
        let mut over = if done.is_ok() { left } else { Vec::new() };
        over.push(before);
        // Upstream too says nothing when this fails.
        let _ = git.delete_checkpoint_refs(cwd, &over).await;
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

async fn put(
    git: &GitDriver,
    scope: &CheckpointScope,
    checkpoint_ref: &str,
    snapshot_ref: Option<&str>,
) -> Result<(), RestoreFailure> {
    let restore = Restore {
        cwd: folder(scope).to_owned(),
        checkpoint_ref: checkpoint_ref.to_owned(),
        snapshot_ref: snapshot_ref.map(str::to_owned),
        ..Restore::default()
    };
    let failed = git.restore_checkpoint(&restore).await?;
    let mut failed = failed.ok_or(RestoreFailure::RefGone)?.into_iter();
    // Upstream says nothing of a submodule that failed, and drops the snapshot.
    failed.next().map_or(Ok(()), |error| Err(error.into()))
}
