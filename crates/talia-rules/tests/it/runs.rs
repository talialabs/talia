use serde_json::{Value, json};
use talia_rules as rules;

use crate::support::{check, run_id, run_ids};

#[test]
fn matches_upstream() {
    check(include_str!("../data/cases_runs.jsonl"), |case| {
        let r = || case.records();
        match case.function {
            "next_run_ordinal" => json!(rules::next_run_ordinal(&r().runs)),
            "is_active_run" => run_ids(r().runs.iter().filter(|run| rules::is_active_run(run))),
            "is_live_run" => run_ids(r().runs.iter().filter(|run| rules::is_live_run(run))),
            "has_live_run" => json!(rules::has_live_run(&r().runs)),
            "never_started" => run_ids(r().runs.iter().filter(|run| rules::never_started(run))),
            "cancelled_before_start" => run_ids(
                r().runs
                    .iter()
                    .filter(|run| rules::cancelled_before_start(run)),
            ),
            "run_ran_after" => json!(
                r().runs
                    .iter()
                    .map(|a| {
                        r().runs
                            .iter()
                            .map(|b| rules::run_ran_after(a, b))
                            .collect::<Vec<_>>()
                    })
                    .collect::<Vec<_>>()
            ),
            "latest_executed_run" => run_id(rules::latest_executed_run(&r().runs)),
            "follow_up_owner_run" => run_id(rules::follow_up_owner_run(&r().runs)),
            "latest_started_run" => run_id(rules::latest_started_run(&r().runs)),
            "latest_stable_run" => run_id(rules::latest_stable_run(&r().runs)),
            "is_handoff_source_run" => run_ids(
                r().runs
                    .iter()
                    .filter(|run| rules::is_handoff_source_run(run)),
            ),
            "thread_has_unfinished_work" => json!(rules::thread_has_unfinished_work(
                &r().runs,
                &r().runtime_requests
            )),
            "worktree_setup_pending" => {
                json!(rules::worktree_setup_pending(&r().thread, &r().runs))
            }
            "worktree_pending" => json!(rules::worktree_pending(
                r().thread.worktree_path.as_deref(),
                &r().runs
            )),
            "delegated_task_terminal_status" => {
                json!(rules::delegated_task_terminal_status(case.arg("status")))
            }
            "is_terminal_delegated_task_status" => {
                json!(rules::is_terminal_delegated_task_status(case.arg("status")))
            }
            other => unknown(other),
        }
    });
}

fn unknown(function: &str) -> Value {
    panic!("no arm for {function}")
}
