//! The effect `checkpoint.capture`: the checkpoint of a run that ended, its row
//! in the conversation, and the end of a run whose Stop came too late
//! (`CheckpointCaptureService.ts`).

use std::sync::Arc;

use async_trait::async_trait;
use futures_util::{StreamExt as _, TryStreamExt as _, stream};
use talia_contracts::{
    OrchestrationV2CheckpointScopeKind as ScopeKind, OrchestrationV2CheckpointStatus as Status,
    OrchestrationV2ExecutionNodeStatus as NodeStatus,
};
use talia_kernel::{
    CommandCommit, DispatchError, EffectError, EffectHandler, EffectRequest, MissedEnd,
    PendingEffect, ReadError, RecordFilter, SinkError, cause,
};
use talia_model::*;
use tokio_util::sync::CancellationToken;

use crate::records::{Place, checkpoint, turn_item};
use crate::refresh::AfterCapture;
use crate::repositories::{
    AT_ONCE, CapturedRun, Nested, RepositoryCapture, Whereabouts, recorded_scope,
};
use crate::service::{CheckpointError, Checkpoints, RunCapture};
use crate::{Services, SharedCheckpoints};

/// `checkpoint.capture`
pub struct CaptureEffect {
    services: Services,
    checkpoints: Arc<SharedCheckpoints>,
}

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("The persisted checkpoint capture target is incomplete or was discarded.")]
    Incomplete,
    #[error(transparent)]
    Checkpoint(#[from] CheckpointError),
    #[error(transparent)]
    Read(#[from] ReadError),
    #[error(transparent)]
    Write(#[from] SinkError),
    #[error("The parent task could not be told that the run ended.")]
    Parent(#[source] DispatchError),
}

/// The stored records of the run to capture (`getCheckpointCaptureContext`).
struct Target {
    run: Run,
    root_node: Node,
    scope: CheckpointScope,
    provider_thread: ProviderThread,
    /// Baselines that must stay as they are: snapshots, and missing ones that
    /// belong to a run, which a rewind finds by it.
    kept_baselines: Vec<u64>,
    side_chat: bool,
    project_id: ProjectId,
    worktree_path: Option<String>,
    /// The scopes of its other repositories that are recorded.
    repositories: Vec<CheckpointScope>,
    /// Those of them whose baseline for this run must stay as it is.
    with_baseline: Vec<CheckpointScopeId>,
}

/// The records git gave.
struct Captured {
    thread_start: Option<Checkpoint>,
    baseline: Option<Checkpoint>,
    checkpoint: Checkpoint,
    /// Of the other repositories, with the scope when it has to be written.
    repositories: Vec<(Option<CheckpointScope>, RepositoryCapture)>,
}

/// Snapshots, and missing ones that belong to a run, which a rewind finds by it.
fn is_kept(checkpoint: &Checkpoint) -> bool {
    match checkpoint.status {
        Status::Ready => true,
        Status::Missing | Status::Error => checkpoint.run_id.is_some(),
        Status::Stale => false,
    }
}

pub(crate) fn has_settled(status: RunStatus) -> bool {
    matches!(
        status,
        RunStatus::Completed | RunStatus::Interrupted | RunStatus::Cancelled | RunStatus::Failed
    )
}

impl CaptureEffect {
    pub fn new(services: Services, checkpoints: Arc<SharedCheckpoints>) -> Self {
        Self {
            services,
            checkpoints,
        }
    }

    /// `None` when there is nothing left to do.
    async fn target(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
        scope_id: &CheckpointScopeId,
    ) -> Result<Option<Target>, CaptureError> {
        let filter = RecordFilter {
            run_ids: Some(vec![run_id.clone()]),
            ..RecordFilter::default()
        };
        let reads = self.services.reads.get();
        let fields = [RecordField::Runs];
        let mut found = reads.thread_records(thread_id, &fields, filter).await?;
        let side_chat = found.thread.lineage.side_chat.flatten().unwrap_or(false);
        let run = found.runs.pop().ok_or(CaptureError::Incomplete)?;
        // The checkpoint of an ended run proves that an earlier attempt of this
        // effect committed. A rewind can come before a repeated capture: then
        // the folder is no longer what the run left.
        let settled = has_settled(run.status);
        if (settled && run.checkpoint_id.is_some()) || run.status == RunStatus::RolledBack {
            return Ok(None);
        }
        // `waiting` is a run stored before captures came after the end.
        if !settled && run.status != RunStatus::Waiting {
            return Err(CaptureError::Incomplete);
        }
        let baselines = [0, run.ordinal.saturating_sub(1)];
        let filter = RecordFilter {
            node_ids: Some(run.root_node_id.iter().cloned().collect()),
            provider_thread_ids: Some(run.provider_thread_id.iter().cloned().collect()),
            checkpoint_ids: Some(
                baselines
                    .iter()
                    .map(|ordinal| derive::checkpoint(scope_id, &ordinal.to_string()))
                    .collect(),
            ),
            ..RecordFilter::default()
        };
        let fields = [
            RecordField::Nodes,
            RecordField::CheckpointScopes,
            RecordField::ProviderThreads,
            RecordField::Checkpoints,
        ];
        let found = reads.thread_records(thread_id, &fields, filter).await?;
        let root_node = found.nodes.into_iter().next();
        let (repositories, scopes): (Vec<_>, Vec<_>) = found
            .checkpoint_scopes
            .into_iter()
            .partition(|scope| scope.kind == ScopeKind::Manual);
        let scope = scopes.into_iter().find(|scope| scope.id == *scope_id);
        let provider_thread = found.provider_threads.into_iter().next();
        let (Some(root_node), Some(scope), Some(provider_thread)) =
            (root_node, scope, provider_thread)
        else {
            return Err(CaptureError::Incomplete);
        };
        if root_node.checkpoint_scope_id.as_ref() != Some(&scope.id) {
            return Err(CaptureError::Incomplete);
        }
        let mut with_baseline = Vec::new();
        if !repositories.is_empty() {
            let before = run.ordinal.saturating_sub(1).to_string();
            let baselines = repositories
                .iter()
                .map(|scope| derive::checkpoint(&scope.id, &before));
            let filter = RecordFilter {
                checkpoint_ids: Some(baselines.collect()),
                ..RecordFilter::default()
            };
            let fields = [RecordField::Checkpoints];
            let found = reads.thread_records(thread_id, &fields, filter).await?;
            let kept = found.checkpoints.into_iter().filter(is_kept);
            with_baseline.extend(kept.map(|it| it.scope_id));
        }
        let kept = found.checkpoints.iter().filter(|it| is_kept(it));
        Ok(Some(Target {
            kept_baselines: kept.map(|kept| kept.ordinal_within_scope).collect(),
            run,
            root_node,
            scope,
            provider_thread,
            side_chat,
            project_id: found.thread.project_id,
            worktree_path: found.thread.worktree_path.map(|path| path.to_string()),
            repositories,
            with_baseline,
        }))
    }

    async fn snapshot(
        &self,
        checkpoints: &Checkpoints,
        target: &Target,
        captured_at: Timestamp,
    ) -> Result<Captured, CaptureError> {
        let Target { run, scope, .. } = target;
        // What the thread reaches now. One added since the run began has no
        // baseline, so its first checkpoint lists no files; one removed is not
        // captured.
        let thread = Whereabouts {
            project_id: &target.project_id,
            worktree_path: target.worktree_path.as_deref(),
        };
        let repositories = match target.side_chat {
            true => None,
            false => {
                checkpoints
                    .repository_scopes_if_readable(scope, thread)
                    .await
            }
        };
        // The run removed them. Upstream says nothing of it, and neither would an
        // undo.
        let before = run.ordinal.saturating_sub(1);
        let removed = repositories.as_ref().map(|reached| {
            let removed = checkpoints.removed_since_start(&run.thread_id, before, reached);
            let removed = removed.into_iter().map(|prepared| {
                let recorded = target.repositories.iter().find(|it| it.id == prepared.id);
                let (scope, is_new) = recorded_scope(prepared, recorded);
                let place = Place {
                    scope: &scope,
                    ordinal: run.ordinal,
                    run_id: Some(&run.id),
                    node_id: &target.root_node.id,
                    app_run_ordinal: None,
                    captured_at,
                };
                let name = checkpoints.ref_of(&scope, run.ordinal);
                let captured = RepositoryCapture {
                    baseline: None,
                    checkpoint: checkpoint(place, name, Status::Missing, Vec::new()),
                };
                (is_new.then_some(scope), captured)
            });
            removed.collect::<Vec<_>>()
        });
        let repositories = repositories.unwrap_or_default();
        let nested = match repositories.is_empty() {
            true => Nested::new(),
            false => {
                let scopes = [scope].into_iter().chain(&repositories);
                checkpoints.nested_scope_paths(scopes).await
            }
        };
        let excluded = |id: &CheckpointScopeId| nested.get(id).map_or(&[][..], Vec::as_slice);
        let captured_run = CapturedRun {
            run,
            node_id: &target.root_node.id,
            captured_at,
        };
        let of_repositories = repositories.into_iter().map(|prepared| {
            let recorded = target.repositories.iter().find(|it| it.id == prepared.id);
            let (scope, is_new) = recorded_scope(prepared, recorded);
            async move {
                let has_baseline = target.with_baseline.contains(&scope.id);
                let captured = checkpoints
                    .capture_repository(&scope, captured_run, has_baseline, excluded(&scope.id))
                    .await?;
                Ok(captured.map(|captured| (is_new.then_some(scope), captured)))
            }
        });
        let of_repositories: Vec<_> = of_repositories.map(Box::pin).collect();
        let of_repositories = stream::iter(of_repositories)
            .buffered(AT_ONCE)
            .try_filter_map(async |it| Ok(it))
            .try_collect();
        let (own, repositories) = tokio::try_join!(
            self.own(checkpoints, target, captured_at, excluded(&scope.id)),
            of_repositories
        )?;
        let mut repositories: Vec<_> = repositories;
        repositories.extend(removed.into_iter().flatten());
        Ok(Captured {
            repositories,
            ..own
        })
    }

    /// The thread's own folder.
    async fn own(
        &self,
        checkpoints: &Checkpoints,
        target: &Target,
        captured_at: Timestamp,
        exclude_paths: &[String],
    ) -> Result<Captured, CheckpointError> {
        let Target { run, scope, .. } = target;
        // The baselines belong to the run that records them. The thread's scope
        // may already name a later run: one that was queued, or sent after Stop.
        let baseline = async |ordinal: u64| {
            if target.kept_baselines.contains(&ordinal) {
                return Ok(None);
            }
            let place = Place {
                scope,
                ordinal,
                run_id: None,
                node_id: &target.root_node.id,
                app_run_ordinal: None,
                captured_at: run.requested_at,
            };
            let record = checkpoints.baseline_record(place, target.side_chat).await;
            record.map(Some)
        };
        // The baselines wait for the folder's lock before the capture does.
        let captures_before = checkpoints.captures_so_far(scope.cwd.as_str());
        let before = run.ordinal.saturating_sub(1);
        let thread_start = match before {
            0 => None,
            _ => baseline(0).await?,
        };
        let baseline = baseline(before).await?;
        let capture = RunCapture {
            place: Place {
                scope,
                ordinal: run.ordinal,
                run_id: Some(&run.id),
                node_id: &target.root_node.id,
                app_run_ordinal: Some(run.ordinal),
                captured_at,
            },
            force_missing: target.side_chat,
            captures_before,
            exclude_paths,
            clean_head: None,
        };
        Ok(Captured {
            repositories: Vec::new(),
            thread_start,
            baseline,
            checkpoint: checkpoints.capture(capture).await?,
        })
    }

    /// Stop and deletion can commit while git works, so the run is read again
    /// under the thread's lock.
    async fn commit(
        &self,
        target: &Target,
        captured: Captured,
        captured_at: Timestamp,
        cancelled: &CancellationToken,
    ) -> Result<(), CaptureError> {
        let thread_id = &target.run.thread_id;
        let reads = self.services.reads.get();
        let _lock = self.services.dispatcher.get().lock_thread(thread_id).await;
        if cancelled.is_cancelled() {
            return Ok(());
        }
        let filter = RecordFilter {
            run_ids: Some(vec![target.run.id.clone()]),
            ..RecordFilter::default()
        };
        let fields = [RecordField::Runs];
        let mut found = reads.thread_records(thread_id, &fields, filter).await?;
        let Some(run) = found.runs.pop() else {
            return Ok(());
        };
        if run.active_attempt_id != target.run.active_attempt_id {
            return Ok(());
        }
        let was_waiting = run.status == RunStatus::Waiting;
        if !was_waiting && !has_settled(run.status) {
            return Ok(());
        }
        // A Stop accepted when the agent's turn had just ended stored only its
        // request, because the run was already `completed`. It still wins.
        let stop = if was_waiting || run.status == RunStatus::Completed {
            self.unanswered_stop(thread_id, &run.id).await?
        } else {
            None
        };
        let command_id = CommandId::new(format!(
            "command:effect:checkpoint.capture:{}",
            target.run.id
        ))
        .expect("the id has a prefix");
        let events = Events {
            target,
            at: captured_at,
        };
        let env = self.services.env.get();
        let drafts = events.all(captured, run, was_waiting, stop.as_deref());
        let commit = CommandCommit {
            command_id,
            thread_id: thread_id.clone(),
            command_type: "checkpoint.capture",
            accepted_at: captured_at,
            events: drafts
                .into_iter()
                .map(|draft| draft.with_id(env.event_id()))
                .collect(),
            effects: Vec::new(),
            cancel_effects: None,
            delegated_completion_only_run: None,
        };
        self.services.sink.get().commit_command(commit).await?;
        Ok(())
    }

    /// The message of a Stop that nothing answered.
    async fn unanswered_stop(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
    ) -> Result<Option<String>, CaptureError> {
        let filter = RecordFilter {
            turn_item_types: Some(vec!["run_interrupt_request", "run_interrupt_result"]),
            turn_item_statuses: Some(vec!["completed", "interrupted"]),
            turn_item_run_ids: Some(vec![Some(run_id.clone())]),
            ..RecordFilter::default()
        };
        let reads = self.services.reads.get();
        let fields = [RecordField::TurnItems];
        let found = reads.thread_records(thread_id, &fields, filter).await?;
        let mut request = None;
        for item in found.turn_items {
            match item {
                TurnItem::RunInterruptResult(_) => return Ok(None),
                TurnItem::RunInterruptRequest(item) if request.is_none() => {
                    request = Some(item.message);
                }
                _ => {}
            }
        }
        Ok(request)
    }

    async fn run(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
        scope_id: &CheckpointScopeId,
        cancelled: &CancellationToken,
    ) -> Result<(), CaptureError> {
        if let Some(target) = self.target(thread_id, run_id, scope_id).await? {
            let captured_at = self.services.env.get().now();
            let checkpoints = self.checkpoints.get().with_cancel(cancelled.clone());
            let captured = self.snapshot(&checkpoints, &target, captured_at).await?;
            self.commit(&target, captured, captured_at, cancelled)
                .await?;
        }
        if cancelled.is_cancelled() {
            return Ok(());
        }
        self.refresh(thread_id, run_id, scope_id).await?;
        self.recover_task(thread_id, run_id).await
    }

    /// Also after a repeat with nothing to do, as upstream.
    async fn refresh(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
        scope_id: &CheckpointScopeId,
    ) -> Result<(), CaptureError> {
        let refreshes = &self.services.refreshes;
        if !refreshes.wanted() {
            return Ok(());
        }
        let reads = self.services.reads.get();
        let fields = [RecordField::CheckpointScopes];
        let found = reads.thread_records(thread_id, &fields, RecordFilter::default());
        let scopes = found.await?.checkpoint_scopes;
        let Some(scope) = scopes.iter().find(|scope| scope.id == *scope_id) else {
            return Ok(());
        };
        let mut tracked: Vec<_> = scopes
            .iter()
            .filter(|scope| scope.repository_path.is_some())
            .collect();
        if !tracked.is_empty() {
            let fields = [RecordField::Checkpoints];
            let found = reads.thread_records(thread_id, &fields, RecordFilter::default());
            let taken = found.await?.checkpoints;
            tracked.retain(|scope| {
                taken.iter().any(|checkpoint| {
                    checkpoint.scope_id == scope.id && checkpoint.run_id.as_ref() == Some(run_id)
                })
            });
        }
        refreshes.start(AfterCapture {
            thread_id: thread_id.clone(),
            run_id: run_id.clone(),
            cwd: scope.cwd.to_string(),
            repositories: tracked.iter().map(|scope| scope.cwd.to_string()).collect(),
        });
        Ok(())
    }

    /// The completion of a delegated task must survive that nobody saw the run
    /// end (`recoverDelegatedTask`). Also after a repeat with nothing to do.
    async fn recover_task(&self, thread_id: &ThreadId, run_id: &RunId) -> Result<(), CaptureError> {
        let Some(delegation) = self.services.delegation.get() else {
            return Ok(());
        };
        let told = delegation.recover(thread_id, MissedEnd::Run(run_id));
        told.await.map_err(CaptureError::Parent)
    }
}

struct Events<'a> {
    target: &'a Target,
    at: Timestamp,
}

impl Events<'_> {
    fn draft(&self, body: EventBody) -> EventDraft {
        let run = &self.target.run;
        EventDraft::new(run.thread_id.clone(), self.at, body)
            .run(run.id.clone())
            .node(self.target.root_node.id.clone())
            .instance(run.provider_instance_id.clone())
    }

    fn of_agent(&self, body: EventBody) -> EventDraft {
        let driver = Some(self.target.provider_thread.driver.clone());
        EventDraft {
            driver,
            ..self.draft(body)
        }
    }

    fn captured(&self, record: Checkpoint) -> EventDraft {
        EventDraft {
            run_id: record.run_id.clone(),
            node_id: Some(record.node_id.clone()),
            ..self.of_agent(EventBody::CheckpointCaptured(Box::new(record)))
        }
    }

    /// `run` is the run as it is stored now.
    fn all(
        &self,
        captured: Captured,
        run: Run,
        was_waiting: bool,
        stop: Option<&str>,
    ) -> Vec<EventDraft> {
        let Target {
            root_node,
            scope,
            provider_thread,
            ..
        } = self.target;
        let checkpoint = captured.checkpoint;
        let checkpoint_id = checkpoint.id.clone();
        let row = turn_item(
            &self.target.run,
            root_node,
            provider_thread,
            &checkpoint,
            self.at,
        );
        // The thread's own baseline comes after others with the ordinal 0: a
        // client takes the latest.
        let records = [captured.thread_start, captured.baseline, Some(checkpoint)];
        let mut events = Vec::new();
        for (scope, captured) in captured.repositories {
            let scope = scope.map(|scope| EventBody::CheckpointScopeCreated(Box::new(scope)));
            events.extend(scope.map(|body| self.draft(body)));
            let records = captured.baseline.into_iter().chain([captured.checkpoint]);
            events.extend(records.map(|record| self.captured(record)));
        }
        let records = records.into_iter().flatten();
        events.extend(records.map(|record| self.captured(record)));
        events.push(self.of_agent(EventBody::TurnItemUpdated(Box::new(row))));
        if let Some(message) = stop {
            let item = talia_rules::interrupt_result_turn_item(
                &self.target.run,
                root_node,
                provider_thread,
                Some(message),
                self.at,
            );
            events.push(self.draft(EventBody::TurnItemUpdated(Box::new(item))));
        }
        let ends = was_waiting || stop.is_some();
        let (run_status, node_status) = match stop {
            None => (RunStatus::Completed, NodeStatus::Completed),
            Some(_) => (RunStatus::Interrupted, NodeStatus::Interrupted),
        };
        let updated = Run {
            status: if ends { run_status } else { run.status },
            completed_at: if ends {
                Some(self.at)
            } else {
                run.completed_at
            },
            checkpoint_id: Some(checkpoint_id),
            // Left out, the stored one stays: it can have changed since.
            delegated_completion: None,
            ..run
        };
        events.push(self.draft(EventBody::RunUpdated(Box::new(updated))));
        if ends {
            let node = Node {
                status: node_status,
                completed_at: Some(self.at),
                checkpoint_scope_id: Some(scope.id.clone()),
                ..root_node.clone()
            };
            events.push(self.draft(EventBody::NodeUpdated(Box::new(node))));
        }
        events
    }
}

#[async_trait]
impl EffectHandler for CaptureEffect {
    async fn execute(
        &self,
        effect: &PendingEffect,
        _will_retry: bool,
        cancelled: CancellationToken,
    ) -> Result<(), EffectError> {
        let failed = |retry, source| EffectError {
            message: "The checkpoint could not be captured.".to_owned(),
            retry,
            cause: Some(source),
        };
        let EffectRequest::CheckpointCapture { run_id, scope_id } = &effect.request else {
            let kind = effect.request.kind();
            return Err(failed(false, cause(format!("not a capture: {kind}"))));
        };
        let done = self
            .run(&effect.thread_id, run_id, scope_id, &cancelled)
            .await;
        done.map_err(|error| failed(true, Arc::new(error)))
    }
}
