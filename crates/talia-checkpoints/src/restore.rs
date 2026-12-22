//! Putting a folder back to a checkpoint, and dropping the refs of discarded
//! ones (`CheckpointService.restore`, `deleteStaleRefs`).

use talia_contracts::OrchestrationV2CheckpointStatus as Status;
use talia_git::{Capture, CheckpointDiff, DiffFormat, GitDriver, Restore, turn_start_ref};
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

/// A folder, and the checkpoint it goes back to.
#[derive(Clone, Copy)]
pub struct RestoreTarget<'a> {
    pub scope: &'a CheckpointScope,
    pub checkpoint: &'a Checkpoint,
}

impl RestoreTarget<'_> {
    fn failed(&self, source: RestoreFailure) -> RestoreError {
        let ordinal = self.checkpoint.ordinal_within_scope.to_string();
        RestoreError {
            scope_id: self.scope.id.clone(),
            checkpoint_id: derive::checkpoint(&self.scope.id, &ordinal),
            source,
        }
    }
}

/// How a folder was before a restore changed it.
struct Before<'a> {
    scope: &'a CheckpointScope,
    exclude_paths: &'a [String],
    /// Where to put it back to when the restore fails.
    checkpoint_ref: String,
    /// The refs to delete then, and after a restore that worked.
    after_failure: Vec<String>,
    after_success: Vec<String>,
    /// Where to note how the folder was left when it cannot be put back.
    left_ref: String,
}

impl Checkpoints {
    /// Puts files and index of one folder back to a checkpoint.
    pub async fn restore(
        &self,
        scope: &CheckpointScope,
        checkpoint: &Checkpoint,
    ) -> Result<(), RestoreError> {
        let target = RestoreTarget { scope, checkpoint };
        self.restore_all(&[target], std::slice::from_ref(scope))
            .await
    }

