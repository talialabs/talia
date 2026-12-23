//! What turns changed, as a patch (`CheckpointDiffQuery.ts`):
//! `orchestration.getTurnDiff` and `orchestration.getFullThreadDiff`.

use std::path::Path;
use std::sync::Arc;

use serde_json::{Map, Value, json};
use talia_app::{Need, RpcError, RpcRequest};
use talia_contracts::{
    OrchestrationGetFullThreadDiffInput, OrchestrationGetTurnDiffInput,
    OrchestrationV2CheckpointScopeKind as ScopeKind, OrchestrationV2CheckpointStatus as Status,
    ThreadTurnDiff, ThreadTurnRepositoryDiff as RepositoryDiff,
};
use talia_git::{
    CHECKPOINT_DIFF_MAX_OUTPUT_BYTES, CheckpointDiff, DiffFile, DiffFormat, GitDriver,
    collapse_binary_format_patches, is_git_import, parse_numstat, turn_start_ref,
};
use talia_kernel::{ReadError, Reads, RecordFilter};
use talia_model::*;

use crate::capture::has_settled;
use crate::records::ref_of;
use crate::repository_diffs::OfRepositories;
use crate::{Checkpoints, SharedCheckpoints};

/// Ends a patch that was cut off (`CHECKPOINT_DIFF_TRUNCATED_MARKER`).
const TRUNCATED: &str = "\n\n[truncated]";

/// Windows' limit for a command line, less what git's own arguments take.
const MAX_PATHSPEC_CHARS: usize = 24_000;

#[derive(Debug, thiserror::Error)]
pub enum DiffError {
    #[error(
        "Checkpoint invariant violation in CheckpointDiffQuery.getTurnDiff: Thread '{thread_id}' not found."
    )]
    Thread {
        thread_id: ThreadId,
        source: ReadError,
    },
    #[error(
        "Checkpoint invariant violation in CheckpointDiffQuery.getTurnDiff: Workspace path missing for thread '{0}' when computing turn diff."
    )]
    NoFolder(ThreadId),
    #[error(
        "Checkpoint unavailable for thread {thread_id} turn {requested}: Turn diff range exceeds current turn count: requested {requested}, current {available}."
    )]
    Range {
        thread_id: ThreadId,
        requested: u64,
        available: u64,
    },
    #[error(
        "Checkpoint unavailable for thread {thread_id} turn {turn}: Checkpoint ref is unavailable for turn {turn}."
    )]
    Ref { thread_id: ThreadId, turn: u64 },
    #[error(
        "VCS operation is unsupported for unknown in VcsDriverRegistry.resolve: No supported VCS repository was detected at {0}."
    )]
    NoRepository(String),
    #[error(transparent)]
    Git(#[from] talia_git::Error),
}

impl DiffError {
    /// `Schema.Defect`: upstream's class, the message, and what is under it.
    fn defect(&self) -> Value {
        let name = match self {
            Self::Thread { .. } => "CheckpointThreadNotFoundError",
            Self::NoFolder(_) => "CheckpointWorkspacePathMissingError",
            Self::Range { .. } => "CheckpointTurnRangeUnavailableError",
            Self::Ref { .. } => "CheckpointRefUnavailableError",
            Self::NoRepository(_) => "VcsUnsupportedOperationError",
            Self::Git(error) => error.tag(),
        };
        let mut defect = Map::new();
        defect.insert("name".into(), name.into());
        defect.insert("message".into(), self.to_string().into());
        if let Self::Thread { thread_id, source } = self {
            let (name, message) = match source {
                ReadError::NotFound(_) => (
                    "ProjectionStoreThreadNotFoundError",
                    format!("No orchestration projection exists for thread {thread_id}."),
                ),
                other => ("ProjectionStoreReadError", other.to_string()),
            };
            let projection = json!({
                "name": "OrchestratorProjectionError",
                "message": format!("Failed to load orchestration projection for thread {thread_id}."),
                "cause": {"name": name, "message": message},
            });
            defect.insert("cause".into(), projection);
        }
        Value::Object(defect)
    }
}

/// The patches between checkpoints of threads.
#[derive(Clone)]
pub struct Diffs {
    reads: Need<dyn Reads>,
    checkpoints: Arc<SharedCheckpoints>,
}

/// Which turns to compare. 0 is the state before the first.
#[derive(Clone, Copy)]
pub(crate) struct Turns {
    pub from: u64,
    pub to: u64,
}

impl Diffs {
    pub fn new(reads: Need<dyn Reads>, checkpoints: Arc<SharedCheckpoints>) -> Self {
        Self { reads, checkpoints }
    }

