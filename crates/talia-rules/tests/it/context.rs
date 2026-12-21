use std::collections::HashSet;

use serde_json::{Value, json};
use talia_model::*;
use talia_rules::{self as rules, TurnItemFields as _};

use crate::support::{Case, check, event_json, id, stored};

#[test]
fn matches_upstream() {
    check(include_str!("../data/cases_context.jsonl"), answer);
}

fn thread_id(thread: Option<&ProviderThread>) -> Value {
    id(thread, |thread| thread.id.to_string())
}

fn thread_ids(threads: &[&ProviderThread]) -> Value {
    json!(
        threads
            .iter()
            .map(|thread| thread.id.as_str())
            .collect::<Vec<_>>()
    )
}

fn transfer_id(transfer: Option<&ContextTransfer>) -> Value {
    id(transfer, |transfer| transfer.id.to_string())
}

fn per_run(r: &ThreadRecords, found: impl Fn(&Run) -> Value) -> Value {
    Value::Array(r.runs.iter().map(found).collect())
}

fn compactions(r: &ThreadRecords) -> Vec<TurnItem> {
    r.turn_items
        .iter()
        .filter(|item| matches!(item, TurnItem::Compaction(_)))
        .cloned()
        .collect()
}

fn answer(case: &Case) -> Value {
    let r = || case.records();
    match case.function {
        "scheduled_run_task_id" => per_run(r(), |run| {
            json!(rules::scheduled_run_task_id(run, &r().turn_items))
        }),
        "is_scheduled_fresh_run" => per_run(r(), |run| {
            json!(rules::is_scheduled_fresh_run(run, &r().turn_items))
        }),
        "context_boundary_ordinal" => json!(rules::context_boundary_ordinal(r())),
        "turn_items_since_context_boundary" => {
            let (boundary, items) = rules::turn_items_since_context_boundary(r());
            let ids: Vec<&str> = items.iter().map(|item| item.id().as_str()).collect();
            json!([boundary, ids])
        }
        "provider_threads_retired_by_compaction" => json!(
            rules::provider_threads_retired_by_compaction(r(), &compactions(r()))
                .iter()
                .map(|id| id.as_str())
                .collect::<Vec<_>>()
        ),
        "provider_thread_predates_boundary" => json!(
            r().provider_threads
                .iter()
                .map(
                    |thread| [0, 1, 3].map(|boundary| rules::provider_thread_predates_boundary(
                        thread, boundary
                    ))
                )
                .collect::<Vec<_>>()
        ),
        "conversation_provider_thread" => thread_id(rules::conversation_provider_thread(r())),
        "dispatch_provider_thread" => Value::Array(
            r().messages
                .iter()
                .map(|message| {
                    Value::Array(
                        [false, true]
                            .map(|fresh| {
                                thread_id(rules::dispatch_provider_thread(r(), message, fresh))
                            })
                            .to_vec(),
                    )
                })
                .collect(),
        ),
        "root_provider_threads_for_provider" => {
            let compactions = compactions(r());
            let retired = rules::provider_threads_retired_by_compaction(r(), &compactions);
            Value::Array(
                ["claudeAgent", "claude-2", "codex"]
                    .map(|instance| {
                        thread_ids(&rules::root_provider_threads_for_provider(
                            r(),
                            instance,
                            &retired,
                        ))
                    })
                    .to_vec(),
            )
        }
        "last_delivered_run_for_provider_thread" => Value::Array(
            ["pt-1", "pt-2", "pt-3"]
                .map(|thread| {
                    let thread = ProviderThreadId::new(thread).expect("an id");
                    id(
                        rules::last_delivered_run_for_provider_thread(r(), &thread),
                        |run| run.id.to_string(),
                    )
                })
                .to_vec(),
        ),
        "context_source_point_for_run" => per_run(r(), |run| {
            stored(&rules::context_source_point_for_run(r(), run))
        }),
        "pending_fork_transfer" => transfer_id(rules::pending_fork_transfer(r())),
        "pending_merge_back_transfers" => json!(
            rules::pending_merge_back_transfers(r())
                .iter()
                .map(|transfer| transfer.id.as_str())
                .collect::<Vec<_>>()
        ),
        "latest_context_transfer" => {
            let transfers: Vec<&ContextTransfer> = r().context_transfers.iter().collect();
            transfer_id(rules::latest_context_transfer(&transfers))
        }
        "fork_transfer_superseded_event" => event_json(&rules::fork_transfer_superseded_event(
            &r().context_transfers[0],
            RunId::new("run-1").expect("an id"),
            ProviderInstanceId::new("codex").expect("an id"),
            case.arg("now"),
        )),
        "is_shown_user_message_item" => json!(
            r().turn_items
                .iter()
                .map(rules::is_shown_user_message_item)
                .collect::<Vec<_>>()
        ),
        "is_model_switch_candidate" => per_run(r(), |run| json!(rules::is_model_switch_candidate(run))),
        "anchors_model_switch" => {
            let shown: HashSet<&str> = r()
                .turn_items
                .iter()
                .filter(|item| rules::is_shown_user_message_item(item))
                .filter_map(|item| match item {
                    TurnItem::UserMessage(item) => Some(item.message_id.as_str()),
                    _ => None,
                })
                .collect();
            per_run(r(), |run| json!(rules::anchors_model_switch(run, &shown)))
        }
        "model_switch_since" => {
            let to: ModelSelection = case.arg("to");
            let baseline: Option<ModelSelection> = case.arg("baseline");
            rules::model_switch_since(r(), &to, baseline.as_ref())
                .map_or(Value::Null, |change| stored(&change))
        }
        "should_prepare_legacy_import_handoff" => {
            json!(rules::should_prepare_legacy_import_handoff(
                case.arg("historyOrigin"),
                case.flag("hasNativeHistory"),
                case.flag("hasCompletedRun"),
                case.arg("legacyImportItemCount"),
            ))
        }
        "append_context_handoff_id" => {
            let list: Vec<ContextHandoffId> = case.arg("list");
            let added: Option<ContextHandoffId> = case.arg("added");
            json!(rules::append_context_handoff_id(&list, added.as_ref()))
        }
        other => panic!("no arm for {other}"),
    }
}
