use std::time::Duration;

use serde_json::{Value, json};
use talia_contracts::OrchestrationV2Checkpoint as Checkpoint;
use talia_model::*;
use talia_prims::SeededRandom;
use talia_rules::{self as rules, Delivery, WakeTrigger};

use crate::support::{Case, check, id, stored};

#[test]
fn matches_upstream() {
    check(include_str!("../data/cases_commands.jsonl"), answer);
}

fn run<'a>(case: &'a Case, id: &Value) -> Option<&'a Run> {
    case.records()
        .runs
        .iter()
        .find(|run| Some(run.id.as_str()) == id.as_str())
}

fn per_run(case: &Case, found: impl Fn(&Run) -> Value) -> Value {
    Value::Array(case.records().runs.iter().map(found).collect())
}

fn effect(effect: &talia_kernel::PendingEffect) -> Value {
    json!({
        "id": effect.id,
        "commandId": effect.command_id,
        "threadId": effect.thread_id,
        "request": effect.request,
    })
}

fn dispatch(
    message: Result<
        Option<talia_contracts::OrchestrationV2CommandMessageDispatch>,
        serde_json::Error,
    >,
) -> Value {
    message
        .expect("a message")
        .map_or(Value::Null, |message| stored(&message))
}

/// A checkpoint of which only the id and the run matter here.
fn checkpoint(run_id: &Value) -> Checkpoint {
    crate::support::read(&json!({
        "id": "checkpoint-1",
        "threadId": "thread-1",
        "scopeId": "scope-1",
        "runId": run_id,
        "nodeId": "node-1",
        "parentCheckpointId": null,
        "ordinalWithinScope": 0,
        "appRunOrdinal": null,
        "ref": "ref-1",
        "status": "ready",
        "files": [],
        "capturedAt": "2026-01-01T00:00:00.000Z",
    }))
}

fn command_ids() -> (CommandId, ThreadId) {
    (
        CommandId::new("command-1").expect("an id"),
        ThreadId::new("thread-1").expect("an id"),
    )
}

fn answer(case: &Case) -> Value {
    let r = || case.records();
    match case.function {
        "delegated_completion_wake_detail" => json!(rules::delegated_completion_wake_detail(
            &case.arg::<Vec<NodeId>>("taskIds"),
            &r().subagents
        )),
        "has_running_delegated_tasks" => {
            json!(rules::has_running_delegated_tasks(&r().subagents))
        }
        "cancelled_app_owned_task" => Value::Array(
            r().subagents
                .iter()
                .map(|task| stored(&rules::cancelled_app_owned_task(task, case.arg("now"))))
                .collect(),
        ),
        "monitor_update_run_ids" => {
            let found = rules::monitor_update_run_ids(&r().messages, &r().runs);
            per_run(case, |run| json!(found.contains(&run.id)))
        }
        "cancel_covers_run" => Value::Array(
            std::iter::once(None)
                .chain(r().runs.iter().map(Some))
                .map(|cancelled| {
                    per_run(case, |run| {
                        json!(rules::cancel_covers_run(
                            &r().runs,
                            &r().messages,
                            cancelled.map(|run| &run.id),
                            run
                        ))
                    })
                })
                .collect(),
        ),
        "ran_since" => per_run(case, |run| {
            per_run(case, |floor| json!(rules::ran_since(run, floor)))
        }),
        "report_runs_read" => {
            let reports: Vec<&Run> = case.args["reports"]
                .as_array()
                .expect("a list")
                .iter()
                .filter_map(|id| run(case, id))
                .collect();
            let floor = run(case, &case.args["floor"]);
            per_run(case, |found| {
                json!(rules::report_runs_read(
                    &r().runs,
                    &r().messages,
                    floor,
                    found,
                    &reports
                ))
            })
        }
        "wake_work_started_at" => {
            let trigger = &case.args["trigger"];
            let sender: Option<ThreadId> = crate::support::read(&trigger["senderThreadId"]);
            let trigger = WakeTrigger {
                created_by: crate::support::read(&trigger["createdBy"]),
                creation_source: crate::support::read(&trigger["creationSource"]),
                sender_thread_id: sender.as_ref(),
                is_notification: trigger.get("notification").is_some(),
                is_delegated_completion: trigger.get("delegatedCompletion").is_some(),
                is_restart_continuation: trigger.get("restartContinuationOfRunId").is_some(),
            };
            let delivery = match case.text("delivery") {
                "immediate" => Delivery::Immediate,
                "automatic-queue" => Delivery::AutomaticQueue,
                _ => Delivery::ExplicitQueue,
            };
            json!(rules::wake_work_started_at(r(), &trigger, delivery))
        }
        "run_for_source_point" => id(
            rules::run_for_source_point(
                &r().runs,
                &[checkpoint(&case.args["run"])],
                &case.arg("point"),
            ),
            |run| run.id.to_string(),
        ),
        "may_start_subagent_followup" => {
            json!(rules::may_start_subagent_followup(&case.arg("command")))
        }
        "metadata_update_continuation" => {
            dispatch(rules::metadata_update_continuation(&case.arg("command")))
        }
        "thread_create_initial_message" => {
            dispatch(rules::thread_create_initial_message(&case.arg("command")))
        }
        "decode_user_input_answers" => {
            json!(rules::decode_user_input_answers(&case.args["value"]))
        }
        "thread_title_generation_effect" => {
            let (command, thread) = command_ids();
            effect(&rules::thread_title_generation_effect(
                &command,
                &thread,
                case.arg("kind"),
            ))
        }
        "delegated_tasks_stop_effect" => {
            let (command, thread) = command_ids();
            effect(&rules::delegated_tasks_stop_effect(
                &command,
                &thread,
                case.args["reason"].as_str(),
            ))
        }
        "without_preparation_result" => {
            let TurnItem::CommandExecution(item) = case.arg::<TurnItem>("item") else {
                panic!("not a command");
            };
            stored(&TurnItem::CommandExecution(Box::new(
                rules::without_preparation_result(&item),
            )))
        }
        "constants" => json!([
            rules::WORKSPACE_PREPARATION_INPUT,
            rules::QUEUED_TURN_START_GRACE_MS,
            rules::QUEUED_TURN_STEER_WINDOW_MS,
            rules::RUNTIME_REQUEST_DELIVERY_FAILED_MESSAGE,
            rules::DELEGATED_CHILD_RUN_WINDOW,
            rules::FRESH_CONTEXT_DETACH_REASON,
        ]),
        "parent_task_sync_retry" => {
            let schedule = rules::parent_task_sync_retry();
            let random = SeededRandom::from_number(1);
            let mut steps = schedule.run();
            let mut now = Duration::ZERO;
            let mut delays = Vec::new();
            while let Some(delay) = steps.next(now, &random) {
                delays.push(delay.as_millis() as u64);
                now += delay;
                if delays.len() >= 200 {
                    break;
                }
            }
            json!(delays)
        }
        "database_error_message" => json!(rules::database_error_message(
            case.args["errcode"].as_i64().map(|code| code as i32)
        )),
        "provider_display_name" => json!(rules::provider_display_name(case.text("instance"))),
        "capability_rejection_message" => json!(rules::capability_rejection_message(
            case.text("instance"),
            case.text("capability")
        )),
        "dispatch_error_message" => {
            let chain: Vec<String> = case.arg("chain");
            json!(rules::dispatch_error_message(
                chain.iter().map(String::as_str)
            ))
        }
        other => panic!("no arm for {other}"),
    }
}
