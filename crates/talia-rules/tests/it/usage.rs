use serde_json::{Value, json};
use talia_model::*;
use talia_rules as rules;

use crate::support::{Case, check, id};

#[test]
fn matches_upstream() {
    check(include_str!("../data/cases_usage.jsonl"), answer);
}

fn run_id(run: Option<&Run>) -> Value {
    id(run, |run| run.id.to_string())
}

fn answer(case: &Case) -> Value {
    let r = || case.records();
    let session_error = || case.args["sessionError"].as_str();
    match case.function {
        "latest_root_provider_failure_item" => Value::Array(
            std::iter::once(None)
                .chain(r().runs.iter().map(Some))
                .map(|run| {
                    id(
                        rules::latest_root_provider_failure_item(run, &r().turn_items),
                        |item| item.id.to_string(),
                    )
                })
                .collect(),
        ),
        "thread_error_summary" => Value::Array(
            r().runs
                .iter()
                .map(|run| {
                    let failure = rules::latest_root_provider_failure(Some(run), &r().turn_items);
                    let summary = rules::thread_error_summary(failure, session_error());
                    json!({
                        "usageLimitResetAt": summary.usage_limit_reset_at,
                        "lastError": summary.last_error,
                        "lastErrorClass": summary.last_error_class,
                        "lastErrorCode": summary.last_error_code,
                    })
                })
                .collect(),
        ),
        "usage_limit_blocked_run" => run_id(rules::usage_limit_blocked_run(
            &r().runs,
            &r().turn_items,
            session_error(),
        )),
        "usage_limit_run_presented_as_latest" => run_id(rules::usage_limit_run_presented_as_latest(
            &r().runs,
            &r().turn_items,
            session_error(),
        )),
        "latest_unheld_run" => run_id(rules::latest_unheld_run(&r().runs)),
        "usage_limit_continuation_chain" => Value::Array(
            r().runs
                .iter()
                .map(|run| {
                    crate::support::run_ids(rules::usage_limit_continuation_chain(run, &r().runs))
                })
                .collect(),
        ),
        "usage_limit_recovery_reset_at" => json!(
            std::iter::once(None)
                .chain(r().runs.iter().map(Some))
                .map(|run| rules::usage_limit_recovery_reset_at(run, &r().runs, &r().turn_items))
                .collect::<Vec<_>>()
        ),
        "usage_limit_holds_queue" => json!(rules::usage_limit_holds_queue(
            r(),
            case.text("instance"),
            case.arg("now")
        )),
        "refused_continuation_retry_at" => json!(rules::refused_continuation_retry_at(
            case.arg("at"),
            case.arg("refusals")
        )),
        "resolve_project_provider_instance_enabled" => {
            json!(rules::resolve_project_provider_instance_enabled(
                &case.arg("settings"),
                case.args["project"].as_str(),
                case.text("instance"),
            ))
        }
        "instance_disabled_for_project" => json!(rules::instance_disabled_for_project(
            &case.arg("settings"),
            case.text("project"),
            case.text("instance"),
        )),
        "resolve_provider_instance_enabled" => json!(rules::resolve_provider_instance_enabled(
            case.text("driver"),
            case.args["enabled"].as_bool(),
            Some(&case.args["config"]).filter(|config| !config.is_null()),
        )),
        other => panic!("no arm for {other}"),
    }
}
