//! Which filters are built.

use talia_kernel::{ReadError, RecordFilter};

/// Refuses the filters no task needs yet: ignoring one would answer with more
/// records than were asked for. Every field is named so that a new one does
/// not compile until it is sorted into one of the two lists.
pub(crate) fn check(filter: &RecordFilter) -> Result<(), ReadError> {
    let RecordFilter {
        // Built.
        provider_thread_ids: _,
        provider_turn_ids: _,
        provider_turn_attempt_ids: _,
        attempt_ids: _,
        checkpoint_ids: _,
        message_roles: _,
        turn_item_run_id: _,
        message_ids: _,
        message_run_ids: _,
        turn_item_run_ids: _,
        turn_item_node_ids: _,
        run_ids: _,
        stop_run_ids: _,
        run_for_message_id: _,
        run_statuses: _,
        include_latest_run: _,
        include_latest_executed_run: _,
        provider_turn_thread_ids: _,
        latest_provider_turn_only: _,
        runtime_request_statuses: _,
        context_transfer_statuses: _,
        subagent_ids: _,
        subagent_run_ids: _,
        subagent_statuses: _,
        node_ids: _,
        node_run_id: _,
        turn_item_request_ids: _,
        turn_item_types: _,
        turn_item_statuses: _,
        archive_work_only: _,
        omit_settled_leaf_nodes: _,
        omit_settled_subagents: _,
        omit_settled_subagent_records: _,
        recent_command_runs: _,
        // Not built.
        provider_threads_with_pending_background_tasks_only,
        provider_turn_attempt_id,
        recent_message_limit,
        monitor_notifications_only,
        delegated_task_messages_only,
        delegated_deliveries_only,
        mailbox_delivery,
        include_restart_continuations,
        first_user_message_item_for_message_id,
        scheduled_run_message_id,
        latest_run_limit,
        running_provider_turns_only,
        latest_provider_turn_usage_only,
        subagent_child_thread_ids,
    } = filter;
    let refused = [
        (
            *provider_threads_with_pending_background_tasks_only,
            "filter providerThreadsWithPendingBackgroundTasksOnly",
        ),
        (
            provider_turn_attempt_id.is_some(),
            "filter providerTurnAttemptId",
        ),
        (recent_message_limit.is_some(), "filter recentMessageLimit"),
        (
            *monitor_notifications_only,
            "filter monitorNotificationsOnly",
        ),
        (
            *delegated_task_messages_only,
            "filter delegatedTaskMessagesOnly",
        ),
        (*delegated_deliveries_only, "filter delegatedDeliveriesOnly"),
        (mailbox_delivery.is_some(), "filter mailboxDelivery"),
        (
            *include_restart_continuations,
            "filter includeRestartContinuations",
        ),
        (
            first_user_message_item_for_message_id.is_some(),
            "filter firstUserMessageItemForMessageId",
        ),
        (
            scheduled_run_message_id.is_some(),
            "filter scheduledRunMessageId",
        ),
        (latest_run_limit.is_some(), "filter latestRunLimit"),
        (
            *running_provider_turns_only,
            "filter runningProviderTurnsOnly",
        ),
        (
            *latest_provider_turn_usage_only,
            "filter latestProviderTurnUsageOnly",
        ),
        (
            subagent_child_thread_ids.is_some(),
            "filter subagentChildThreadIds",
        ),
    ];
    match refused.iter().find(|(used, _)| *used) {
        Some((_, name)) => Err(ReadError::NotBuilt(name)),
        None => Ok(()),
    }
}
