//! What a thread tells its person now: T3's `projectThreadAwarenessV2` and
//! `subagentUserWait` (`packages/shared/src/agentAwareness.ts`), as much of them
//! as a notice needs.

use serde_json::Value;
use talia_contracts::{
    OrchestrationV2AppThreadLineageRelationshipToParent as Relationship,
    OrchestrationV2CreationSource as CreationSource,
    OrchestrationV2RuntimeRequestKind as RequestKind,
    OrchestrationV2RuntimeRequestKindVariant1 as OtherRequest,
    OrchestrationV2ShellThreadStatus as ShellStatus,
    OrchestrationV2ThreadShellActivityRunStatus as Activity,
    OrchestrationV2ThreadShellSettledOverride as SettledOverride, stored,
};
use talia_model::{PendingBackgroundTask, RunStatus, ThreadShell, Timestamp};
use talia_prims::DateTimeUtc;
use talia_rules::{
    background_work_holds_completion, background_work_needs_user_action, is_listed_thread_lineage,
    monitor_holds_wake_completion,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    /// Starting or running: nothing to tell.
    Working,
    Approval,
    Input,
    Finished,
    Failed,
}

impl Phase {
    pub(crate) fn is_wait(self) -> bool {
        matches!(self, Self::Approval | Self::Input)
    }

    pub(crate) fn is_end(self) -> bool {
        matches!(self, Self::Finished | Self::Failed)
    }
}

/// What a thread below another one waits on the person for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Wait {
    /// The same for as long as it is the same wait.
    pub id: String,
    /// A card that only the person can answer, and not an approval.
    pub for_input: bool,
    /// When it began, as far as that is known.
    pub since: Option<i64>,
}

fn is_user_input(kind: &RequestKind) -> bool {
    matches!(kind, RequestKind::Variant1(OtherRequest::UserInput))
}

fn is_auth_refresh(kind: &RequestKind) -> bool {
    matches!(kind, RequestKind::Variant1(OtherRequest::AuthRefresh))
}

fn is_true(flag: Option<Option<bool>>) -> bool {
    flag == Some(Some(true))
}

/// The background task that was last marked as one that waits for the person. The
/// time of the mark is in its id, so that another mark is another wait.
fn marked_task(tasks: &[PendingBackgroundTask]) -> Option<Wait> {
    let mut newest: Option<(String, String)> = None;
    for task in tasks {
        let Ok(task) = stored::to_value(task) else {
            continue;
        };
        if task["needsUserAction"] != Value::Bool(true) {
            continue;
        }
        let text = |key: &str| task[key].as_str().unwrap_or_default().to_owned();
        let one = (text("needsUserActionAt"), text("taskId"));
        if newest.as_ref().is_none_or(|newest| one > *newest) {
            newest = Some(one);
        }
    }
    let (at, id) = newest?;
    Some(Wait {
        id: if at.is_empty() {
            format!("background:{id}")
        } else {
            format!("background:{id}@{at}")
        },
        for_input: true,
        since: DateTimeUtc::parse(&at).map(DateTimeUtc::millis),
    })
}

/// `subagentUserWait`, of a thread that is not in the archive. The agent above
/// answers a subagent's questions, but not the cards that are for the person.
pub(crate) fn child_wait(thread: &ThreadShell) -> Option<Wait> {
    if thread.archived_at.is_some() {
        return None;
    }
    // A provider's own subagent has no request of its own here.
    let is_subagent = thread.lineage.relationship_to_parent == Some(Relationship::Subagent)
        && thread.creation_source != CreationSource::Provider;
    if !is_subagent && !is_true(thread.lineage.side_chat) {
        return None;
    }
    if is_subagent && let Some(request) = &thread.pending_runtime_request {
        let for_input = is_user_input(&request.kind);
        let runs = thread.activity_run_status.flatten().is_some();
        if !is_auth_refresh(&request.kind)
            && (!for_input || is_true(request.user_only))
            && (runs || for_input)
        {
            return Some(Wait {
                id: request.id.to_string(),
                for_input,
                since: Some(request.created_at.epoch_millis()),
            });
        }
    }
    marked_task(&thread.pending_background_tasks)
}

