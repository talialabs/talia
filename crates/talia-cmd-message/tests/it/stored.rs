//! The threads an answer starts from, read the way the decision reads them.

use std::sync::Mutex;

use async_trait::async_trait;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_kernel::{ItemTail, ReadError, Reads, RecordFilter, SettledSubagents};
use talia_model::*;

/// Answers a read with what upstream's store answered to the same read, and
/// otherwise from the threads as they were.
pub struct Stored {
    before: Value,
    reads: Vec<Value>,
    /// Reads that upstream did not make in this case.
    pub own: Mutex<Vec<Value>>,
}

impl Stored {
    pub fn new(answer: &Value) -> Self {
        Self {
            before: answer["before"].clone(),
            reads: answer["reads"].as_array().cloned().unwrap_or_default(),
            own: Mutex::default(),
        }
    }

    fn thread(&self, thread_id: &ThreadId) -> Option<&Value> {
        self.before["threads"].get(thread_id.as_str())
    }

    fn effects(&self) -> &[Value] {
        let rows = &self.before["tables"]["orchestration_v2_effect_outbox"];
        rows.as_array().map_or(&[], Vec::as_slice)
    }

    /// What upstream's store answered to a read it made once per thread.
    fn recorded(&self, method: &str, thread_id: &ThreadId) -> Value {
        let mut reads = self.reads.iter();
        let read =
            reads.find(|read| read["method"] == method && read["args"][0] == json!(thread_id));
        let read = read.unwrap_or_else(|| panic!("upstream did not ask {method} of {thread_id}"));
        read["result"].clone()
    }

    fn any_unsettled(&self, column: &str, wanted: &str) -> bool {
        self.effects().iter().any(|row| {
            row[column] == wanted && (row["status"] == "pending" || row["status"] == "running")
        })
    }
}

const LISTS: [(RecordField, &str); 15] = [
    (RecordField::Runs, "runs"),
    (RecordField::Attempts, "attempts"),
    (RecordField::Nodes, "nodes"),
    (RecordField::Subagents, "subagents"),
    (RecordField::ProviderSessions, "providerSessions"),
    (RecordField::ProviderThreads, "providerThreads"),
    (RecordField::ProviderTurns, "providerTurns"),
    (RecordField::RuntimeRequests, "runtimeRequests"),
    (RecordField::Messages, "messages"),
    (RecordField::Plans, "plans"),
    (RecordField::TurnItems, "turnItems"),
    (RecordField::CheckpointScopes, "checkpointScopes"),
    (RecordField::Checkpoints, "checkpoints"),
    (RecordField::ContextHandoffs, "contextHandoffs"),
    (RecordField::ContextTransfers, "contextTransfers"),
];

pub fn parse<T: DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).unwrap_or_else(|error| panic!("{error}: {value:#}"))
}

