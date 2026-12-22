//! What going back to a checkpoint means for a thread's records
//! (`getCheckpointRollbackContext`, `ProjectionStore.ts:9118-9330`).

use std::collections::HashSet;

use talia_contracts::{
    OrchestrationV2CheckpointScopeKind as ScopeKind, OrchestrationV2CheckpointStatus as Status,
    OrchestrationV2ContextHandoffDeliveryStatus as DeliveryStatus,
    OrchestrationV2ContextHandoffStatus as HandoffStatus,
    OrchestrationV2ContextHandoffStrategy as Strategy,
    OrchestrationV2PlanArtifactProposedPlanStatus as PlanStatus,
};
use talia_kernel::{ReadError, Reads, RecordFilter};
use talia_model::*;

use crate::capture::has_settled;

/// The run a checkpoint belongs to; a baseline has the ordinal of the run
/// before it.
pub(crate) fn ordinal_of(checkpoint: &Checkpoint) -> u64 {
    { checkpoint.app_run_ordinal }.unwrap_or(checkpoint.ordinal_within_scope)
}

/// `isIntermediateCheckpointBaseline`: taken before a run whose predecessor has
/// no checkpoint.
pub(crate) fn is_baseline_between_runs(checkpoint: &Checkpoint) -> bool {
    checkpoint.app_run_ordinal.is_none()
        && checkpoint.run_id.is_none()
        && checkpoint.ordinal_within_scope > 0
}

pub(crate) fn is_inline(handoff: &ContextHandoff) -> bool {
    let delivery = handoff.delivery.iter().flatten().next();
    delivery.is_some_and(|delivery| delivery.status == DeliveryStatus::Inline)
}

/// What the two kinds of plans have in common.
pub(crate) struct PlanFields<'a> {
    pub id: &'a PlanId,
    pub run_id: Option<&'a RunId>,
    pub node_id: &'a NodeId,
    pub status: &'a PlanStatus,
}

pub(crate) fn plan_fields(plan: &Plan) -> PlanFields<'_> {
    macro_rules! of {
        ($plan:ident) => {
            PlanFields {
                id: &$plan.id,
                run_id: $plan.run_id.as_ref(),
                node_id: &$plan.node_id,
                status: &$plan.status,
            }
        };
    }
    match plan {
        Plan::ProposedPlan(plan) => of!(plan),
        Plan::TodoList(plan) => of!(plan),
    }
}

/// Every reader skips a superseded plan.
pub(crate) fn superseded(mut plan: Plan) -> Plan {
    match &mut plan {
        Plan::ProposedPlan(plan) => plan.status = PlanStatus::Superseded,
        Plan::TodoList(plan) => plan.status = PlanStatus::Superseded,
    }
    plan
}

/// Where a thread goes back to.
pub(crate) struct Target<'a> {
    pub provider_thread: &'a ProviderThreadId,
    pub checkpoint: &'a CheckpointId,
    pub scope: &'a CheckpointScopeId,
}

pub(crate) struct Rewind {
    pub thread: Thread,
    pub provider_thread: Option<ProviderThread>,
    pub checkpoint: Option<Checkpoint>,
    pub scope: Option<CheckpointScope>,
    pub session: Option<ProviderSession>,
    pub is_running: bool,
    /// The run to end on, with its attempt. Not for ordinal 0.
    pub kept: Option<(Run, RunAttempt)>,
    /// Turns of the agent's conversation without those taken back earlier, and
    /// those of the kept run.
    pub turns: Vec<ProviderTurn>,
    /// Attempts of runs taken back earlier.
    pub gone_attempts: HashSet<RunAttemptId>,
    /// Runs to take back, in order.
    pub runs: Vec<Run>,
    /// Their root nodes.
    pub nodes: Vec<Node>,
    pub stale: Vec<Checkpoint>,
    pub plans: Vec<Plan>,
    /// The handoff that began the agent's conversation, when the target is the
    /// baseline before its first run.
    pub first_handoff: Option<ContextHandoff>,
    /// Handoffs that went out with the prompts of the discarded runs.
    pub handoffs: Vec<ContextHandoff>,
}