/// `resolveThreadAwarenessPhaseV2`: what waits goes before what runs, and the
/// thread's own waits before those below it.
fn resolved(thread: &ThreadShell, child: Option<&Wait>) -> Option<Phase> {
    let request = thread.pending_runtime_request.as_ref();
    if request.is_some_and(|request| is_user_input(&request.kind)) {
        return Some(Phase::Input);
    }
    if request.is_some_and(|request| !is_auth_refresh(&request.kind)) {
        return Some(Phase::Approval);
    }
    let tasks = &thread.pending_background_tasks;
    if background_work_needs_user_action(tasks) {
        return Some(Phase::Input);
    }
    if let Some(child) = child {
        return Some(if child.for_input {
            Phase::Input
        } else {
            Phase::Approval
        });
    }
    match run_status(thread)? {
        RunStatus::Preparing | RunStatus::Starting | RunStatus::Running | RunStatus::Waiting => {
            Some(Phase::Working)
        }
        RunStatus::Completed => {
            let wakes = is_true(thread.latest_run_background_wake);
            let goes_on = background_work_holds_completion(tasks)
                || monitor_holds_wake_completion(wakes, tasks);
            Some(if goes_on {
                Phase::Working
            } else {
                Phase::Finished
            })
        }
        RunStatus::Failed => Some(Phase::Failed),
        RunStatus::Queued
        | RunStatus::Interrupted
        | RunStatus::Cancelled
        | RunStatus::RolledBack => None,
    }
}

/// None for a thread that has not done anything yet.
fn run_status(thread: &ThreadShell) -> Option<RunStatus> {
    if let Some(activity) = thread.activity_run_status.flatten() {
        return Some(match activity {
            Activity::Preparing => RunStatus::Preparing,
            Activity::Starting => RunStatus::Starting,
            Activity::Running => RunStatus::Running,
            Activity::Waiting => RunStatus::Waiting,
        });
    }
    match &thread.status {
        ShellStatus::Idle(_) => None,
        ShellStatus::OrchestrationV2RunStatus(status) => Some(*status),
    }
}

/// `projectThreadAwarenessV2`. None when there is nothing to say of the thread.
pub(crate) fn phase(
    thread: &ThreadShell,
    child: Option<&Wait>,
    settled: Option<SettledOverride>,
) -> Option<Phase> {
    if !is_listed_thread_lineage(&thread.lineage) {
        return None;
    }
    let phase = resolved(thread, child)?;
    // Somebody stopped it, or a check that runs by itself found nothing to say.
    let is_silent = is_true(thread.latest_run_stop_requested) || is_true(thread.latest_run_quiet);
    if phase == Phase::Finished && is_silent {
        return None;
    }
    // A linked machine's task tells the thread that gave it.
    if phase.is_end() && matches!(thread.delegated_from, Some(Some(_))) {
        return None;
    }
    let is_over = phase.is_end()
        || (phase == Phase::Working && run_status(thread) == Some(RunStatus::Completed));
    if settled == Some(SettledOverride::Settled)
        && is_over
        && !background_work_holds_completion(&thread.pending_background_tasks)
    {
        return None;
    }
    Some(phase)
}

fn millis(time: Option<Option<Timestamp>>) -> Option<i64> {
    time.flatten().map(Timestamp::epoch_millis)
}

pub(crate) fn completed_at(thread: &ThreadShell) -> Option<i64> {
    millis(thread.latest_run_completed_at)
}

/// `snoozedCompletion`: it ended while the person did not want to hear of it.
fn ended_in_a_snooze(thread: &ThreadShell) -> bool {
    let Some(completed) = completed_at(thread) else {
        return false;
    };
    let since = millis(thread.snoozed_at);
    if since.is_some_and(|since| completed < since) {
        return false;
    }
    // `isSnoozed` at that time. It also asks whether the run failed; this is not
    // called for one.
    if millis(thread.snoozed_until).is_none_or(|until| until <= completed) {
        return false;
    }
    let guests = thread.pending_guest_message_count.flatten();
    if guests.is_some_and(|guests| guests > 0) {
        return false;
    }
    thread
        .pending_runtime_request
        .as_ref()
        .is_none_or(|request| {
            let asked = request.created_at.epoch_millis();
            is_user_input(&request.kind) && since.is_some_and(|since| asked <= since)
        })
}

