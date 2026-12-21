//! A thread as the launch answers with it: `getThreadProjection`.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value, json};
use talia_kernel::{ReadError, Reads, RecordFilter, cause};
use talia_model::{RecordField, ThreadId};

const FIELDS: [RecordField; 15] = [
    RecordField::Runs,
    RecordField::Attempts,
    RecordField::Nodes,
    RecordField::Subagents,
    RecordField::ProviderSessions,
    RecordField::ProviderThreads,
    RecordField::ProviderTurns,
    RecordField::RuntimeRequests,
    RecordField::Messages,
    RecordField::Plans,
    RecordField::TurnItems,
    RecordField::CheckpointScopes,
    RecordField::Checkpoints,
    RecordField::ContextHandoffs,
    RecordField::ContextTransfers,
];

/// Every record of the thread as the client gets it, plus the turn items its
/// timeline shows. A
/// launched thread is new or was empty, so it has no inherited items.
pub(crate) async fn read(reads: &dyn Reads, thread_id: &ThreadId) -> Result<Value, ReadError> {
    let records = reads
        .thread_records(thread_id, &FIELDS, RecordFilter::default())
        .await?;
    let mut out = Map::new();
    macro_rules! put {
        ($($key:literal => $field:ident),* $(,)?) => {
            $(out.insert($key.into(), encode(&records.$field)?);)*
        };
    }
    put!(
        "thread" => thread,
        "runs" => runs,
        "attempts" => attempts,
        "nodes" => nodes,
        "subagents" => subagents,
        "providerSessions" => provider_sessions,
        "providerThreads" => provider_threads,
        "providerTurns" => provider_turns,
        "runtimeRequests" => runtime_requests,
        "messages" => messages,
        "plans" => plans,
        "turnItems" => turn_items,
        "checkpointScopes" => checkpoint_scopes,
        "checkpoints" => checkpoints,
        "contextHandoffs" => context_handoffs,
        "contextTransfers" => context_transfers,
    );
    if let Some(Value::Array(items)) = out.get_mut("turnItems") {
        items.iter_mut().for_each(omit_command_output);
    }
    let visible = visible_items(&out);
    out.insert("visibleTurnItems".into(), visible);
    out.insert("updatedAt".into(), out["thread"]["updatedAt"].clone());
    Ok(Value::Object(out))
}

/// A command's output stays on the server (`WireProjection.ts:505-518`); the
/// client asks for it when it shows the item. Upstream also shortens the bodies
/// of agent items, none of which a launch creates.
fn omit_command_output(item: &mut Value) {
    if item["type"] != "command_execution" {
        return;
    }
    let failed = item["exitCode"].as_i64().is_some_and(|code| code != 0);
    let Some(item) = item.as_object_mut() else {
        return;
    };
    let output = item.shift_remove("output");
    if failed {
        item.insert("outputIndicatesFailure".into(), true.into());
    }
    if output
        .as_ref()
        .and_then(Value::as_str)
        .is_some_and(|output| !output.trim().is_empty())
    {
        item.insert("outputOmitted".into(), true.into());
    }
}

fn encode(value: &impl serde::Serialize) -> Result<Value, ReadError> {
    serde_json::to_value(value).map_err(|error| ReadError::Failed {
        cause: cause(error),
    })
}

/// `createOrchestrationV2TurnItemVisibility`: a rewound run shows nothing, a
/// run that never started does not show its queued message, and an attempt that
/// was replaced does not show an interrupt nobody asked for.
fn visible_items(records: &Map<String, Value>) -> Value {
    let list = |key: &str| records[key].as_array().into_iter().flatten();
    let held: HashMap<&str, &str> = list("runs")
        .filter_map(|run| {
            let status = run["status"].as_str()?;
            let never_started = status == "cancelled" && run["startedAt"].is_null();
            (status == "rolled_back" || status == "queued" || never_started)
                .then_some((run["id"].as_str()?, status))
        })
        .collect();
    let superseded: HashSet<(&str, &str)> = list("attempts")
        .filter(|attempt| attempt["status"] == "superseded")
        .filter_map(|attempt| Some((attempt["runId"].as_str()?, attempt["rootNodeId"].as_str()?)))
        .collect();
    let interrupted: HashSet<&str> = list("turnItems")
        .filter(|item| item["type"] == "run_interrupt_request" && item["status"] != "cancelled")
        .filter_map(|item| item["runId"].as_str())
        .collect();
    let shown = list("turnItems").filter(|item| {
        let Some(run) = item["runId"].as_str() else {
            return true;
        };
        match held.get(run) {
            Some(&"rolled_back") => return false,
            Some(_) if item["type"] == "user_message" && item["inputIntent"] == "queued_turn" => {
                return false;
            }
            _ => {}
        }
        !(item["type"] == "run_interrupt_result"
            && item["nodeId"]
                .as_str()
                .is_some_and(|node| superseded.contains(&(run, node)))
            && !interrupted.contains(run))
    });
    shown
        .enumerate()
        .map(|(position, item)| {
            json!({
                "position": position,
                "visibility": "local",
                "sourceThreadId": item["threadId"],
                "sourceItemId": item["id"],
                "item": item,
            })
        })
        .collect()
}