impl Rewind {
    pub async fn read(
        reads: &dyn Reads,
        thread_id: &ThreadId,
        target: &Target<'_>,
    ) -> Result<Self, ReadError> {
        let fields = [
            RecordField::Runs,
            RecordField::Attempts,
            RecordField::ProviderThreads,
            RecordField::ProviderTurns,
            RecordField::ProviderSessions,
            RecordField::Checkpoints,
            RecordField::CheckpointScopes,
            RecordField::ContextHandoffs,
            RecordField::Plans,
        ];
        let found = reads.thread_records(thread_id, &fields, RecordFilter::default());
        let mut rewind = Self::of(found.await?, target);
        let roots: Vec<_> = { rewind.runs.iter() }
            .filter_map(|run| run.root_node_id.clone())
            .collect();
        if !roots.is_empty() {
            let filter = RecordFilter {
                node_ids: Some(roots),
                ..RecordFilter::default()
            };
            let found = reads.thread_records(thread_id, &[RecordField::Nodes], filter);
            rewind.nodes = found.await?.nodes;
        }
        Ok(rewind)
    }

    fn of(records: ThreadRecords, target: &Target<'_>) -> Self {
        let mut threads = records.provider_threads.iter();
        let mut checkpoints = records.checkpoints.iter();
        let mut scopes = records.checkpoint_scopes.iter();
        let mut rewind = Self {
            provider_thread: threads.find(|it| it.id == *target.provider_thread).cloned(),
            checkpoint: checkpoints.find(|it| it.id == *target.checkpoint).cloned(),
            scope: scopes.find(|it| it.id == *target.scope).cloned(),
            session: None,
            is_running: false,
            kept: None,
            turns: Vec::new(),
            gone_attempts: HashSet::new(),
            runs: Vec::new(),
            nodes: Vec::new(),
            stale: Vec::new(),
            plans: Vec::new(),
            first_handoff: None,
            handoffs: Vec::new(),
            thread: records.thread.clone(),
        };
        let (Some(provider_thread), Some(checkpoint), Some(scope)) =
            (&rewind.provider_thread, &rewind.checkpoint, &rewind.scope)
        else {
            return rewind;
        };
        if provider_thread.provider_session_id.is_none()
            || checkpoint.scope_id != scope.id
            || checkpoint.status == Status::Stale
            || !is_current(&records.thread, provider_thread)
        {
            return rewind;
        }
        let last = ordinal_of(checkpoint);
        let first_handoff = (scope.kind == ScopeKind::RootRun
            && is_baseline_between_runs(checkpoint))
        .then(|| first_handoff(&records, provider_thread, checkpoint))
        .flatten()
        .cloned();
        let kept = records.runs.iter().find_map(|run| {
            if run.ordinal != last || run.status == RunStatus::RolledBack {
                return None;
            }
            let attempt = run.active_attempt_id.as_ref()?;
            let attempt = records.attempts.iter().find(|it| it.id == *attempt)?;
            Some((run.clone(), attempt.clone()))
        });
        let is_kept = |turn: &ProviderTurn| {
            kept.as_ref().is_some_and(|(_, attempt)| {
                turn.run_attempt_id.as_ref() == Some(&attempt.id)
                    || attempt.provider_turn_id.as_ref() == Some(&turn.id)
            })
        };
        let gone: HashSet<_> = { records.runs.iter() }
            .filter(|run| run.status == RunStatus::RolledBack)
            .map(|run| &run.id)
            .collect();
        let runs: Vec<_> = { records.runs.iter() }
            .filter(|run| run.ordinal > last && has_settled(run.status))
            .cloned()
            .collect();
        let discarded: HashSet<_> = runs.iter().map(|run| &run.id).collect();
        let is_discarded = |handoff: &&ContextHandoff| {
            let delivery = handoff.delivery.iter().flatten().next();
            let run = delivery.and_then(|delivery| delivery.run_id.as_ref()?.as_ref());
            handoff.to_provider_thread_id == provider_thread.id
                && is_inline(handoff)
                && discarded.contains(run.unwrap_or(&handoff.target_run_id))
        };
        // Snapshots of tracked repositories have scopes of their own.
        let repositories: HashSet<_> = { records.checkpoint_scopes.iter() }
            .filter(|scope| scope.kind == ScopeKind::Manual)
            .map(|scope| &scope.id)
            .collect();
        let mut stale: Vec<_> = { records.checkpoints.iter() }
            .filter(|it| it.status != Status::Stale)
            .filter(|it| {
                (it.scope_id == scope.id && ordinal_of(it) > last)
                    || (repositories.contains(&it.scope_id) && it.ordinal_within_scope > last)
            })
            .cloned()
            .collect();
        stale.sort_by(|a, b| {
            let key = |it: &Checkpoint| (it.scope_id != scope.id, it.scope_id.to_string());
            { key(a).cmp(&key(b)) }.then(a.ordinal_within_scope.cmp(&b.ordinal_within_scope))
        });
        let mut plans: Vec<_> = { records.plans.iter() }
            .map(|plan| (plan_fields(plan), plan))
            .filter(|(fields, _)| *fields.status != PlanStatus::Superseded)
            .filter(|(fields, _)| { fields.run_id }.is_some_and(|run| discarded.contains(run)))
            .collect();
        plans.sort_by_key(|(fields, _)| fields.id.as_str());
        let plans = plans.into_iter().map(|(_, plan)| plan.clone()).collect();

        rewind.is_running = { records.runs.iter() }
            .any(|run| matches!(run.status, RunStatus::Running | RunStatus::Waiting));
        let session = &provider_thread.provider_session_id;
        rewind.session = { records.provider_sessions.iter() }
            .find(|it| Some(&it.id) == session.as_ref())
            .cloned();
        rewind.turns = { records.provider_turns.iter() }
            .filter(|turn| turn.provider_thread_id == provider_thread.id || is_kept(turn))
            .cloned()
            .collect();
        rewind.gone_attempts = { records.attempts.iter() }
            .filter(|attempt| gone.contains(&attempt.run_id))
            .map(|attempt| attempt.id.clone())
            .collect();
        rewind.handoffs = { records.context_handoffs.iter() }
            .filter(is_discarded)
            .cloned()
            .collect();
        rewind.first_handoff = first_handoff;
        rewind.kept = kept;
        rewind.runs = runs;
        rewind.stale = stale;
        rewind.plans = plans;
        rewind
    }
}

