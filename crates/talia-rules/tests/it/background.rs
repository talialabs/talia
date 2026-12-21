use std::collections::HashMap;

use serde_json::{Value, json};
use talia_model::*;
use talia_rules::{self as rules, BackgroundWork, TurnItemFields as _};

use crate::support::{Case, check, stored};

#[test]
fn matches_upstream() {
    check(include_str!("../data/cases_background.jsonl"), answer);
}

/// Every subagent row as if the shell read had joined `codex` as its owner.
fn owners(case: &Case) -> HashMap<TurnItemId, ProviderInstanceId> {
    if case.args["owned"].as_bool() != Some(true) {
        return HashMap::new();
    }
    case.records()
        .turn_items
        .iter()
        .filter(|item| matches!(item, TurnItem::Subagent(_)))
        .map(|item| {
            (
                item.id().clone(),
                ProviderInstanceId::new("codex").expect("an id"),
            )
        })
        .collect()
}

fn work<'a>(
    case: &'a Case,
    owners: &'a HashMap<TurnItemId, ProviderInstanceId>,
) -> BackgroundWork<'a> {
    let r = case.records();
    let latest = case.args["latestRun"].as_str();
    BackgroundWork {
        latest_run: r.runs.iter().find(|run| Some(run.id.as_str()) == latest),
        provider_threads: &r.provider_threads,
        turn_items: &r.turn_items,
        active_provider_thread_id: r
            .thread
            .active_provider_thread_id
            .as_ref()
            .filter(|_| case.flag("active")),
        has_active_run: case.args["hasActiveRun"].as_bool(),
        runs: case.flag("hasRuns").then_some(r.runs.as_slice()),
        pull_requests: match &r.thread.pull_requests {
            Some(Some(links)) => links,
            _ => &[],
        },
        owning_instances: Some(owners),
    }
}

fn tasks(case: &Case) -> Vec<talia_contracts::OrchestrationV2PendingBackgroundTask> {
    let owners = owners(case);
    rules::pending_background_work(&work(case, &owners))
}

fn answer(case: &Case) -> Value {
    let r = || case.records();
    match case.function {
        "pending_background_work" => Value::Array(tasks(case).iter().map(stored).collect()),
        "running_subagent_count" => {
            let owners = owners(case);
            json!(rules::running_subagent_count(&work(case, &owners)))
        }
        "has_pending_background_subagent" => {
            let tasks = tasks(case);
            json!(
                [None, Some("claudeAgent"), Some("codex")]
                    .map(|instance| rules::has_pending_background_subagent(&tasks, instance))
            )
        }
        "background_work_holds_completion" => {
            json!(rules::background_work_holds_completion(&tasks(case)))
        }
        "background_work_needs_user_action" => {
            json!(rules::background_work_needs_user_action(&tasks(case)))
        }
        "monitor_holds_wake_completion" => {
            let tasks = tasks(case);
            json!([false, true].map(|wake| rules::monitor_holds_wake_completion(wake, &tasks)))
        }
        "pending_background_turn_items" => json!(
            rules::pending_background_turn_items(&r().turn_items, Some(&r().runs))
                .iter()
                .map(|item| item.id().as_str())
                .collect::<Vec<_>>()
        ),
        "turn_item_update_can_end_background_work" => json!(
            r().turn_items
                .iter()
                .map(rules::turn_item_update_can_end_background_work)
                .collect::<Vec<_>>()
        ),
        "blocked_on_thread_wait" => json!(
            r().runs
                .iter()
                .map(|run| rules::blocked_on_thread_wait(Some(run), &r().turn_items))
                .collect::<Vec<_>>()
        ),
        "idle_compaction_window" => {
            let now: Timestamp = case.arg("now");
            rules::idle_compaction_window(r(), now.epoch_millis()).map_or(Value::Null, |window| {
                json!({
                    "runId": window.run_id,
                    "startMs": window.start_ms,
                    "endMs": window.end_ms,
                })
            })
        }
        "interrupt_result_turn_item" => stored(&rules::interrupt_result_turn_item(
            &r().runs[0],
            &r().nodes[0],
            &r().provider_threads[0],
            case.args["reason"].as_str(),
            case.arg("at"),
        )),
        other => panic!("no arm for {other}"),
    }
}