/// The filter as upstream's caller writes it, for the fields this crate uses.
fn filter_json(filter: &RecordFilter) -> Value {
    let mut out = json!({});
    let mut used = RecordFilter::default();
    macro_rules! present {
        ($($field:ident => $name:literal),* $(,)?) => {$(
            if let Some(value) = &filter.$field {
                out[$name] = json!(value);
                used.$field = filter.$field.clone();
            }
        )*};
    }
    macro_rules! flag {
        ($($field:ident => $name:literal),* $(,)?) => {$(
            if filter.$field {
                out[$name] = json!(true);
                used.$field = true;
            }
        )*};
    }
    present!(
        turn_item_types => "turnItemTypes", turn_item_statuses => "turnItemStatuses",
        turn_item_run_id => "turnItemRunId", turn_item_run_ids => "turnItemRunIds",
        turn_item_request_ids => "turnItemRequestIds", run_ids => "runIds",
        message_roles => "messageRoles", message_ids => "messageIds",
        message_run_ids => "messageRunIds", node_ids => "nodeIds", node_run_id => "nodeRunId",
        stop_run_ids => "stopRunIds", run_statuses => "runStatuses",
        runtime_request_statuses => "runtimeRequestStatuses",
        provider_thread_ids => "providerThreadIds", provider_turn_ids => "providerTurnIds",
        provider_turn_attempt_ids => "providerTurnAttemptIds",
        provider_turn_thread_ids => "providerTurnThreadIds", attempt_ids => "attemptIds",
        subagent_ids => "subagentIds", context_transfer_statuses => "contextTransferStatuses",
    );
    flag!(
        omit_settled_leaf_nodes => "omitSettledLeafNodes",
        omit_settled_subagent_records => "omitSettledSubagentRecords",
        latest_provider_turn_only => "latestProviderTurnOnly",
        include_latest_executed_run => "includeLatestExecutedRun",
    );
    if filter.omit_settled_subagents == SettledSubagents::Omit {
        out["omitSettledSubagents"] = json!(true);
        used.omit_settled_subagents = SettledSubagents::Omit;
    }
    if let Some(recent) = &filter.recent_command_runs {
        out["recentCommandRuns"] = json!({
            "keepRunIds": recent.keep_run_ids,
            "keepMessageId": recent.keep_message_id,
            "omitOlderCompletedRuns": if recent.for_dispatch { json!("dispatch") } else { json!(true) },
        });
        used.recent_command_runs = filter.recent_command_runs.clone();
    }
    assert_eq!(&used, filter, "a filter these tests do not know");
    out
}

/// Whether the filter keeps a row of a list. The settled rows upstream may leave
/// out are kept: only the read upstream made shows those.
fn keeps(filter: &Value, list: &str, row: &Value) -> bool {
    let one_of = |name: &str, column: &str| match filter.get(name) {
        Some(allowed) => allowed.as_array().unwrap().contains(&row[column]),
        None => true,
    };
    let is = |name: &str, column: &str| filter.get(name).is_none_or(|id| *id == row[column]);
    match list {
        "turnItems" => {
            one_of("turnItemTypes", "type")
                && one_of("turnItemStatuses", "status")
                && one_of("turnItemRunIds", "runId")
                && one_of("turnItemRequestIds", "requestId")
                && is("turnItemRunId", "runId")
        }
        "messages" => {
            one_of("messageRoles", "role")
                && one_of("messageIds", "id")
                && one_of("messageRunIds", "runId")
        }
        "nodes" => one_of("nodeIds", "id") && is("nodeRunId", "runId"),
        "runs" => one_of("runStatuses", "status") && one_of("runIds", "id"),
        "attempts" => one_of("attemptIds", "id"),
        "runtimeRequests" => one_of("runtimeRequestStatuses", "status"),
        "providerThreads" => one_of("providerThreadIds", "id"),
        "providerTurns" => {
            one_of("providerTurnIds", "id")
                && one_of("providerTurnAttemptIds", "runAttemptId")
                && one_of("providerTurnThreadIds", "providerThreadId")
        }
        "subagents" => one_of("subagentIds", "id"),
        "contextTransfers" => one_of("contextTransferStatuses", "status"),
        _ => true,
    }
}

#[async_trait]
impl Reads for Stored {
    async fn find_thread(&self, thread_id: &ThreadId) -> Result<Option<Thread>, ReadError> {
        Ok(self
            .thread(thread_id)
            .map(|thread| parse(&thread["thread"])))
    }

