//! What both of upstream's folds do to a record before storing it.

use talia_contracts::OrchestrationV2PendingBackgroundTask as Task;
use talia_model::{Event, ProviderThread, ProviderTurn, RunId, Thread, ThreadVisit};

macro_rules! each_task {
    ($task:expr, $inner:ident => $body:expr) => {
        match $task {
            Task::Subagent($inner) => $body,
            Task::Command($inner) => $body,
            Task::Monitor($inner) => $body,
            Task::BackgroundTask($inner) => $body,
        }
    };
}

fn task_id(task: &Task) -> &str {
    each_task!(task, task => task.task_id.as_str())
}

fn run_of(task: &Task) -> Option<&RunId> {
    each_task!(task, task => task.run_id.as_ref().and_then(Option::as_ref))
}

fn needs_user(task: &Task) -> bool {
    each_task!(task, task => matches!(task.needs_user_action, Some(Some(_))))
}

/// What the agent says is to be done, talia's own addition.
fn action(task: &Task) -> Option<&serde_json::Value> {
    each_task!(task, task => task.user_action.as_ref().and_then(Option::as_ref))
}

fn marked_at(task: &Task) -> Option<&String> {
    each_task!(task, task => task.needs_user_action_at.as_ref().and_then(Option::as_ref))
}

fn lacks_stamps(task: &Task) -> bool {
    run_of(task).is_none() || (needs_user(task) && marked_at(task).is_none())
}

/// Whether the event moves its thread's activity time. Thread events carry the
/// thread itself, and opening or stopping a provider process is not work on it.
pub(crate) fn moves_thread(event: &Event) -> bool {
    let kind = event.body.kind();
    !event.cleanup && !kind.starts_with("thread.") && !kind.starts_with("provider-session.")
}

/// Whether storing this thread needs the tasks it had before.
pub(crate) fn needs_stamps(thread: &ProviderThread) -> bool {
    thread.pending_background_tasks.iter().any(lacks_stamps)
}

/// Adapters resend whole rosters without runs, so a task keeps the run it
/// first appeared under, and a wait that needs the user the time it was marked
/// (`ProjectionStore.ts`, `attributePendingBackgroundTasks`).
pub(crate) fn attribute_tasks(
    next: &mut ProviderThread,
    previous: Option<&ProviderThread>,
    event: &Event,
) {
    if !needs_stamps(next) {
        return;
    }
    let known = previous.map_or(&[][..], |thread| &thread.pending_background_tasks);
    for task in &mut next.pending_background_tasks {
        // A `Map` keeps the last of two tasks with one id.
        let prior = known
            .iter()
            .rev()
            .find(|prior| task_id(prior) == task_id(task));
        let owner = run_of(task)
            .or_else(|| match prior {
                None => event.run_id.as_ref(),
                Some(prior) => run_of(prior),
            })
            .cloned();
        let marked = needs_user(task).then(|| {
            marked_at(task)
                // Another thing to do is another wait.
                .or_else(|| {
                    prior
                        .filter(|prior| needs_user(prior) && action(prior) == action(task))
                        .and_then(marked_at)
                })
                .cloned()
                .unwrap_or_else(|| event.occurred_at.to_string())
        });
        each_task!(task, task => {
            if let Some(owner) = owner {
                task.run_id = Some(Some(owner));
            }
            if let Some(marked) = marked {
                task.needs_user_action_at = Some(Some(marked));
            }
        });
    }
}

/// A visit changes read state only (`applyOrchestrationV2ThreadVisit`).
pub(crate) fn visit(thread: &mut Thread, visit: &ThreadVisit) {
    thread.last_visited_at = visit.last_visited_at;
    if visit.opens.is_some() {
        thread.opens.clone_from(&visit.opens);
    }
}

/// A provider thread a queued run made before any session loaded it.
pub(crate) fn is_queued_placeholder(thread: &ProviderThread) -> bool {
    thread.status.as_str() == "not_loaded"
        && thread.first_run_ordinal.is_none()
        && thread.native_thread_ref.is_none()
        && thread.provider_session_id.is_none()
}

