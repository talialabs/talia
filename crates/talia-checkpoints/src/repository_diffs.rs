//! What turns changed in the other repositories of a thread
//! (`CheckpointDiffQuery.repositoryDiffs`).

use std::path::{Component, Path, PathBuf};

use futures_util::{StreamExt as _, TryStreamExt as _, stream};
use talia_contracts::{
    OrchestrationV2CheckpointStatus as Status, ThreadTurnRepositoryDiff as RepositoryDiff,
    TrimmedNonEmptyString,
};
use talia_git::{CheckpointDiff, DiffFormat, GitDriver, turn_start_ref};
use talia_model::*;

use crate::Checkpoints;
use crate::diff::{DiffError, Turns, patch_between};
use crate::repositories::{AT_ONCE, Nested};

/// The repositories that a thread's records name.
pub(crate) struct OfRepositories<'a> {
    pub git: &'a GitDriver,
    pub records: &'a ThreadRecords,
    pub turns: Turns,
    pub ignore_whitespace: bool,
}

/// `path.relative`, with `/`.
fn relative(from: &Path, to: &Path) -> String {
    let mut from = from.components().peekable();
    let mut to = to.components().peekable();
    while from.peek().is_some() && from.peek() == to.peek() {
        from.next();
        to.next();
    }
    let up = from.map(|_| Component::ParentDir);
    let path: PathBuf = up.chain(to).collect();
    path.to_string_lossy().into_owned()
}

/// One that cannot be read is left out; the others are still worth showing.
fn unless_cancelled(scope: &CheckpointScope, error: DiffError) -> Result<(), DiffError> {
    match &error {
        DiffError::Git(git) if git.is_cancelled() => return Err(error),
        _ => {}
    }
    tracing::warn!(scope = %scope.id, %error, "no patch of a repository");
    Ok(())
}

impl OfRepositories<'_> {
    fn scopes(&self) -> impl Iterator<Item = &CheckpointScope> {
        let scopes = self.records.checkpoint_scopes.iter();
        scopes.filter(|scope| scope.repository_path.is_some())
    }

    /// The folders that each patch leaves to another; `None` for a thread
    /// without further repositories. `own` is the scope of its folder.
    pub async fn nested(&self, checkpoints: &Checkpoints, own: &CheckpointScope) -> Option<Nested> {
        self.scopes().next()?;
        // A folder that became a repository after the turns belongs to the
        // thread's own patch.
        let had_checkpoint = |scope: &&CheckpointScope| {
            self.records.checkpoints.iter().any(|it| {
                it.scope_id == scope.id
                    && it.run_id.is_some()
                    && it.ordinal_within_scope <= self.turns.to
            })
        };
        let scopes = [own]
            .into_iter()
            .chain(self.scopes().filter(had_checkpoint));
        Some(checkpoints.nested_scope_paths(scopes).await)
    }

    /// The first and the last snapshot of a repository in the range. Only turns
    /// that changed it have records, each with the baseline before it. `None`:
    /// no turn did (`repositoryDiffRange`).
    fn range(&self, scope: &CheckpointScope) -> Option<(&Checkpoint, &Checkpoint)> {
        let turns = self.turns.from..=self.turns.to;
        let mut ready: Vec<_> = self
            .records
            .checkpoints
            .iter()
            .filter(|it| {
                it.scope_id == scope.id
                    && it.status == Status::Ready
                    && turns.contains(&it.ordinal_within_scope)
            })
            .collect();
        ready.sort_by_key(|it| it.ordinal_within_scope);
        let from = *ready.first()?;
        let to = *ready.iter().rfind(|it| it.run_id.is_some())?;
        (from.id != to.id).then_some((from, to))
    }

    /// One turn starts from the folder its agent saw, which an undo can have left
    /// different from the turn before it.
    async fn after_undo(&self, comparison: CheckpointDiff) -> CheckpointDiff {
        if self.turns.to != self.turns.from + 1 {
            return comparison;
        }
        let start = turn_start_ref(&comparison.to_ref);
        match self.git.has_checkpoint_ref(&comparison.cwd, &start).await {
            Ok(true) => CheckpointDiff {
                from_ref: start,
                ..comparison
            },
            _ => comparison,
        }
    }

    async fn is_empty(&self, comparison: &CheckpointDiff) -> Result<bool, DiffError> {
        let numstat = CheckpointDiff {
            format: DiffFormat::Numstat,
            ..comparison.clone()
        };
        Ok(self.git.diff_checkpoints(&numstat).await?.is_empty())
    }

    /// The patches together take at most `room` bytes.
    pub async fn patches(
        &self,
        own: &CheckpointScope,
        nested: &Nested,
        mut room: usize,
    ) -> Result<Vec<RepositoryDiff>, DiffError> {
        // Most are untouched. This finds the few that changed before any patch
        // is made.
        let compared = self.scopes().filter_map(|scope| {
            let (from, to) = self.range(scope)?;
            let comparison = CheckpointDiff {
                cwd: scope.cwd.as_str().into(),
                from_ref: from.r#ref.to_string(),
                to_ref: to.r#ref.to_string(),
                ignore_whitespace: self.ignore_whitespace,
                exclude_paths: nested.get(&scope.id).cloned().unwrap_or_default(),
                ..CheckpointDiff::default()
            };
            Some(async move {
                let comparison = self.after_undo(comparison).await;
                match self.is_empty(&comparison).await {
                    Ok(empty) => Ok((!empty).then_some((scope, comparison))),
                    Err(error) => unless_cancelled(scope, error).map(|()| None),
                }
            })
        });
        let compared: Vec<_> = compared.map(Box::pin).collect();
        let changed: Vec<Option<_>> = stream::iter(compared)
            .buffered(AT_ONCE)
            .try_collect::<Vec<_>>()
            .await?;
        let mut patches = Vec::new();
        for (scope, comparison) in changed.into_iter().flatten() {
            let diff = match patch_between(self.git, comparison, room).await {
                Ok(diff) => diff,
                Err(error) => {
                    unless_cancelled(scope, error)?;
                    continue;
                }
            };
            if diff.is_empty() {
                continue;
            }
            room = room.saturating_sub(diff.len());
            let cwd = Path::new(scope.cwd.as_str());
            let base = cwd.file_name().unwrap_or_default().to_string_lossy();
            let name = scope.label.clone();
            let Some(name) = name.or_else(|| TrimmedNonEmptyString::new(base.trim()).ok()) else {
                continue;
            };
            patches.push(RepositoryDiff {
                name,
                repository_path: scope
                    .repository_path
                    .clone()
                    .unwrap_or_else(|| scope.cwd.clone()),
                relative_path: relative(Path::new(own.cwd.as_str()), cwd),
                diff,
            });
        }
        Ok(patches)
    }
}