/// The thread still talks to this agent.
pub(crate) fn is_current(thread: &Thread, provider_thread: &ProviderThread) -> bool {
    thread.active_provider_thread_id.as_ref() == Some(&provider_thread.id)
        && provider_thread.provider_instance_id == thread.model_selection.instance_id
}

/// The conversation began with a handoff after a run that failed before its
/// agent answered (`findProviderHandoffAtRewindBoundary`).
fn first_handoff<'a>(
    records: &'a ThreadRecords,
    provider_thread: &ProviderThread,
    checkpoint: &Checkpoint,
) -> Option<&'a ContextHandoff> {
    let at = |ordinal: u64| records.runs.iter().find(move |run| run.ordinal == ordinal);
    let before = at(ordinal_of(checkpoint))?;
    let run = at(before.ordinal + 1)?;
    let source = before.provider_thread_id.as_ref()?;
    let fits = before.status == RunStatus::Failed
        && before.checkpoint_id.is_none()
        && *source != provider_thread.id
        && provider_thread.first_run_ordinal == Some(before.ordinal + 1)
        && run.root_node_id.as_ref() == Some(&checkpoint.node_id);
    let id = run.context_handoff_id.as_ref().filter(|_| fits)?;
    records.context_handoffs.iter().find(|handoff| {
        handoff.id == *id
            && handoff.to_provider_thread_id == provider_thread.id
            && handoff.from_provider_thread_ids.contains(source)
            && handoff.covered_run_ordinals.to == before.ordinal
            && handoff.strategy == Strategy::FullThreadSummary
            && handoff.status == HandoffStatus::Ready
    })
}