/// How a thread stands (`resolveAgentAwarenessRelayPublishSnapshot`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct View {
    pub phase: Option<Phase>,
    /// Which wait or which run it is, as far as that has a name.
    pub id: Option<String>,
    /// The person put it away, and it would count as finished otherwise.
    pub finished_and_settled: bool,
    pub completed_at: Option<i64>,
    /// When what it waits for began, as far as that is known.
    pub waits_since: Option<i64>,
    pub updated_at: i64,
}

impl View {
    /// `child`: the newest wait below it.
    pub(crate) fn of(thread: &ThreadShell, child: Option<&Wait>) -> Self {
        let settled = thread.settled_override;
        if thread.archived_at.is_some() {
            return Self::default();
        }
        let ended = |phase: Option<Phase>| {
            phase.filter(|phase| *phase != Phase::Finished || !ended_in_a_snooze(thread))
        };
        let with_child = phase(thread, child, settled);
        let is_childs = child.is_some() && with_child != phase(thread, None, settled);
        let now = ended(with_child);
        let finished_and_settled = settled == Some(SettledOverride::Settled)
            && ended(phase(thread, None, None)) == Some(Phase::Finished);
        let own = thread.pending_runtime_request.as_ref();
        let own = own.filter(|request| !is_auth_refresh(&request.kind));
        let id = match now {
            Some(phase) if phase.is_wait() => match child.filter(|_| is_childs) {
                Some(child) => Some(child.id.clone()),
                None => own.map(|request| request.id.to_string()),
            },
            Some(Phase::Working) => None,
            // Also of one that is put away: it may still be told.
            _ => thread.latest_run_id.as_ref().map(ToString::to_string),
        };
        let waits_since = if now.is_some_and(Phase::is_wait) {
            match child.filter(|_| is_childs) {
                Some(child) => child.since,
                None => own
                    .map(|request| request.created_at.epoch_millis())
                    .or_else(|| {
                        marked_task(&thread.pending_background_tasks).and_then(|wait| wait.since)
                    }),
            }
        } else {
            None
        };
        Self {
            phase: now,
            id,
            waits_since,
            finished_and_settled,
            completed_at: completed_at(thread),
            updated_at: thread.updated_at.epoch_millis(),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Map, json};

    use super::*;

    /// What upstream's code said (`tests/upstream/record.mjs`).
    #[test]
    fn a_thread_stands_as_upstream_says() {
        let recorded = include_str!("../tests/upstream/expected/phases.json");
        let recorded: Value = serde_json::from_str(recorded).unwrap();
        let base = recorded["base"].as_object().unwrap();
        let cases = recorded["cases"].as_array().unwrap();
        assert!(cases.len() > 1000);
        for case in cases {
            let mut thread: Map<String, Value> = base.clone();
            thread.extend(case["thread"].as_object().unwrap().clone());
            let thread: ThreadShell = serde_json::from_value(Value::Object(thread)).unwrap();
            let child = case["child"].as_str().map(|kind| Wait {
                id: "below".to_owned(),
                for_input: kind == "input",
                since: None,
            });
            let expected = match case["phase"].as_str() {
                None => None,
                Some("starting" | "running") => Some(Phase::Working),
                Some("waiting_for_approval") => Some(Phase::Approval),
                Some("waiting_for_input") => Some(Phase::Input),
                Some("completed") => Some(Phase::Finished),
                Some("failed") => Some(Phase::Failed),
                Some(other) => panic!("{other}"),
            };
            let stands = phase(&thread, child.as_ref(), thread.settled_override);
            assert_eq!(stands, expected, "{case}");
            let wait = child_wait(&thread).map_or(
                Value::Null,
                |wait| json!({ "id": wait.id, "waitsForInput": wait.for_input }),
            );
            assert_eq!(wait, case["wait"], "{case}");
        }
    }
}