/// A turn update without a usage report keeps the last one
/// (`packages/shared/src/orchestrationV2Timeline.ts`,
/// `withPreviousProviderTurnUsage`).
pub(crate) fn keep_usage(next: &mut ProviderTurn, previous: Option<&ProviderTurn>) {
    if matches!(next.token_usage, Some(Some(_))) {
        return;
    }
    // OpenCode's final step report omits the context size if the session
    // compacted after that step.
    let compacted = next
        .native_turn_ref
        .as_ref()
        .is_some_and(|turn| turn.driver.as_str() == "opencode")
        && next.completed_at.is_some()
        && matches!(next.turn_token_usage, Some(Some(_)));
    if compacted {
        return;
    }
    if let Some(Some(usage)) = previous.and_then(|turn| turn.token_usage.as_ref()) {
        next.token_usage = Some(Some(usage.clone()));
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const AT: [&str; 3] = [
        "2026-01-01T00:00:01.000Z",
        "2026-01-01T00:00:02.000Z",
        "2026-01-01T00:00:03.000Z",
    ];

    fn thread(more: &Value) -> ProviderThread {
        let mut task = json!({"taskId": "sign-in", "kind": "command", "awaited": true});
        let more = more.as_object().unwrap().clone();
        task.as_object_mut().unwrap().extend(more);
        serde_json::from_value(json!({
            "id": "provider-thread:1", "driver": "claudeAgent",
            "providerInstanceId": "claudeAgent", "providerSessionId": null, "appThreadId": null,
            "ownerNodeId": null, "nativeThreadRef": null, "nativeConversationHeadRef": null,
            "status": "idle", "firstRunOrdinal": null, "lastRunOrdinal": null, "handoffIds": [],
            "forkedFrom": null, "pendingBackgroundTasks": [task],
            "createdAt": AT[0], "updatedAt": AT[0],
        }))
        .unwrap()
    }

    /// Each roster as the adapter says it, one after the other: when each was marked.
    fn marked(rosters: &[Value]) -> Vec<Option<String>> {
        let mut previous: Option<ProviderThread> = None;
        let each = rosters.iter().zip(AT).map(|(roster, at)| {
            let mut next = thread(roster);
            let event = Event {
                id: serde_json::from_value(json!("event:1")).unwrap(),
                draft: talia_model::EventDraft::new(
                    serde_json::from_value(json!("thread:1")).unwrap(),
                    serde_json::from_value(json!(at)).unwrap(),
                    talia_model::EventBody::ProviderThreadUpdated(next.clone().into()),
                ),
            };
            attribute_tasks(&mut next, previous.as_ref(), &event);
            let at = next.pending_background_tasks.iter().find_map(marked_at);
            let at = at.cloned();
            previous = Some(next);
            at
        });
        each.collect()
    }

    /// The time tells one wait for the user from the next: a client that hides one that the user
    /// has said to be done shows the next, and each is told once.
    #[test]
    fn another_thing_to_do_is_another_wait() {
        let asks = |words: &str| json!({"needsUserAction": true, "userAction": {"action": words}});
        let at = |times: &[usize]| -> Vec<Option<String>> {
            times
                .iter()
                .map(|time| Some(AT[*time].to_owned()))
                .collect()
        };
        assert_eq!(marked(&[asks("Sign in"), asks("Sign in")]), at(&[0, 0]));
        assert_eq!(marked(&[asks("Sign in"), asks("Press Allow")]), at(&[0, 1]));
        let plain = json!({"needsUserAction": true});
        assert_eq!(marked(&[plain.clone(), plain]), at(&[0, 0]));
        // Taken down between them.
        let again = marked(&[asks("Sign in"), json!({}), asks("Sign in")]);
        assert_eq!(again, [at(&[0]), vec![None], at(&[2])].concat());
    }
}
