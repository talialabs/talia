//! The rules and the wake texts against what upstream's `pullRequestWatch.ts`
//! answered; `tests/upstream/record.sh watch_rules` records that.

use serde_json::{Value, json};
use talia_contracts::ThreadPullRequestWatch;

use super::message;
use super::rules::{Change, Check, Detail, Remark, Report, evaluate};

const RECORDED: &str = include_str!("../../tests/upstream/expected/watch_rules.json");

fn check(value: &Value) -> Check {
    serde_json::from_value(value.clone()).expect("a check")
}

fn checks(value: &Value) -> Vec<Check> {
    value
        .as_array()
        .expect("checks")
        .iter()
        .map(check)
        .collect()
}

fn count(value: &Value) -> usize {
    usize::try_from(value.as_u64().expect("a count")).expect("a count")
}

fn change(value: &Value) -> Change {
    match value["kind"].as_str().expect("a kind") {
        "checks-failed" => Change::ChecksFailed(checks(&value["failed"])),
        "checks-passed" => Change::ChecksPassed {
            count: count(&value["count"]),
            required: value["required"] == true,
        },
        "checks-finished" => Change::ChecksFinished {
            passed: count(&value["passed"]),
            failing: checks(&value["failing"]),
        },
        "checks-awaiting-approval" => Change::ChecksAwaitingApproval(checks(&value["checks"])),
        "remarks" => {
            let remarks: Vec<Remark> =
                serde_json::from_value(value["remarks"].clone()).expect("remarks");
            Change::Remarks(remarks)
        }
        "no-checks" => Change::NoChecks {
            minutes: value["minutes"].as_i64().expect("minutes"),
        },
        "conflicting" => Change::Conflicting,
        "needs-rebase" => Change::NeedsRebase,
        "merge-queue-removed" => Change::MergeQueueRemoved {
            reason: value["reason"].as_str().map(str::to_owned),
        },
        other => panic!("an unknown change {other}"),
    }
}

/// A change as far as the recorded one and ours can be told apart: its kind and
/// what it names.
fn named(change: &Change) -> Value {
    let names = |list: &[Check]| list.iter().map(|c| c.name.clone()).collect::<Vec<_>>();
    match change {
        Change::ChecksFailed(failed) => json!([change.kind(), names(failed)]),
        Change::ChecksPassed { count, required } => json!([change.kind(), count, required]),
        Change::ChecksFinished { passed, failing } => {
            json!([change.kind(), passed, names(failing)])
        }
        Change::ChecksAwaitingApproval(list) => json!([change.kind(), names(list)]),
        Change::Remarks(remarks) => {
            let ids: Vec<&str> = remarks.iter().map(|r| r.id.as_str()).collect();
            json!([change.kind(), ids])
        }
        Change::NoChecks { minutes } => json!([change.kind(), minutes]),
        Change::RequiredMissing { names, minutes } => json!([change.kind(), names, minutes]),
        Change::MergeQueueRemoved { reason } => json!([change.kind(), reason]),
        Change::Conflicting | Change::NeedsRebase => json!([change.kind()]),
    }
}

fn watch(value: &Value) -> ThreadPullRequestWatch {
    serde_json::from_value(value.clone()).expect("a watch")
}

#[test]
fn the_rules_and_the_wakes_are_upstreams() {
    let cases: Vec<Value> = serde_json::from_str(RECORDED).expect("the recorded cases");
    let mut counted = [0; 3];
    for (index, case) in cases.iter().enumerate() {
        let (args, result) = (&case["args"], &case["result"]);
        match case["name"].as_str().expect("a function") {
            "evaluatePullRequestWatch" => {
                counted[0] += 1;
                let detail: Detail = serde_json::from_value(args[1].clone()).expect("a detail");
                let remarks: Option<Vec<Remark>> =
                    serde_json::from_value(args[2].clone()).expect("remarks");
                let now = args[3].as_i64().expect("now");
                let report = evaluate(&watch(&args[0]), &detail, remarks.as_deref(), now);
                let ours: Vec<Value> = report.changes.iter().map(named).collect();
                let theirs: Vec<Value> = result["changes"]
                    .as_array()
                    .expect("changes")
                    .iter()
                    .map(|c| named(&change(c)))
                    .collect();
                assert_eq!(ours, theirs, "case {index}: {args}");
                assert_eq!(
                    report.exhausted,
                    result["exhausted"] == true,
                    "case {index}"
                );
                assert_eq!(
                    serde_json::to_value(&report.next).expect("our watch"),
                    serde_json::to_value(watch(&result["next"])).expect("their watch"),
                    "case {index}: {args}"
                );
            }
            "pullRequestWatchMessage" => {
                counted[1] += 1;
                let input = &args[0];
                let report = Report {
                    changes: input["report"]["changes"]
                        .as_array()
                        .expect("changes")
                        .iter()
                        .map(change)
                        .collect(),
                    next: watch(&json!({
                        "startedAt": "", "headSha": null, "failedChecks": [], "passed": false,
                        "remarksThrough": "", "remarkIds": [], "conflicting": false, "wakes": 0,
                    })),
                    exhausted: input["report"]["exhausted"] == true,
                };
                let section = message::update(
                    input["number"].as_u64().expect("a number"),
                    input["url"].as_str().expect("a url"),
                    input["baseBranch"].as_str().expect("a branch"),
                    input["headSha"].as_str(),
                    &report,
                );
                same_wake(&section.expect("a wake"), result, index);
            }
            _ => {
                counted[2] += 1;
                let input = &args[0];
                let detail: Detail =
                    serde_json::from_value(input["detail"].clone()).expect("a detail");
                let section = message::end(
                    input["number"].as_u64().expect("a number"),
                    input["url"].as_str().expect("a url"),
                    &detail,
                );
                same_wake(&section.expect("a wake"), result, index);
            }
        }
    }
    assert!(counted.iter().all(|&n| n > 0), "{counted:?}");
}

fn same_wake(
    ours: &talia_contracts::OrchestrationV2NotificationSourceMonitorPullRequestSection,
    theirs: &Value,
    index: usize,
) {
    let text = theirs["text"].as_str().expect("a text");
    assert_eq!(ours.text, talia_agent_names::text(text), "case {index}");
    assert_eq!(
        json!([ours.outcome, ours.summary]),
        json!([
            theirs["notification"]["outcome"],
            theirs["notification"]["summary"]
        ]),
        "case {index}"
    );
}
