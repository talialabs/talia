//! The threads of an answer as they were, with every write since.

use std::sync::Mutex;

use async_trait::async_trait;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_kernel::{
    EffectRequest, EffectStatus, ItemTail, ReadError, Reads, RecordFilter, SettledSubagents,
    StoredEffect,
};
use talia_model::*;

/// Answers a read with what upstream's store answered to the same read, in
/// upstream's order, and otherwise from the threads as they are now.
pub struct Stored {
    threads: Mutex<Value>,
    pub effects: Mutex<Vec<Value>>,
    recorded: Mutex<Vec<Value>>,
    /// The commands handled before.
    pub receipts: Vec<Value>,
    /// Reads that upstream did not make in this case.
    pub own: Mutex<Vec<Value>>,
    /// The threads the server finds unread messages in when it starts.
    pub unread: Mutex<Vec<ThreadId>>,
}

const LISTS: [(RecordField, &str, &str); 13] = [
    (RecordField::Runs, "runs", "run."),
    (RecordField::Attempts, "attempts", "run-attempt."),
    (RecordField::Nodes, "nodes", "node."),
    (RecordField::Subagents, "subagents", "subagent."),
    (
        RecordField::ProviderSessions,
        "providerSessions",
        "provider-session.",
    ),
    (
        RecordField::ProviderThreads,
        "providerThreads",
        "provider-thread.",
    ),
    (
        RecordField::ProviderTurns,
        "providerTurns",
        "provider-turn.",
    ),
    (
        RecordField::RuntimeRequests,
        "runtimeRequests",
        "runtime-request.",
    ),
    (RecordField::Messages, "messages", "message."),
    (RecordField::TurnItems, "turnItems", "turn-item."),
    (
        RecordField::CheckpointScopes,
        "checkpointScopes",
        "checkpoint-scope.",
    ),
    (RecordField::Checkpoints, "checkpoints", "checkpoint."),
    (
        RecordField::ContextTransfers,
        "contextTransfers",
        "context-transfer.",
    ),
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
        turn_item_request_ids => "turnItemRequestIds",
        message_roles => "messageRoles", message_ids => "messageIds",
        message_run_ids => "messageRunIds", node_ids => "nodeIds", node_run_id => "nodeRunId",
        stop_run_ids => "stopRunIds", run_ids => "runIds", run_statuses => "runStatuses",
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
    );
    if filter.omit_settled_subagents == SettledSubagents::Omit {
        out["omitSettledSubagents"] = json!(true);
        used.omit_settled_subagents = SettledSubagents::Omit;
    }
    if let Some(recent) = &filter.recent_command_runs {
        out["recentCommandRuns"] = json!({
            "keepRunIds": recent.keep_run_ids,
            "omitOlderCompletedRuns": if recent.for_dispatch { json!("dispatch") } else { json!(true) },
        });
        if let Some(message) = &recent.keep_message_id {
            out["recentCommandRuns"]["keepMessageId"] = json!(message);
        }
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

impl Stored {
    pub fn new(answer: &Value) -> Self {
        let table = |name: &str| {
            let rows = answer["before"]["tables"][name].as_array();
            rows.cloned().unwrap_or_default()
        };
        Self {
            threads: Mutex::new(answer["before"]["threads"].clone()),
            effects: Mutex::new(table("orchestration_v2_effect_outbox")),
            receipts: table("orchestration_command_receipts"),
            recorded: Mutex::new(answer["reads"].as_array().cloned().unwrap_or_default()),
            own: Mutex::default(),
            unread: Mutex::default(),
        }
    }

    /// Stores what an event says.
    pub fn apply(&self, thread_id: &str, kind: &str, payload: &Value) {
        let mut threads = self.threads.lock().unwrap();
        let thread = &mut threads[thread_id];
        if kind.starts_with("thread.") {
            thread["thread"] = payload.clone();
        }
        let list = LISTS.iter().find(|(_, _, events)| kind.starts_with(events));
        let Some((_, list, _)) = list.filter(|_| payload.get("id").is_some()) else {
            return;
        };
        let rows = thread[list].as_array_mut().unwrap();
        match rows.iter_mut().find(|row| row["id"] == payload["id"]) {
            Some(row) => *row = payload.clone(),
            None => rows.push(payload.clone()),
        }
    }

    /// The first record of a list that `change` accepts, changed by it.
    pub fn change(&self, thread_id: &str, change: impl FnOnce(&mut Value)) {
        change(&mut self.threads.lock().unwrap()[thread_id]);
    }

    fn rows(&self, thread_id: &ThreadId, list: &str) -> Vec<Value> {
        let threads = self.threads.lock().unwrap();
        let rows = threads[thread_id.as_str()][list].as_array();
        rows.cloned().unwrap_or_default()
    }

    /// The next answer upstream's store gave to this read.
    fn answered(&self, method: &str, matches: impl Fn(&Value) -> bool) -> Option<Value> {
        let mut recorded = self.recorded.lock().unwrap();
        let at = recorded
            .iter()
            .position(|read| read["method"] == method && matches(&read["args"]))?;
        Some(recorded.remove(at)["result"].take())
    }

    pub fn forget_recorded(&self) {
        self.recorded.lock().unwrap().clear();
    }

    pub fn unsettled(&self, column: &str, wanted: &str) -> Option<String> {
        let effects = self.effects.lock().unwrap();
        let row = effects.iter().find(|row| {
            row[column] == wanted && (row["status"] == "pending" || row["status"] == "running")
        });
        row.map(|row| row["effect_id"].as_str().unwrap().to_owned())
    }
}

#[async_trait]
impl Reads for Stored {
    async fn find_thread(&self, thread_id: &ThreadId) -> Result<Option<Thread>, ReadError> {
        let threads = self.threads.lock().unwrap();
        Ok(threads.get(thread_id.as_str()).map(|t| parse(&t["thread"])))
    }

    async fn thread_records(
        &self,
        thread_id: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        let filter = filter_json(&filter);
        let names = LISTS.iter().filter(|(field, _, _)| fields.contains(field));
        let names: Vec<&str> = names.map(|(_, name, _)| *name).collect();
        assert_eq!(names.len(), fields.len(), "a list these tests do not know");
        let recorded = self.answered("getThreadRecords", |args| {
            let asked = args[1].as_array();
            args[0] == json!(thread_id)
                && asked.is_some_and(|asked| {
                    asked.len() == names.len() && names.iter().all(|n| asked.contains(&json!(n)))
                })
                && args.get(2).unwrap_or(&json!({})) == &filter
        });
        let mut found = match recorded {
            Some(found) => found,
            None => {
                { self.own.lock().unwrap() }.push(json!([names, filter]));
                let threads = self.threads.lock().unwrap();
                let mut all = { threads.get(thread_id.as_str()).cloned() }
                    .ok_or(ReadError::NotFound(thread_id.clone()))?;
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
                other => panic!("this crate does not read {other}"),
            }
        }
        Ok(records)
    }

    async fn fork_source_run_ids(&self, thread_id: &ThreadId) -> Result<Vec<RunId>, ReadError> {
        let asked = |args: &Value| args[0] == json!(thread_id);
        let found = self.answered("getForkSourceRunIds", asked);
        Ok(parse(&found.expect("upstream asked too")))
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
        let same = |args: &Value| args[0] == json!(thread_id) && args[1] == asked;
        let found = self.answered("getTurnItemTail", same);
        Ok(parse(&found.expect("upstream asked too")))
    }

    async fn turn_item(
        &self,
        thread_id: &ThreadId,
        item_id: &TurnItemId,
    ) -> Result<Option<TurnItem>, ReadError> {
        let items = self.rows(thread_id, "turnItems");
        let item = items.iter().find(|item| item["id"] == json!(item_id));
        Ok(item.map(parse))
    }

    async fn next_turn_item_ordinal(&self, _thread_id: &ThreadId) -> Result<u64, ReadError> {
        let answered = self.answered("getNextTurnItemOrdinal", |_| true);
        Ok(answered.map_or(1, |next| next.as_u64().unwrap()))
    }

    async fn message_count(&self, thread_id: &ThreadId) -> Result<u64, ReadError> {
        Ok(self.rows(thread_id, "messages").len() as u64)
    }

    async fn effect_is_unsettled(&self, effect_id: &str) -> Result<bool, ReadError> {
        Ok(self.unsettled("effect_id", effect_id).is_some())
    }

    async fn stored_effect(&self, effect_id: &str) -> Result<Option<StoredEffect>, ReadError> {
        let effects = self.effects.lock().unwrap();
        let row = effects.iter().find(|row| row["effect_id"] == effect_id);
        Ok(row.map(|row| {
            let request: Value =
                serde_json::from_str(row["payload_json"].as_str().unwrap()).unwrap();
            StoredEffect {
                id: parse(&row["effect_id"]),
                thread_id: parse(&row["thread_id"]),
                request: parse(&request),
                status: EffectStatus::Succeeded,
                attempts: 1,
                created_at: parse(&row["created_at"]),
            }
        }))
    }

    async fn command_has_unsettled_effects(
        &self,
        command_id: &CommandId,
    ) -> Result<bool, ReadError> {
        Ok(self.unsettled("command_id", command_id.as_str()).is_some())
    }

    async fn first_steers(
        &self,
        thread_id: &ThreadId,
        message_ids: &[MessageId],
    ) -> Result<Vec<StoredEffect>, ReadError> {
        let effects = self.effects.lock().unwrap();
        let steers = effects.iter().filter(|row| {
            row["effect_type"] == "provider-turn.steer" && row["thread_id"] == json!(thread_id)
        });
        let mut first: Vec<StoredEffect> = Vec::new();
        for row in steers {
            let request: Value =
                serde_json::from_str(row["payload_json"].as_str().unwrap()).unwrap();
            let asked = message_ids
                .iter()
                .any(|id| request["messageId"] == json!(id));
            let request: EffectRequest = parse(&request);
            if asked
                && first
                    .iter()
                    .all(|earlier| message_of(earlier) != message_of_request(&request))
            {
                first.push(StoredEffect {
                    id: parse(&row["effect_id"]),
                    thread_id: thread_id.clone(),
                    request,
                    status: EffectStatus::Succeeded,
                    attempts: 1,
                    created_at: parse(&row["created_at"]),
                });
            }
        }
        Ok(first)
    }

    async fn threads_with_unread_steers(&self) -> Result<Vec<ThreadId>, ReadError> {
        Ok(self.unread.lock().unwrap().clone())
    }
}

fn message_of_request(request: &EffectRequest) -> &MessageId {
    match request {
        EffectRequest::TurnSteer { message_id, .. } => message_id,
        other => panic!("{other:?}"),
    }
}

fn message_of(effect: &StoredEffect) -> &MessageId {
    message_of_request(&effect.request)
}
