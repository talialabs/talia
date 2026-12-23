//! Whether the thread offers "Resume" (the web app's `deriveResumableRunId` and `canResumeThread`).

use std::collections::HashSet;

use crate::forks::Session;
use crate::wire::{Attempt, ProviderThread, ProviderTurn, Run};

/// What "Resume" does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Continuation {
    /// The stopped run to go on with; none where only the held queue is released.
    pub run: Option<String>,
    /// Messages wait in a queue that a Stop or a failure holds.
    pub held: bool,
}

pub(super) struct Source<'a> {
    pub runs: &'a [Run],
    pub attempts: &'a [Attempt],
    pub turns: &'a [ProviderTurn],
    pub agents: &'a [ProviderThread],
    pub sessions: &'a [Session],
    /// Something waits for an answer. The server refuses a continuation then, so the queue must not
    /// be released in its place.
    pub asking: bool,
}

/// `stopped` is the run that stopped last, where it may be gone on with.
pub(super) fn of(source: &Source<'_>, stopped: Option<&Run>) -> Option<Continuation> {
    let held =
        { source.runs.iter() }.any(|run| run.status == "queued" && run.queue_held == Some(true));
    // Without native resume the server can only send again a message the provider never received.
    let run = stopped.filter(|run| !cannot_resume(source, run) || unsent(source, run));
    let can = match run {
        Some(_) => !source.asking,
        None => held,
    };
    can.then(|| Continuation {
        run: run.map(|run| run.id.clone()),
        held,
    })
}

fn cannot_resume(source: &Source<'_>, run: &Run) -> bool {
    let agent =
        { source.agents.iter() }.find(|agent| Some(&agent.id) == run.provider_thread_id.as_ref());
    let session = match agent.and_then(|agent| agent.provider_session_id.as_ref()) {
        Some(id) => source.sessions.iter().find(|session| session.id == *id),
        None => source.sessions.iter().rfind(|session| {
            Some(&session.provider_instance_id) == run.provider_instance_id.as_ref()
        }),
    };
    session
        .and_then(|session| session.capabilities.as_ref())
        .is_some_and(|able| able.turns.supports_native_resume == Some(false))
}

/// Whether the message of `run`, or of a run it went on with, is still to reach the provider
/// (`unsentManualContinuationSource`).
fn unsent(source: &Source<'_>, run: &Run) -> bool {
    let mut visited = HashSet::new();
    let mut next = Some(run.id.as_str());
    while let Some(id) = next.filter(|id| visited.insert(*id)) {
        let Some(run) = source.runs.iter().find(|run| run.id == id) else {
            return false;
        };
        let latest = |matches: &dyn Fn(&Attempt) -> bool| {
            { source.attempts.iter() }
                .filter(|attempt| attempt.run_id == id && matches(attempt))
                .map(|attempt| attempt.attempt_ordinal)
                .max()
                .unwrap_or_default()
        };
        let accepted = latest(&|attempt| {
            { source.turns.iter() }.any(|turn| {
                !turn.prompt_dropped && turn.run_attempt_id.as_ref() == Some(&attempt.id)
            })
        });
        // An accepted attempt delivered all before it; only the message of a later steering
        // restart is unsent.
        if latest(&|attempt| attempt.reason == "steering_restart") > accepted {
            return true;
        }
        if accepted > 0 {
            return false;
        }
        next = run.manual_continuation_of_run_id.as_deref();
        if next.is_none() {
            return true;
        }
    }
    false
}
