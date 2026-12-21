//! The model or effort change a new run brings (`modelSwitch.ts`).

use std::collections::HashSet;

use talia_contracts::{
    OrchestrationV2ModelSwitch as ModelSwitch, OrchestrationV2TurnItemStatus as TurnItemStatus,
    OrchestrationV2UserMessageInputIntent as InputIntent,
};
use talia_model::{ModelSelection, Run, RunStatus, ThreadRecords, TurnItem};

use crate::messages::is_compaction_command;
use crate::model_selection::model_selections_equal;
use crate::runs::run_ran_after;

/// Clients hide pending queued messages, fold async answers into their
/// question, and replace `/compact` with a compaction row
/// (`isShownUserMessageItem`).
#[must_use]
pub fn is_shown_user_message_item(item: &TurnItem) -> bool {
    matches!(
        item,
        TurnItem::UserMessage(item)
            if !(item.input_intent == InputIntent::QueuedTurn
                && item.status == TurnItemStatus::Pending)
                && !item.message_id.starts_with("async-answer:")
                && !is_compaction_command(&item.text, &item.attachments)
    )
}

/// A run that has not been undone and has started or can start.
#[must_use]
pub fn is_model_switch_candidate(run: &Run) -> bool {
    !matches!(run.status, RunStatus::RolledBack | RunStatus::Queued)
}

/// A run [`model_switch_since`] can measure from: its prompt is shown, or its
/// handoff row shows it.
#[must_use]
pub fn anchors_model_switch(run: &Run, shown_message_ids: &HashSet<&str>) -> bool {
    is_model_switch_candidate(run)
        && (shown_message_ids.contains(run.user_message_id.as_str())
            || run.context_handoff_id.is_some())
}

/// The change from the latest run the timeline shows to `to`, so consecutive
/// dividers always chain. `baseline` stands in when there is none, such as a
/// fork's source run (`modelSwitchSince`). Needs `runs` and `turn_items`.
#[must_use]
pub fn model_switch_since(
    records: &ThreadRecords,
    to: &ModelSelection,
    baseline: Option<&ModelSelection>,
) -> Option<ModelSwitch> {
    let shown: HashSet<&str> = records
        .turn_items
        .iter()
        .filter(|item| is_shown_user_message_item(item))
        .filter_map(|item| match item {
            TurnItem::UserMessage(item) => Some(item.message_id.as_str()),
            _ => None,
        })
        .collect();
    let mut previous: Option<&Run> = None;
    for run in &records.runs {
        // A wake shows as a notification, but its handoff row still shows the
        // swap.
        if anchors_model_switch(run, &shown)
            && previous.is_none_or(|previous| run_ran_after(run, previous))
        {
            previous = Some(run);
        }
    }
    let from = previous.map(|run| &run.model_selection).or(baseline)?;
    (!model_selections_equal(from, to)).then(|| ModelSwitch {
        from: from.clone(),
        to: to.clone(),
    })
}
