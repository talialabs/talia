//! The queue: which queued run goes next, and on which model
//! (`QueuedRunOrder.ts`, `Orchestrator.ts`).

use talia_model::{
    EventBody, EventDraft, Message, ModelSelection, Run, RunStatus, ThreadRecords, Timestamp,
};

use crate::mailbox::is_buffered_provider_notification;
use crate::pull_request_wakes::pull_request_watch_wake_awaits_read;

/// Stored queue positions only order runs within one of these lanes; nothing
/// keeps them comparable across lanes, so each lane is ordered by itself.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lane {
    Completion,
    Notification,
    Message,
}

const LANES: [Lane; 3] = [Lane::Completion, Lane::Notification, Lane::Message];

fn lane_of(message: &Message) -> Lane {
    if matches!(message.delegated_completion, Some(Some(_))) {
        Lane::Completion
    } else if matches!(message.notification, Some(Some(_))) {
        Lane::Notification
    } else {
        Lane::Message
    }
}

/// A delegated completion or wake notification: delivered in request order,
/// never moved by hand (`isAutomaticCompletionRun`). Needs `messages`.
#[must_use]
pub fn is_automatic_completion_run(records: &ThreadRecords, run: &Run) -> bool {
    records
        .messages
        .iter()
        .any(|message| message.id == run.user_message_id && lane_of(message) != Lane::Message)
}

/// The queued runs in the order they are delivered
/// (`queuedRunsInDeliveryOrder`). Needs `runs` and `messages`.
#[must_use]
pub fn queued_runs_in_delivery_order(records: &ThreadRecords) -> Vec<&Run> {
    let mut queued: Vec<&Run> = records
        .runs
        .iter()
        .filter(|run| run.status == RunStatus::Queued)
        .collect();
    if queued.len() < 2 {
        return queued;
    }
    queued.sort_by_key(|run| {
        (
            run.queue_position.flatten().unwrap_or(run.ordinal),
            run.ordinal,
        )
    });
    let lane = |run: &Run| {
        records
            .messages
            .iter()
            .rfind(|message| message.id == run.user_message_id)
            .map_or(Lane::Message, lane_of)
    };
    let lanes = LANES.map(|wanted| {
        queued
            .iter()
            .copied()
            .filter(|run| lane(run) == wanted)
            .collect::<Vec<_>>()
    });
    if lanes[2].len() == queued.len() {
        return queued;
    }
    // Each lane keeps its queue order and the lanes interleave by request time,
    // so no kind can hold another back while more of it keeps arriving.
    let mut next_of = [0; 3];
    let mut ordered = Vec::with_capacity(queued.len());
    loop {
        let mut next: Option<(usize, &Run)> = None;
        for (index, runs) in lanes.iter().enumerate() {
            if let Some(&run) = runs.get(next_of[index])
                && next.is_none_or(|(_, best)| run.requested_at < best.requested_at)
            {
                next = Some((index, run));
            }
        }
        let Some((index, run)) = next else {
            return ordered;
        };
        ordered.push(run);
        next_of[index] += 1;
    }
}

/// The run to start when the thread is free (`nextQueuedRun`). Needs `runs` and
/// `messages`.
#[must_use]
pub fn next_queued_run(records: &ThreadRecords) -> Option<&Run> {
    queued_runs_in_delivery_order(records)
        .into_iter()
        .find(|run| {
            run.queue_held != Some(Some(true)) && !pull_request_watch_wake_awaits_read(records, run)
        })
}

/// Delegated completions, monitor notifications and queued messages that name
/// no model never choose a model, so a queued one runs on the thread's current
/// pick rather than the one frozen at queue time
/// (`followsCurrentConversation`).
#[must_use]
pub fn follows_current_conversation(message: Option<&Message>) -> bool {
    message.is_some_and(|message| {
        matches!(message.delegated_completion, Some(Some(_)))
            || message.follows_thread_selection == Some(Some(Default::default()))
            || (is_monitor_notification(message) && !is_buffered_provider_notification(message))
    })
}

fn is_monitor_notification(message: &Message) -> bool {
    matches!(
        &message.notification,
        Some(Some(notification))
            if matches!(notification.source, talia_contracts::OrchestrationV2NotificationSource::Monitor(_))
    )
}

fn message_of<'a>(records: &'a ThreadRecords, run: &Run) -> Option<&'a Message> {
    records
        .messages
        .iter()
        .find(|message| message.id == run.user_message_id)
}

/// The selection a queued run starts on (`queuedRunModelSelection`). Needs
/// `messages`.
#[must_use]
pub fn queued_run_model_selection<'a>(
    records: &'a ThreadRecords,
    run: &'a Run,
) -> &'a ModelSelection {
    if follows_current_conversation(message_of(records, run)) {
        &records.thread.model_selection
    } else {
        &run.model_selection
    }
}

/// The selection the thread will be on once every queued run has started
/// (`queueTailModelSelection`). Needs `runs` and `messages`.
#[must_use]
pub fn queue_tail_model_selection(records: &ThreadRecords) -> &ModelSelection {
    queued_runs_in_delivery_order(records)
        .into_iter()
        .rfind(|run| !follows_current_conversation(message_of(records, run)))
        .map_or(&records.thread.model_selection, |run| &run.model_selection)
}

/// The events that cancel a queued run, its attempt and its root node
/// (`queuedRunCancellationEvents`). Needs `nodes` and `attempts`.
#[must_use]
pub fn queued_run_cancellation_events(
    records: &ThreadRecords,
    run: &Run,
    now: Timestamp,
) -> Vec<EventDraft> {
    use talia_contracts::{
        OrchestrationV2ExecutionNodeStatus as NodeStatus,
        OrchestrationV2RunAttemptStatus as AttemptStatus,
    };
    let root_node = records
        .nodes
        .iter()
        .find(|node| Some(&node.id) == run.root_node_id.as_ref());
    let attempt = records
        .attempts
        .iter()
        .find(|attempt| Some(&attempt.id) == run.active_attempt_id.as_ref());
    let draft = |body| {
        let mut draft = EventDraft::new(run.thread_id.clone(), now, body);
        draft.run_id = Some(run.id.clone());
        draft.provider_instance_id = Some(run.provider_instance_id.clone());
        draft
    };

    let mut cancelled = run.clone();
    cancelled.status = RunStatus::Cancelled;
    cancelled.queue_position = Some(None);
    cancelled.completed_at = Some(now);
    let mut event = draft(EventBody::RunUpdated(Box::new(cancelled)));
    event.node_id = run.root_node_id.clone();
    let mut events = vec![event];

    if let (Some(attempt), Some(node)) = (attempt, root_node) {
        let mut attempt = attempt.clone();
        attempt.status = AttemptStatus::Cancelled;
        attempt.completed_at = Some(now);
        let mut event = draft(EventBody::RunAttemptUpdated(Box::new(attempt)));
        event.node_id = Some(node.id.clone());
        events.push(event);
    }
    if let Some(node) = root_node {
        let mut node = node.clone();
        node.status = NodeStatus::Cancelled;
        node.completed_at = Some(now);
        let id = node.id.clone();
        let mut event = draft(EventBody::NodeUpdated(Box::new(node)));
        event.node_id = Some(id);
        events.push(event);
    }
    events
}