    async fn answer(
        &self,
        request: &RpcRequest,
        thread_id: ThreadId,
        turns: Turns,
        ignore_whitespace: Option<bool>,
    ) -> Result<ThreadTurnDiff, DiffError> {
        let (diff, repositories) = if turns.from == turns.to {
            (String::new(), None)
        } else {
            let git = self.checkpoints.get().git();
            let git = git.with_cancel(request.cancelled.clone());
            let ignore_whitespace = ignore_whitespace.unwrap_or(true);
            self.turn_diff(&git, &thread_id, turns, ignore_whitespace)
                .await?
        };
        Ok(ThreadTurnDiff {
            from_turn_count: turns.from,
            to_turn_count: turns.to,
            thread_id,
            diff,
            repositories,
        })
    }

    async fn turn_diff(
        &self,
        git: &GitDriver,
        thread_id: &ThreadId,
        turns: Turns,
        ignore_whitespace: bool,
    ) -> Result<(String, Option<Vec<RepositoryDiff>>), DiffError> {
        let fields = [
            RecordField::Runs,
            RecordField::CheckpointScopes,
            RecordField::Checkpoints,
        ];
        let reads = self.reads.get();
        let records = reads.thread_records(thread_id, &fields, RecordFilter::default());
        let records = records.await.map_err(|source| DiffError::Thread {
            thread_id: thread_id.clone(),
            source,
        })?;
        let range = Range {
            git,
            checkpoints: self.checkpoints.get(),
            records: &records,
            turns,
        };
        let to = range.end()?;
        let mut scopes = records.checkpoint_scopes.iter();
        let scope = scopes
            .find(|scope| scope.id == to.scope_id)
            .ok_or_else(|| DiffError::NoFolder(thread_id.clone()))?;
        let checkpoints = self.checkpoints.get();
        let of_repositories = OfRepositories {
            git,
            records: &records,
            turns,
            ignore_whitespace,
        };
        let nested = of_repositories.nested(checkpoints, scope).await;
        // The folder was no repository then: its turns have an empty patch.
        let diff = if to.status == Status::Missing {
            String::new()
        } else {
            let from = range.start(to, scope).await?;
            let cwd = Path::new(scope.cwd.as_str());
            if git.detect_repository(cwd).await?.is_none() {
                return Err(DiffError::NoRepository(scope.cwd.to_string()));
            }
            let excluded = nested.as_ref().and_then(|nested| nested.get(&scope.id));
            let comparison = CheckpointDiff {
                cwd: cwd.to_owned(),
                from_ref: from.ok_or_else(|| range.no_ref(turns.from))?,
                to_ref: to.r#ref.to_string(),
                ignore_whitespace,
                exclude_paths: excluded.cloned().unwrap_or_default(),
                ..CheckpointDiff::default()
            };
            patch_between(git, comparison, CHECKPOINT_DIFF_MAX_OUTPUT_BYTES).await?
        };
        let repositories = match nested {
            None => None,
            Some(nested) => {
                let room = CHECKPOINT_DIFF_MAX_OUTPUT_BYTES.saturating_sub(diff.len());
                Some(of_repositories.patches(scope, &nested, room).await?)
            }
        };
        Ok((diff, repositories))
    }
}

/// Finds the two checkpoints of a range of turns.
struct Range<'a> {
    git: &'a GitDriver,
    /// Says how the refs are named.
    checkpoints: &'a Checkpoints,
    records: &'a ThreadRecords,
    turns: Turns,
}

