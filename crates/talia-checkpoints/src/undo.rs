//! What a rewind with files does to the repositories of a task folder, which
//! have checkpoints of their own (`CheckpointRollbackService.ts:380-440`).

use std::path::Path;

use talia_app::Want;
use talia_contracts::{
    OrchestrationV2AppThreadRollbackUnrestored as Unrestored,
    OrchestrationV2CheckpointStatus as Status, TrimmedNonEmptyString,
};
use talia_kernel::{Cause, Reads, RecordFilter, ThreadRepositories, ThreadTaskFolder};
use talia_model::*;

use crate::repositories::Whereabouts;
use crate::request::is_linked;
use crate::restore::RestoreTarget;
use crate::rollback::RollbackError;
use crate::service::Checkpoints;

/// `repositoryRewindCheckpoint`: the checkpoint a repository goes back to when
/// its thread goes back to run `ordinal`. A repository has checkpoints only of
/// the runs that changed it, so that can be the baseline of a later run. `None`
/// when no later run changed it, or nobody knows how it was before.
pub(crate) fn rewind_checkpoint<'a>(
    recorded: &[&'a Checkpoint],
    ordinal: u64,
) -> Option<&'a Checkpoint> {
    let first = recorded
        .iter()
        .filter(|it| it.status == Status::Ready && it.ordinal_within_scope >= ordinal)
        .min_by_key(|it| it.ordinal_within_scope)?;
    // The checkpoint of a later run holds what that run changed.
    if first.ordinal_within_scope != ordinal && first.run_id.is_some() {
        return None;
    }
    // A run between them whose snapshot failed can have changed it too.
    let unrecorded = recorded.iter().any(|it| {
        it.run_id.is_some()
            && matches!(it.status, Status::Error | Status::Missing)
            && it.ordinal_within_scope > ordinal
            && it.ordinal_within_scope < first.ordinal_within_scope
    });
    (!unrecorded).then_some(first)
}

/// The task folder a thread works in.
pub(crate) async fn task_folder(
    repositories: &Want<dyn ThreadRepositories>,
    thread: &Thread,
) -> Result<Option<ThreadTaskFolder>, Cause> {
    match (repositories.get(), &thread.worktree_path) {
        (Some(repositories), Some(worktree)) => repositories.task_folder(worktree).await,
        _ => Ok(None),
    }
}

/// Whether there is something to go back to although the thread's own folder has
/// no checkpoint: a project folder that is only linked is no repository, but
/// the repositories in its task folder are.
pub(crate) fn restores_repositories(
    task: Option<&ThreadTaskFolder>,
    records: &ThreadRecords,
    ordinal: u64,
) -> bool {
    let mut scopes = records.checkpoint_scopes.iter();
    task.is_some_and(is_linked)
        && scopes.any(|scope| {
            let recorded = of_scope(&records.checkpoints, &scope.id);
            scope.repository_path.is_some() && rewind_checkpoint(&recorded, ordinal).is_some()
        })
}

fn of_scope<'a>(checkpoints: &'a [Checkpoint], scope: &CheckpointScopeId) -> Vec<&'a Checkpoint> {
    let own = checkpoints.iter().filter(|it| it.scope_id == *scope);
    own.collect()
}

/// Whether a discarded run changed the repository.
fn changed_after(recorded: &[&Checkpoint], ordinal: u64) -> bool {
    recorded.iter().any(|it| {
        it.ordinal_within_scope > ordinal
            && it.status != Status::Stale
            && (it.status == Status::Ready || it.run_id.is_some())
    })
}

/// The folders of a rewind with files.
#[derive(Default)]
pub struct Folders {
    /// The thread's own and those of its repositories.
    scopes: Vec<CheckpointScope>,
    targets: Vec<(CheckpointScope, Checkpoint)>,
    /// The names of the repositories that a discarded run changed and that stay
    /// as they are, because nobody knows how they were before.
    unrestored: Vec<TrimmedNonEmptyString>,
}