    async fn thread_records(
        &self,
        thread_id: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        let filter = filter_json(&filter);
        let names = LISTS.iter().filter(|(field, _)| fields.contains(field));
        let names: Vec<&str> = names.map(|(_, name)| *name).collect();
        let recorded = self.reads.iter().find(|read| {
            let asked = read["args"][1].as_array();
            read["method"] == "getThreadRecords"
                && read["args"][0] == json!(thread_id)
                && asked.is_some_and(|asked| {
                    asked.len() == names.len() && names.iter().all(|n| asked.contains(&json!(n)))
                })
                && read["args"].get(2).unwrap_or(&json!({})) == &filter
        });
        let mut found = match recorded {
            Some(read) => read["result"].clone(),
            None => {
                { self.own.lock().unwrap() }.push(json!([names, filter]));
                let thread = self.thread(thread_id);
                let mut all = { thread.cloned() }.ok_or(ReadError::NotFound(thread_id.clone()))?;
                for name in &names {
                    let rows = all[name].as_array_mut().unwrap();
                    rows.retain(|row| keeps(&filter, name, row));
                }
                all
            }
        };
        let mut records = ThreadRecords::of(parse(&found["thread"]));
        for name in names {
            let rows = found[name].take();
            match name {
                "runs" => records.runs = parse(&rows),
                "attempts" => records.attempts = parse(&rows),
                "nodes" => records.nodes = parse(&rows),
                "subagents" => records.subagents = parse(&rows),
                "providerSessions" => records.provider_sessions = parse(&rows),
                "providerThreads" => records.provider_threads = parse(&rows),
                "providerTurns" => records.provider_turns = parse(&rows),
                "runtimeRequests" => records.runtime_requests = parse(&rows),
                "messages" => records.messages = parse(&rows),
                "turnItems" => records.turn_items = parse(&rows),
                "checkpointScopes" => records.checkpoint_scopes = parse(&rows),
                "contextTransfers" => records.context_transfers = parse(&rows),
                "checkpoints" => records.checkpoints = parse(&rows),
                "contextHandoffs" => records.context_handoffs = parse(&rows),
                other => panic!("this crate does not read {other}"),
            }
        }
        Ok(records)
    }

    async fn fork_source_run_ids(&self, thread_id: &ThreadId) -> Result<Vec<RunId>, ReadError> {
        Ok(parse(&self.recorded("getForkSourceRunIds", thread_id)))
    }

    async fn turn_item_tail(
        &self,
        thread_id: &ThreadId,
        tail: ItemTail,
    ) -> Result<Vec<TurnItem>, ReadError> {
        let mut asked = json!({ "runIds": tail.run_ids, "types": tail.types, "limit": tail.limit });
        if let Some((ordinal, id)) = tail.before {
            asked["before"] = json!({ "ordinal": ordinal, "id": id });
        }
        let read = self.reads.iter().find(|read| {
            read["method"] == "getTurnItemTail"
                && read["args"][0] == json!(thread_id)
                && read["args"][1] == asked
        });
        let read = read.unwrap_or_else(|| panic!("upstream did not ask for {asked}"));
        Ok(parse(&read["result"]))
    }

    async fn is_run_shown_by_live_fork(
        &self,
        thread_id: &ThreadId,
        _run_id: &RunId,
    ) -> Result<bool, ReadError> {
        Ok(self.recorded("isRunShownByLiveFork", thread_id) == true)
    }

    async fn turn_item(
        &self,
        thread_id: &ThreadId,
        item_id: &TurnItemId,
    ) -> Result<Option<TurnItem>, ReadError> {
        let items = self.thread(thread_id).map(|thread| &thread["turnItems"]);
        let items = items.and_then(Value::as_array).into_iter().flatten();
        Ok(items
            .into_iter()
            .find(|item| item["id"] == json!(item_id))
            .map(parse))
    }

    async fn next_turn_item_ordinal(&self, thread_id: &ThreadId) -> Result<u64, ReadError> {
        let items = self.thread(thread_id).map(|thread| &thread["turnItems"]);
        let items = items.and_then(Value::as_array).into_iter().flatten();
        let last = items.filter_map(|item| item["ordinal"].as_u64()).max();
        Ok(last.unwrap_or(0) + 1)
    }

    async fn message_count(&self, thread_id: &ThreadId) -> Result<u64, ReadError> {
        let messages = self.thread(thread_id).map(|thread| &thread["messages"]);
        Ok(messages.and_then(Value::as_array).map_or(0, Vec::len) as u64)
    }

    async fn effect_is_unsettled(&self, effect_id: &str) -> Result<bool, ReadError> {
        Ok(self.any_unsettled("effect_id", effect_id))
    }

    async fn command_has_unsettled_effects(
        &self,
        command_id: &CommandId,
    ) -> Result<bool, ReadError> {
        Ok(self.any_unsettled("command_id", command_id.as_str()))
    }
}
