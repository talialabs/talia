//! The threads of an answer as they were, with every write since.

use std::sync::Mutex;

use async_trait::async_trait;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_kernel::{ReadError, Reads, RecordFilter, SettledSubagents};
use talia_model::*;

/// Answers a read with what upstream's store answered to the same read, in
/// upstream's order, and otherwise from the threads as they are now.
pub struct Stored {
    threads: Mutex<Value>,
    pub effects: Mutex<Vec<Value>>,
    recorded: Mutex<Vec<Value>>,
    /// Reads that upstream did not make in this case.
    pub own: Mutex<Vec<Value>>,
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

fn parse<T: DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).unwrap_or_else(|error| panic!("{error}: {value:#}"))
}

/// The filter as upstream's caller writes it, for the fields this crate uses.
fn filter_json(filter: &RecordFilter) -> Value {
    let mut out = json!({});
    let mut used = RecordFilter::default();
    macro_rules! list {
        ($($field:ident => $name:literal),* $(,)?) => {$(
            if let Some(list) = &filter.$field {
                out[$name] = json!(list);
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
    list!(
        run_statuses => "runStatuses", message_roles => "messageRoles",
        message_ids => "messageIds", turn_item_types => "turnItemTypes",
        turn_item_statuses => "turnItemStatuses", turn_item_run_ids => "turnItemRunIds",
        context_transfer_statuses => "contextTransferStatuses",
    );
    flag!(
        omit_settled_leaf_nodes => "omitSettledLeafNodes",
        omit_settled_subagent_records => "omitSettledSubagentRecords",
    );
    if filter.omit_settled_subagents == SettledSubagents::Omit {
        out["omitSettledSubagents"] = json!(true);
        used.omit_settled_subagents = SettledSubagents::Omit;
    }
    if let Some(recent) = &filter.recent_command_runs {
        assert!(recent.omit_older_completed_runs && !recent.for_dispatch);
        assert_eq!(recent.keep_message_id, None);
        out["recentCommandRuns"] =
            json!({ "omitOlderCompletedRuns": true, "keepRunIds": recent.keep_run_ids });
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
    match list {
        "runs" => one_of("runStatuses", "status"),
        "messages" => one_of("messageRoles", "role") && one_of("messageIds", "id"),
        "turnItems" => {
            one_of("turnItemTypes", "type")
                && one_of("turnItemStatuses", "status")
                && one_of("turnItemRunIds", "runId")
        }
        "contextTransfers" => one_of("contextTransferStatuses", "status"),
        _ => true,
    }
}

impl Stored {
    pub fn new(answer: &Value) -> Self {
        let effects = &answer["before"]["tables"]["orchestration_v2_effect_outbox"];
        Self {
            threads: Mutex::new(answer["before"]["threads"].clone()),
            effects: Mutex::new(effects.as_array().cloned().unwrap_or_default()),
            recorded: Mutex::new(answer["reads"].as_array().cloned().unwrap_or_default()),
            own: Mutex::default(),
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

    async fn turn_item(
        &self,
        _thread_id: &ThreadId,
        _item_id: &TurnItemId,
    ) -> Result<Option<TurnItem>, ReadError> {
        panic!("this crate reads no single item")
    }

    async fn next_turn_item_ordinal(&self, _thread_id: &ThreadId) -> Result<u64, ReadError> {
        let answered = self.answered("getNextTurnItemOrdinal", |_| true);
        Ok(answered.map_or(1, |next| next.as_u64().unwrap()))
    }

    async fn effect_is_unsettled(&self, effect_id: &str) -> Result<bool, ReadError> {
        Ok(self.unsettled("effect_id", effect_id).is_some())
    }
}