impl Range<'_> {
    fn no_ref(&self, turn: u64) -> DiffError {
        DiffError::Ref {
            thread_id: self.records.thread.id.clone(),
            turn,
        }
    }

    /// A run that ended has a checkpoint, however it ended.
    fn is_turn(&self, run_id: &RunId) -> bool {
        let mut runs = self.records.runs.iter();
        runs.any(|run| run.id == *run_id && has_settled(run.status))
    }

    /// The checkpoints of turns. One that is `missing` counts: its folder was
    /// no repository, but the turn exists.
    fn of_turns(&self) -> impl Iterator<Item = &Checkpoint> {
        self.records.checkpoints.iter().filter(|checkpoint| {
            matches!(checkpoint.status, Status::Ready | Status::Missing)
                && checkpoint.app_run_ordinal.is_some()
                && checkpoint
                    .run_id
                    .as_ref()
                    .is_some_and(|id| self.is_turn(id))
        })
    }

    fn end(&self) -> Result<&Checkpoint, DiffError> {
        let requested = self.turns.to;
        let ordinals = self.of_turns().filter_map(|it| it.app_run_ordinal);
        let available = ordinals.max().unwrap_or(0);
        if requested > available {
            return Err(DiffError::Range {
                thread_id: self.records.thread.id.clone(),
                requested,
                available,
            });
        }
        self.of_turns()
            .find(|it| it.app_run_ordinal == Some(requested))
            .ok_or_else(|| self.no_ref(requested))
    }

    /// False also when git cannot say.
    async fn has_ref(&self, cwd: &Path, name: &str) -> bool {
        self.git
            .has_checkpoint_ref(cwd, name)
            .await
            .unwrap_or(false)
    }

    async fn start(
        &self,
        to: &Checkpoint,
        scope: &CheckpointScope,
    ) -> Result<Option<String>, DiffError> {
        let cwd = Path::new(scope.cwd.as_str());
        let from = self.turns.from;
        let checkpoints = &self.records.checkpoints;
        if from == 0 {
            let mut scopes = self.records.checkpoint_scopes.iter();
            let Some(first) = scopes.find(|scope| scope.kind == ScopeKind::RootRun) else {
                return Ok(None);
            };
            let mut baseline = self.checkpoints.ref_of(first, 0);
            if self.checkpoints.is_imported(first)
                && !self.git.has_checkpoint_ref(cwd, &baseline).await?
            {
                // Made by the server the thread comes from.
                baseline = ref_of(&first.id, 0);
            }
            let not_recorded = checkpoints.iter().any(|it| {
                it.scope_id == first.id
                    && it.ordinal_within_scope == 0
                    && matches!(it.status, Status::Missing | Status::Error)
            });
            // A lookup that fails must not drop the baseline: the patch would
            // miss the first turns without a word.
            if not_recorded && !self.git.has_checkpoint_ref(cwd, &baseline).await? {
                return Ok(self.earliest(to, scope, cwd).await);
            }
            return Ok(Some(baseline));
        }
        // One turn starts from the folder its agent saw, which can hold edits
        // made since the turn before it.
        let is_one_turn = self.turns.to == from + 1;
        if is_one_turn {
            let start = turn_start_ref(to.r#ref.as_str());
            if self.has_ref(cwd, &start).await {
                return Ok(Some(start));
            }
            // The capture compared with the checkpoint before it, also when
            // that belongs to no turn.
            let before = checkpoints.iter().find(|it| {
                it.status != Status::Stale
                    && it.scope_id == to.scope_id
                    && it.ordinal_within_scope + 1 == to.ordinal_within_scope
            });
            if let Some(before) = before
                && (before.status == Status::Ready
                    || self.has_ref(cwd, before.r#ref.as_str()).await)
            {
                return Ok(Some(before.r#ref.to_string()));
            }
        }
        let mut ready = self.of_turns().filter(|it| it.status == Status::Ready);
        match ready.find(|it| it.app_run_ordinal == Some(from)) {
            Some(checkpoint) => Ok(Some(checkpoint.r#ref.to_string())),
            None => Ok(self.earliest(to, scope, cwd).await),
        }
    }

    /// The first snapshot in the range, when the one it starts with is missing.
    async fn earliest(
        &self,
        to: &Checkpoint,
        scope: &CheckpointScope,
        cwd: &Path,
    ) -> Option<String> {
        let from = self.turns.from;
        let end = to.ordinal_within_scope;
        let mut candidates: Vec<_> = self.records.checkpoints.iter().collect();
        candidates.retain(|it| {
            it.scope_id == scope.id
                && it.status != Status::Stale
                && it.run_id.as_ref().is_none_or(|id| self.is_turn(id))
                && if from == 0 {
                    (1..=end).contains(&it.ordinal_within_scope)
                } else {
                    it.app_run_ordinal == Some(from) && it.run_id.is_some()
                }
        });
        candidates.sort_by_key(|it| it.ordinal_within_scope);
        for candidate in candidates {
            let name = candidate.r#ref.as_str();
            if from == 0 && candidate.ordinal_within_scope > 1 && candidate.run_id.is_some() {
                let start = turn_start_ref(name);
                if self.has_ref(cwd, &start).await {
                    return Some(start);
                }
            }
            if candidate.ordinal_within_scope < end
                && (candidate.status == Status::Ready || self.has_ref(cwd, name).await)
            {
                return Some(name.to_owned());
            }
        }
        None
    }
}

/// The files that are the turn's work, when a pull or a rebase brought in
/// others. `None`: every file.
async fn own_files(git: &GitDriver, comparison: &CheckpointDiff) -> Option<Vec<DiffFile>> {
    let CheckpointDiff {
        cwd,
        from_ref,
        to_ref,
        ..
    } = comparison;
    let authored = git.list_authored_paths(cwd, from_ref, to_ref, None).await;
    let authored = authored.ok().flatten()?;
    let numstat = CheckpointDiff {
        format: DiffFormat::Numstat,
        ..comparison.clone()
    };
    let files = parse_numstat(&git.diff_checkpoints(&numstat).await.ok()?);
    let every = files.len();
    let own: Vec<_> = files
        .into_iter()
        .filter(|file| !is_git_import(file, Some(&authored)))
        .collect();
    (own.len() < every).then_some(own)
}

/// Splits the paths over as many commands as they need.
fn batches(files: Vec<DiffFile>) -> Vec<Vec<String>> {
    let mut batches = Vec::new();
    let mut batch = Vec::new();
    let mut length = 0;
    for file in files {
        let paths: Vec<_> = file.previous_path.into_iter().chain([file.path]).collect();
        let size: usize = paths.iter().map(|it| it.encode_utf16().count() + 16).sum();
        if !batch.is_empty() && length + size > MAX_PATHSPEC_CHARS {
            batches.push(std::mem::take(&mut batch));
            length = 0;
        }
        batch.extend(paths);
        length += size;
    }
    if !batch.is_empty() {
        batches.push(batch);
    }
    batches
}

/// The files are chosen before the patch is made, so that what git brought in
/// cannot use up its limit.
pub(crate) async fn patch_between(
    git: &GitDriver,
    comparison: CheckpointDiff,
    max_bytes: usize,
) -> Result<String, DiffError> {
    let parts: Vec<Option<Vec<String>>> = match own_files(git, &comparison).await {
        None => vec![None],
        Some(files) => batches(files).into_iter().map(Some).collect(),
    };
    let mut patch = String::new();
    let mut remaining = max_bytes;
    for file_paths in parts {
        let part = CheckpointDiff {
            file_paths,
            // One byte more tells a patch that just fits from one cut off.
            max_output_bytes: Some(remaining + 1),
            ..comparison.clone()
        };
        let raw = git.diff_checkpoints(&part).await?;
        let shown = collapse_binary_format_patches(&raw);
        patch.push_str(&shown);
        if raw.len() > remaining {
            let end = max_bytes.saturating_sub(TRUNCATED.len());
            patch.truncate(patch.floor_char_boundary(end));
            patch.push_str(TRUNCATED);
            break;
        }
        remaining -= shown.len();
    }
    Ok(patch)
}

fn die(error: impl std::fmt::Display) -> RpcError {
    RpcError::Die(error.to_string())
}

fn encode(
    request: &RpcRequest,
    answer: Result<ThreadTurnDiff, DiffError>,
    tag: &str,
    message: &str,
) -> Result<Value, RpcError> {
    match answer {
        Ok(diff) => serde_json::to_value(diff).map_err(die),
        Err(DiffError::Git(error)) if error.is_cancelled() || request.cancelled.is_cancelled() => {
            Err(RpcError::Interrupted)
        }
        Err(error) => Err(RpcError::Fail(
            json!({"_tag": tag, "message": message, "cause": error.defect()}),
        )),
    }
}

impl Diffs {
    /// `orchestration.getTurnDiff`
    pub async fn turns(self, request: RpcRequest) -> Result<Value, RpcError> {
        let input = request.payload.clone();
        let input: OrchestrationGetTurnDiffInput = serde_json::from_value(input).map_err(die)?;
        let turns = Turns {
            from: input.from_turn_count,
            to: input.to_turn_count,
        };
        if turns.from > turns.to {
            return Err(die(
                "fromTurnCount must be less than or equal to toTurnCount",
            ));
        }
        let answer = self
            .answer(&request, input.thread_id, turns, input.ignore_whitespace)
            .await;
        let (tag, message) = ("OrchestrationGetTurnDiffError", "Failed to load turn diff");
        encode(&request, answer, tag, message)
    }

    /// `orchestration.getFullThreadDiff`
    pub async fn thread(self, request: RpcRequest) -> Result<Value, RpcError> {
        let input = request.payload.clone();
        let input: OrchestrationGetFullThreadDiffInput =
            serde_json::from_value(input).map_err(die)?;
        let turns = Turns {
            from: 0,
            to: input.to_turn_count,
        };
        let answer = self
            .answer(&request, input.thread_id, turns, input.ignore_whitespace)
            .await;
        let tag = "OrchestrationGetFullThreadDiffError";
        encode(&request, answer, tag, "Failed to load full thread diff")
    }
}
