//! A filter as upstream writes it, read into a [`RecordFilter`].

use anyhow::{Context, Result, bail};
use serde::de::DeserializeOwned;
use serde_json::Value;
use talia_kernel::{RecentRuns, RecordFilter, SettledSubagents};

fn read<T: DeserializeOwned>(value: &Value) -> Result<T> {
    Ok(T::deserialize(value)?)
}

/// Upstream's strings, which the filter holds as `'static`.
fn words(value: &Value) -> Result<Vec<&'static str>> {
    Ok(read::<Vec<String>>(value)?
        .into_iter()
        .map(|word| &*word.leak())
        .collect())
}

fn settled(value: &Value) -> Result<SettledSubagents> {
    Ok(match value {
        Value::Bool(true) => SettledSubagents::Omit,
        value => SettledSubagents::OmitExcept(read(&value["except"])?),
    })
}

fn recent(value: &Value) -> Result<RecentRuns> {
    let mut recent = RecentRuns::default();
    for (name, value) in value.as_object().context("recentCommandRuns")? {
        match name.as_str() {
            "keepRunIds" => recent.keep_run_ids = read(value)?,
            "keepMessageId" => recent.keep_message_id = read(value)?,
            "omitOlderCompletedRuns" if value == "dispatch" => recent.for_dispatch = true,
            "omitOlderCompletedRuns" => recent.omit_older_completed_runs = read(value)?,
            _ => bail!("unknown recentCommandRuns key {name}"),
        }
    }
    Ok(recent)
}

pub fn parse(filter: &Value) -> Result<RecordFilter> {
    let mut parsed = RecordFilter::default();
    for (name, value) in filter.as_object().context("a filter")? {
        match name.as_str() {
            "providerThreadIds" => parsed.provider_thread_ids = read(value)?,
            "providerTurnIds" => parsed.provider_turn_ids = read(value)?,
            "providerTurnAttemptIds" => parsed.provider_turn_attempt_ids = read(value)?,
            "attemptIds" => parsed.attempt_ids = read(value)?,
            "checkpointIds" => parsed.checkpoint_ids = read(value)?,
            "messageRoles" => parsed.message_roles = Some(words(value)?),
            "turnItemRunId" => parsed.turn_item_run_id = read(value)?,
            "messageIds" => parsed.message_ids = read(value)?,
            "recentMessageLimit" => parsed.recent_message_limit = read(value)?,
            "messageRunIds" => parsed.message_run_ids = read(value)?,
            "turnItemRunIds" => parsed.turn_item_run_ids = read(value)?,
            "turnItemNodeIds" => parsed.turn_item_node_ids = read(value)?,
            "runIds" => parsed.run_ids = read(value)?,
            "stopRunIds" => parsed.stop_run_ids = read(value)?,
            "runForMessageId" => parsed.run_for_message_id = read(value)?,
            "runStatuses" => parsed.run_statuses = read(value)?,
            "includeLatestRun" => parsed.include_latest_run = read(value)?,
            "includeLatestExecutedRun" => parsed.include_latest_executed_run = read(value)?,
            "providerTurnThreadIds" => parsed.provider_turn_thread_ids = read(value)?,
            "latestProviderTurnOnly" => parsed.latest_provider_turn_only = read(value)?,
            "latestProviderTurnUsageOnly" => {
                parsed.latest_provider_turn_usage_only = read(value)?;
            }
            "runtimeRequestStatuses" => parsed.runtime_request_statuses = Some(words(value)?),
            "contextTransferStatuses" => parsed.context_transfer_statuses = Some(words(value)?),
            "subagentIds" => parsed.subagent_ids = read(value)?,
            "subagentRunIds" => parsed.subagent_run_ids = read(value)?,
            "subagentChildThreadIds" => parsed.subagent_child_thread_ids = read(value)?,
            "delegatedDeliveriesOnly" => parsed.delegated_deliveries_only = read(value)?,
            "subagentStatuses" => parsed.subagent_statuses = Some(words(value)?),
            "nodeIds" => parsed.node_ids = read(value)?,
            "nodeRunId" => parsed.node_run_id = read(value)?,
            "turnItemRequestIds" => parsed.turn_item_request_ids = read(value)?,
            "turnItemTypes" => parsed.turn_item_types = Some(words(value)?),
            "turnItemStatuses" => parsed.turn_item_statuses = Some(words(value)?),
            "archiveWorkOnly" => parsed.archive_work_only = read(value)?,
            "omitSettledLeafNodes" => parsed.omit_settled_leaf_nodes = read(value)?,
            "omitSettledSubagents" => parsed.omit_settled_subagents = settled(value)?,
            "omitSettledSubagentRecords" => parsed.omit_settled_subagent_records = read(value)?,
            "recentCommandRuns" => parsed.recent_command_runs = Some(recent(value)?),
            _ => bail!("unknown filter {name}"),
        }
    }
    Ok(parsed)
}