    /// Puts files and index of several folders back to their checkpoints: all
    /// or none. A restore that fails or is cancelled puts back the contents from
    /// before it, in every folder. What was staged is not staged any more in
    /// either case: a checkpoint does not know it.
    ///
    /// `scopes`: every folder of the thread that has checkpoints, so that none
    /// is changed together with the folder around it.
    pub async fn restore_all(
        &self,
        targets: &[RestoreTarget<'_>],
        scopes: &[CheckpointScope],
    ) -> Result<(), RestoreError> {
        // All of them before the first folder changes.
        for target in targets {
            let there = self.is_there(target).await;
            there.map_err(|source| target.failed(source))?;
        }
        let nested = self.nested_scope_paths(scopes).await;
        let mut begun = Vec::new();
        let mut done = Ok(());
        for target in targets {
            let exclude_paths = nested.get(&target.scope.id);
            let exclude_paths = exclude_paths.map_or(&[][..], Vec::as_slice);
            let restored = self.restore_folder(target, exclude_paths, &mut begun).await;
            if let Err(source) = restored {
                done = Err(target.failed(source));
                break;
            }
        }
        // From here on also when the restore was cancelled.
        let git = self.git().with_cancel(CancellationToken::new());
        // The last first: a folder is put back after those in it.
        for before in begun.iter().rev() {
            let _writer = self.writer(before.scope).await;
            let over = if done.is_ok() {
                &before.after_success
            } else {
                if let Err(error) = before.put_back(&git).await {
                    // The snapshot stays: it is the only copy.
                    tracing::warn!(
                        cwd = %before.scope.cwd,
                        before = before.checkpoint_ref,
                        error = &error as &dyn std::error::Error,
                        "a failed rewind left a folder partly restored"
                    );
                    let _ = before.note_what_is_left(&git).await;
                    continue;
                }
                &before.after_failure
            };
            // Upstream too says nothing when this fails.
            let _ = git.delete_checkpoint_refs(folder(before.scope), over).await;
        }
        done
    }

    async fn is_there(&self, target: &RestoreTarget<'_>) -> Result<(), RestoreFailure> {
        if target.checkpoint.status != Status::Ready {
            return Err(RestoreFailure::NotReady(target.checkpoint.status));
        }
        let (cwd, name) = (folder(target.scope), &target.checkpoint.r#ref);
        if self.git().has_checkpoint_ref(cwd, name).await? {
            Ok(())
        } else {
            Err(RestoreFailure::RefGone)
        }
    }

    async fn restore_folder<'a>(
        &self,
        target: &RestoreTarget<'a>,
        exclude_paths: &'a [String],
        begun: &mut Vec<Before<'a>>,
    ) -> Result<(), RestoreFailure> {
        let (git, scope) = (self.git(), target.scope);
        let cwd = folder(scope);
        let _writer = self.writer(scope).await;
        let first = pre_rewind_ref(&self.ref_of(scope, 0));
        let [since, left] = ["since", "left"].map(|end| format!("{first}-{end}"));
        let mut before = Before {
            scope,
            exclude_paths,
            checkpoint_ref: first.clone(),
            after_failure: vec![first.clone()],
            after_success: vec![first.clone(), since.clone(), left.clone()],
            left_ref: left.clone(),
        };
        // An earlier rewind failed and could not be undone. As long as nobody
        // worked in the folder since, its snapshot is still how the folder should
        // be; afterwards it is kept, but putting it back would undo that work.
        if git.has_checkpoint_ref(cwd, &first).await? {
            git.capture_checkpoint(&before.capture(&since)).await?;
            if before.is_same(git, &left, &since).await? {
                before.after_failure = before.after_success.clone();
            } else {
                before.checkpoint_ref = since.clone();
                before.after_failure = vec![since];
            }
        } else {
            git.capture_checkpoint(&before.capture(&first)).await?;
        }
        begun.push(before);
        // What this process knew of the folder no longer holds.
        self.forget(&scope.id);
        put(git, scope, exclude_paths, &target.checkpoint.r#ref).await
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

impl Before<'_> {
    fn capture(&self, checkpoint_ref: &str) -> Capture {
        Capture {
            cwd: folder(self.scope).to_owned(),
            checkpoint_ref: checkpoint_ref.to_owned(),
            exclude_paths: self.exclude_paths.to_vec(),
            ..Capture::default()
        }
    }

    async fn put_back(&self, git: &GitDriver) -> Result<(), RestoreFailure> {
        put(git, self.scope, self.exclude_paths, &self.checkpoint_ref).await
    }

    /// Not when the folder is as it should be: a locked index stops the restore
    /// before it changed anything, and the way back too.
    async fn note_what_is_left(&self, git: &GitDriver) -> talia_git::Result<()> {
        git.capture_checkpoint(&self.capture(&self.left_ref))
            .await?;
        if { self.is_same(git, &self.checkpoint_ref, &self.left_ref) }.await? {
            let left = [self.left_ref.clone()];
            git.delete_checkpoint_refs(folder(self.scope), &left)
                .await?;
        }
        Ok(())
    }

    /// Whether two snapshots have the same files.
    async fn is_same(&self, git: &GitDriver, one: &str, other: &str) -> talia_git::Result<bool> {
        let cwd = folder(self.scope);
        if !git.has_checkpoint_ref(cwd, one).await? {
            return Ok(false);
        }
        let diff = CheckpointDiff {
            cwd: cwd.to_owned(),
            from_ref: one.to_owned(),
            to_ref: other.to_owned(),
            format: DiffFormat::Numstat,
            exclude_paths: self.exclude_paths.to_vec(),
            ..CheckpointDiff::default()
        };
        Ok(git.diff_checkpoints(&diff).await?.is_empty())
    }
}

async fn put(
    git: &GitDriver,
    scope: &CheckpointScope,
    exclude_paths: &[String],
    checkpoint_ref: &str,
) -> Result<(), RestoreFailure> {
    let restore = Restore {
        cwd: folder(scope).to_owned(),
        checkpoint_ref: checkpoint_ref.to_owned(),
        exclude_paths: exclude_paths.to_vec(),
        ..Restore::default()
    };
    if git.restore_checkpoint(&restore).await? {
        Ok(())
    } else {
        Err(RestoreFailure::RefGone)
    }
}