impl Folders {
    /// Chosen before the agent's conversation goes back, so that a rewind with
    /// nothing to restore is refused.
    pub async fn choose(
        checkpoints: &Checkpoints,
        reads: &dyn Reads,
        thread: &Thread,
        (root, checkpoint): (&CheckpointScope, &Checkpoint),
        ordinal: u64,
        task: Option<&ThreadTaskFolder>,
    ) -> Result<Self, RollbackError> {
        let repositories = if task.is_some() {
            let found = checkpoints.repository_scopes_if_readable(root, Whereabouts::of(thread));
            // Unknown repositories are not none: their changes would stay
            // without a word.
            found.await.ok_or(RollbackError::RepositoriesUnreadable)?
        } else {
            Vec::new()
        };
        let (recorded, known) = if task.is_some() {
            let fields = [RecordField::Checkpoints, RecordField::CheckpointScopes];
            let read = reads.thread_records(&thread.id, &fields, RecordFilter::default());
            let read = read.await?;
            (read.checkpoints, read.checkpoint_scopes)
        } else {
            (Vec::new(), Vec::new())
        };
        let mut folders = Self::default();
        if checkpoint.status == Status::Ready {
            folders.targets.push((root.clone(), checkpoint.clone()));
        }
        for scope in &repositories {
            let recorded = of_scope(&recorded, &scope.id);
            if let Some(target) = rewind_checkpoint(&recorded, ordinal) {
                folders.targets.push((scope.clone(), target.clone()));
                continue;
            }
            if changed_after(&recorded, ordinal) {
                tracing::warn!(
                    thread_id = %thread.id,
                    cwd = %scope.cwd,
                    "a rewind leaves a repository as it is: it has no snapshot from before"
                );
                folders.unrestored.extend(name_of(scope));
            }
        }
        // One that somebody checked out in the folder can be removed again. What
        // the runs did there is on its branch; upstream says nothing of it.
        let is_gone = |scope: &&CheckpointScope| {
            scope.repository_path.is_some() && repositories.iter().all(|it| it.id != scope.id)
        };
        for scope in known.iter().filter(is_gone) {
            if changed_after(&of_scope(&recorded, &scope.id), ordinal) {
                tracing::warn!(
                    thread_id = %thread.id,
                    cwd = %scope.cwd,
                    "a rewind leaves out a repository that the thread no longer reaches"
                );
                folders.unrestored.extend(name_of(scope));
            }
        }
        folders.scopes.push(root.clone());
        folders.scopes.extend(repositories);
        if folders.targets.is_empty() {
            return Err(RollbackError::InvalidTarget);
        }
        Ok(folders)
    }

    /// What the client is told of the repositories that stay as they are.
    pub fn unrestored(&self, request_id: &CommandId) -> Option<Unrestored> {
        (!self.unrestored.is_empty()).then(|| Unrestored {
            request_id: request_id.clone(),
            repositories: self.unrestored.clone(),
        })
    }

    pub async fn restore(&self, checkpoints: &Checkpoints) -> Result<(), RollbackError> {
        let targets = self.targets.iter();
        let targets: Vec<_> = targets
            .map(|(scope, checkpoint)| RestoreTarget { scope, checkpoint })
            .collect();
        Ok(checkpoints.restore_all(&targets, &self.scopes).await?)
    }
}

fn name_of(scope: &CheckpointScope) -> Option<TrimmedNonEmptyString> {
    scope.label.clone().or_else(|| {
        let name = Path::new(scope.cwd.as_str()).file_name()?;
        TrimmedNonEmptyString::new(name.to_string_lossy()).ok()
    })
}

/// `rollbackUnrestored`, on the thread.
pub(crate) fn unrestored_event(
    thread: &Thread,
    unrestored: Unrestored,
    now: Timestamp,
) -> EventDraft {
    let updated = Thread {
        rollback_unrestored: Some(Some(unrestored)),
        updated_at: now,
        ..thread.clone()
    };
    let updated = EventBody::ThreadMetadataUpdated(Box::new(updated));
    let updated = EventDraft::new(thread.id.clone(), now, updated);
    updated.instance(thread.provider_instance_id.clone())
}
