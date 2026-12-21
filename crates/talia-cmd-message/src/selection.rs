//! Queue order, and the model a message runs on: `QueuedRunOrder.ts`,
//! `modelSwitch.ts` and `Orchestrator.ts:1244-1293`.

use std::collections::{HashSet, VecDeque};

use talia_contracts::{
    OrchestrationV2ModelSwitch as ModelSwitch, OrchestrationV2NotificationSource as Source,
    OrchestrationV2TurnItemStatus as ItemStatus,
    OrchestrationV2UserMessageInputIntent as InputIntent,
};
use talia_model::*;
use talia_rules::{is_compaction_command, model_selections_equal, run_ran_after};

use crate::refuse::value;

/// Where a queued run stands in its lane.
pub(crate) fn queue_position(run: &Run) -> u64 {
    value(&run.queue_position).copied().unwrap_or(run.ordinal)
}

/// Queue positions only order runs within one of three lanes: completions,
/// notifications, messages.
fn queue_lane(message: Option<&Message>) -> usize {
    match message {
        Some(message) if value(&message.delegated_completion).is_some() => 0,
        Some(message) if value(&message.notification).is_some() => 1,
        _ => 2,
    }
}

fn message_of<'a>(records: &'a ThreadRecords, run: &Run) -> Option<&'a Message> {
    { records.messages.iter() }.find(|message| message.id == run.user_message_id)
}

/// `queuedRunsInDeliveryOrder`: each lane keeps its order, and the lanes
/// interleave by request time.
fn queued_runs_in_delivery_order(records: &ThreadRecords) -> Vec<&Run> {
    let mut queued: Vec<&Run> = { records.runs.iter() }
        .filter(|run| run.status == RunStatus::Queued)
        .collect();
    queued.sort_by_key(|run| (queue_position(run), run.ordinal));
    let mut lanes: [VecDeque<&Run>; 3] = Default::default();
    for run in queued {
        lanes[queue_lane(message_of(records, run))].push_back(run);
    }
    let mut ordered = Vec::new();
    // The first lane wins a tie, as `min_by_key` returns the first minimum.
    while let Some(lane) = { lanes.iter_mut() }
        .filter(|lane| !lane.is_empty())
        .min_by_key(|lane| lane.front().map(|run| run.requested_at.epoch_millis()))
    {
        ordered.extend(lane.pop_front());
    }
    ordered
}

/// Messages that never choose a model run on the thread's pick when they start,
/// not on the one from when they were queued (`followsCurrentConversation`).
fn follows_current_conversation(message: &Message) -> bool {
    let monitor = value(&message.notification)
        .is_some_and(|notification| matches!(notification.source, Source::Monitor(_)));
    // `isBufferedProviderNotification`, without the case the next line covers.
    let buffered = message.created_by == talia_contracts::OrchestrationV2Actor::Agent
        && message.creation_source == talia_contracts::OrchestrationV2CreationSource::Provider;
    value(&message.delegated_completion).is_some()
        || value(&message.follows_thread_selection).is_some()
        || (monitor && !buffered)
}

/// The selection the thread will be on once every queued run has started
/// (`queueTailModelSelection`).
pub(crate) fn queue_tail_selection(records: &ThreadRecords) -> &ModelSelection {
    queued_runs_in_delivery_order(records)
        .into_iter()
        .rfind(|run| !message_of(records, run).is_some_and(follows_current_conversation))
        .map_or(&records.thread.model_selection, |run| &run.model_selection)
}

/// The model or effort change a new run brings, measured from the latest run
/// the timeline shows (`modelSwitchSince`). Needs `runs` and the thread's
/// `user_message` items.
pub(crate) fn model_switch_since(
    records: &ThreadRecords,
    to: &ModelSelection,
) -> Option<ModelSwitch> {
    // Clients hide pending queued messages, fold async answers into their
    // question, and show `/compact` as a compaction.
    let shown: HashSet<&MessageId> = { records.turn_items.iter() }
        .filter_map(|item| match item {
            TurnItem::UserMessage(item) => Some(item),
            _ => None,
        })
        .filter(|item| {
            !(item.input_intent == InputIntent::QueuedTurn && item.status == ItemStatus::Pending)
                && !item.message_id.as_str().starts_with("async-answer:")
                && !is_compaction_command(&item.text, &item.attachments)
        })
        .map(|item| &item.message_id)
        .collect();
    let mut previous: Option<&Run> = None;
    for run in &records.runs {
        let anchors = !matches!(run.status, RunStatus::RolledBack | RunStatus::Queued)
            && (shown.contains(&run.user_message_id) || run.context_handoff_id.is_some());
        if anchors && previous.is_none_or(|previous| run_ran_after(run, previous)) {
            previous = Some(run);
        }
    }
    let from = &previous?.model_selection;
    (!model_selections_equal(from, to)).then(|| ModelSwitch {
        from: from.clone(),
        to: to.clone(),
    })
}
