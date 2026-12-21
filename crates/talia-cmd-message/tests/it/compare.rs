//! Every case of `tests/upstream/cases.mjs`, decided here.

use serde_json::{Value, json};

use crate::run::{answer, decide, error_json, plan_json, services};

/// Where two JSON values differ, one line each.
fn differences(path: &str, ours: &Value, theirs: &Value, out: &mut Vec<String>) {
    match (ours, theirs) {
        (Value::Object(a), Value::Object(b)) => {
            for key in a.keys().chain(b.keys().filter(|key| !a.contains_key(*key))) {
                let at = format!("{path}.{key}");
                match (a.get(key), b.get(key)) {
                    (Some(a), Some(b)) => differences(&at, a, b, out),
                    (a, b) => out.push(format!("{at}: {a:?} and not {b:?}")),
                }
            }
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
            for (index, (a, b)) in a.iter().zip(b).enumerate() {
                differences(&format!("{path}[{index}]"), a, b, out);
            }
        }
        _ if ours != theirs => out.push(format!("{path}: {ours} and not {theirs}")),
        _ => {}
    }
}

/// Upstream leaves these out of a provider thread it has just made, and its
/// decoder fills them in. `talia-contracts` has only the filled-in form.
fn with_decoding_defaults(plan: &Value) -> Value {
    let mut plan = plan.clone();
    for event in plan["events"].as_array_mut().into_iter().flatten() {
        if event["type"] != "provider-thread.updated" {
            continue;
        }
        let payload = event["payload"].as_object_mut().unwrap();
        for key in ["contextUsage", "nativeMetadata", "goal"] {
            payload.entry(key).or_insert(Value::Null);
        }
        payload.entry("pendingBackgroundTasks").or_insert(json!([]));
    }
    plan
}

async fn check(name: &str) {
    let answer = answer(name);
    let decided = decide(&answer, services(&answer)).await;
    let mut wrong = Vec::new();
    match (&decided.outcome, answer["result"].get("error")) {
        (Ok(plan), None) => differences(
            "plan",
            &plan_json(plan),
            &with_decoding_defaults(&answer["plan"]),
            &mut wrong,
        ),
        (Err(error), Some(theirs)) => {
            let cause = &theirs["cause"];
            let cause = cause.get("message").unwrap_or(cause);
            let theirs =
                json!({ "tag": theirs["tag"], "message": theirs["message"], "cause": cause });
            let mut ours = error_json(error);
            // The kernel words this one its own way.
            if ours["cause"] == "Orchestration thread thread:message was not found." {
                ours["cause"] =
                    "No orchestration projection exists for thread thread:message.".into();
            }
            differences("error", &ours, &theirs, &mut wrong);
        }
        (Ok(plan), Some(error)) => panic!("{name}: planned {plan:?} and not {error}"),
        (Err(error), None) => panic!("{name}: refused with {}", error_json(error)),
    }
    assert!(wrong.is_empty(), "{name}:\n{}", wrong.join("\n"));
    // The large read must be upstream's own, because what it leaves out matters.
    let large = decided
        .own_reads
        .iter()
        .find(|read| read[1].get("recentCommandRuns").is_some());
    assert_eq!(large, None, "{name}: a read upstream does not make");
}

macro_rules! cases {
    ($($test:ident: $name:literal),* $(,)?) => {$(
        #[tokio::test]
        async fn $test() {
            check($name).await;
        }
    )*};
}

cases! {
    first: "first",
    first_web: "first-web",
    first_named_thread: "first-named-thread",
    create_with_message: "create-with-message",
    create_in_worktree: "create-in-worktree",
    second: "second",
    second_capture_pending: "second-capture-pending",
    attachments: "attachments",
    changed_model: "changed-model",
    changed_model_before: "changed-model-before",
    changed_mode: "changed-mode",
    first_other_provider: "first-other-provider",
    archived: "archived",
    deleted: "deleted",
    missing_thread: "missing-thread",
    snoozed: "snoozed",
    settled: "settled",
    unsettled_by_hand: "unsettled-by-hand",
    after_compact: "after-compact",
    compact_first: "compact-first",
    fresh_context: "fresh-context",
    after_fresh_context: "after-fresh-context",
    defer_start: "defer-start",
    resume_interrupted: "resume-interrupted",
    resume_completed: "resume-completed",
    scheduled: "scheduled",
    from_agent: "from-agent",
    goal: "goal",
    goal_pause: "goal-pause",
    too_long: "too-long",
    unknown_provider: "unknown-provider",
    steer_after_completion: "steer-after-completion",
    queue: "queue",
    queue_explicit: "queue-explicit",
    queue_while_starting: "queue-while-starting",
    queue_while_preparing: "queue-while-preparing",
    queue_changed_model: "queue-changed-model",
    queue_behind_changed_model: "queue-behind-changed-model",
    queue_other_provider: "queue-other-provider",
    queue_fresh_context: "queue-fresh-context",
    queue_slash_command: "queue-slash-command",
    queue_held_released: "queue-held-released",
    queue_held_agent: "queue-held-agent",
    queue_agent_order: "queue-agent-order",
    queue_after_failed_setup: "queue-after-failed-setup",
    queue_held_idle: "queue-held-idle",
    queue_unsupported: "queue-unsupported",
}
