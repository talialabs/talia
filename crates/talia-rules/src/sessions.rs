//! Provider sessions, threads and turns: which belongs to a run, and what it
//! can do.

use std::collections::HashSet;

use talia_contracts::{
    OrchestrationV2AppThreadLineage as Lineage,
    OrchestrationV2AppThreadLineageRelationshipToParent as Relationship,
    OrchestrationV2ExecutionNodeStatus as NodeStatus,
    OrchestrationV2ProviderSessionStatus as SessionStatus,
    OrchestrationV2ProviderThreadStatus as ProviderThreadStatus,
    OrchestrationV2SubagentStatus as SubagentStatus,
    OrchestrationV2TurnCapabilities as TurnCapabilities,
    OrchestrationV2TurnItemStatus as TurnItemStatus,
};
use talia_model::{
    ProviderSession, ProviderThread, ProviderTurn, Run, RunAttemptId, ThreadRecords,
};

/// The provider thread the run is on (`Orchestrator.ts`,
/// `providerThreadForRun`).
#[must_use]
pub fn provider_thread_for_run<'a>(
    provider_threads: &'a [ProviderThread],
    run: &Run,
) -> Option<&'a ProviderThread> {
    let id = run.provider_thread_id.as_ref()?;
    provider_threads.iter().find(|thread| &thread.id == id)
}

/// Codex goals can span multiple native turns within one attempt
/// (`contracts/orchestrationV2.ts`, `latestProviderTurnForAttempt`).
#[must_use]
pub fn latest_provider_turn_for_attempt<'a>(
    provider_turns: &'a [ProviderTurn],
    attempt_id: Option<&RunAttemptId>,
) -> Option<&'a ProviderTurn> {
    let attempt_id = attempt_id?;
    let mut latest: Option<&ProviderTurn> = None;
    for turn in provider_turns {
        if turn.run_attempt_id.as_ref() == Some(attempt_id)
            && latest.is_none_or(|latest| turn.ordinal > latest.ordinal)
        {
            latest = Some(turn);
        }
    }
    latest
}

/// Whether the provider kept the turn's request in its history
/// (`isDeliveredProviderTurn`).
#[must_use]
pub fn is_delivered_provider_turn(turn: &ProviderTurn) -> bool {
    !matches!(turn.prompt_dropped, Some(Some(_)))
}

/// The turn of the run's current attempt: its newest, else the one the attempt
/// names (`Orchestrator.ts`, `providerTurnForRun`). Needs `provider_turns` and
/// `attempts`.
#[must_use]
pub fn provider_turn_for_run<'a>(
    records: &'a ThreadRecords,
    run: &Run,
) -> Option<&'a ProviderTurn> {
    let attempt_id = run.active_attempt_id.as_ref()?;
    latest_provider_turn_for_attempt(&records.provider_turns, Some(attempt_id)).or_else(|| {
        let named = records
            .attempts
            .iter()
            .find(|attempt| &attempt.id == attempt_id)?
            .provider_turn_id
            .as_ref()?;
        records.provider_turns.iter().find(|turn| &turn.id == named)
    })
}

/// What the session of the run's provider thread can do with a turn
/// (`CommandPolicy.ts`, `providerTurnCapabilities`).
#[must_use]
pub fn provider_turn_capabilities<'a>(
    provider_threads: &[ProviderThread],
    provider_sessions: &'a [ProviderSession],
    run: &Run,
) -> Option<&'a TurnCapabilities> {
    let session_id = provider_threads
        .iter()
        .find(|thread| Some(&thread.id) == run.provider_thread_id.as_ref())?
        .provider_session_id
        .as_ref()?;
    provider_sessions
        .iter()
        .find(|session| &session.id == session_id)
        .map(|session| &session.capabilities.turns)
}

/// A provider that hosts one native thread per session keeps the old
/// conversation alive otherwise (`Orchestrator.ts`,
/// `sessionsReleasedByFreshContext`).
#[must_use]
pub fn sessions_released_by_fresh_context<'a>(
    provider_sessions: &'a [ProviderSession],
    active_provider_thread: Option<&ProviderThread>,
) -> Vec<&'a ProviderSession> {
    let session_id = active_provider_thread.and_then(|thread| thread.provider_session_id.as_ref());
    provider_sessions
        .iter()
        .filter(|session| {
            Some(&session.id) == session_id
                && !matches!(
                    session.status,
                    SessionStatus::Stopped | SessionStatus::Error
                )
                && !session
                    .capabilities
                    .sessions
                    .supports_multiple_provider_threads_per_session
        })
        .collect()
}

/// Upstream's `FRESH_CONTEXT_DETACH_REASON`.
pub const FRESH_CONTEXT_DETACH_REASON: &str = "Started a fresh session.";

/// One session per id: in the order first seen, with the value last seen, as a
/// JavaScript `Map` keeps them (`Orchestrator.ts`, `uniqueSessions`).
#[must_use]
pub fn unique_sessions<'a>(sessions: &[&'a ProviderSession]) -> Vec<&'a ProviderSession> {
    let mut seen = HashSet::new();
    sessions
        .iter()
        .filter(|session| seen.insert(&session.id))
        .map(|first| {
            sessions
                .iter()
                .rfind(|session| session.id == first.id)
                .unwrap_or(first)
        })
        .copied()
        .collect()
}

/// A queued provider thread reserves a seat for the next run; it does not own
/// the thread yet (`isQueuedProviderThreadPlaceholder`).
#[must_use]
pub fn is_queued_provider_thread_placeholder(thread: &ProviderThread) -> bool {
    thread.status == ProviderThreadStatus::NotLoaded
        && thread.first_run_ordinal.is_none()
        && thread.native_thread_ref.is_none()
        && thread.provider_session_id.is_none()
}

/// Threads that lists show (`isListedThreadLineage`).
#[must_use]
pub fn is_listed_thread_lineage(lineage: &Lineage) -> bool {
    lineage.relationship_to_parent != Some(Relationship::Subagent)
        && lineage.side_chat != Some(Some(true))
        && lineage.workflow_step != Some(Some(true))
}

/// `isOrchestrationV2WorkActive`, for the records that carry such a status.
pub trait WorkStatus {
    /// Pending, running or waiting.
    fn is_work_active(&self) -> bool;
}

macro_rules! work_status {
    ($($status:ident),*) => {$(
        impl WorkStatus for $status {
            fn is_work_active(&self) -> bool {
                matches!(self, Self::Pending | Self::Running | Self::Waiting)
            }
        }
    )*};
}

work_status!(NodeStatus, SubagentStatus, TurnItemStatus);
