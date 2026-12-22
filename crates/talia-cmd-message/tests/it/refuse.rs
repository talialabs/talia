//! What is not built says so and plans nothing, and what a missing or an
//! answering service changes.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Registry, Want};
use talia_cmd_message::{CmdMessage, Services};
use talia_kernel::testing::id;
use talia_kernel::{
    CommandTable, Decide, DispatchError, Plan, QueueControl, ThreadGuard, WorkspaceHolds,
};
use talia_model::{Command, RunId, ThreadId};

use crate::run::{answer, decide, decide_with, error_json, services};

/// An answer's starting point with another command.
fn with(name: &str, change: Value) -> Value {
    let mut answer = answer(name);
    for (key, value) in change.as_object().unwrap() {
        answer["command"][key] = value.clone();
    }
    answer
}

async fn refusal(answer: &Value, services: Services) -> Value {
    match decide(answer, services).await.outcome {
        Ok(plan) => panic!("planned {plan:?}"),
        Err(error) => error_json(&error),
    }
}

async fn not_built(name: &str, change: Value, what: &str) {
    let answer = with(name, change);
    let error = refusal(&answer, services(&answer)).await;
    assert_eq!(error["tag"], "OrchestratorCommandRejectedError", "{what}");
    let sentence = format!("{what} is not available on this server yet");
    assert_eq!(error["cause"], sentence);
}

const RUN_1: &str = "run:thread:thread%3Amessage:ordinal:1";

#[tokio::test]
async fn a_started_conversation_stays_on_its_provider() {
    let mut answer = with(
        "second",
        json!({ "modelSelection": { "instanceId": "codex", "model": "gpt-5.5" } }),
    );
    answer["providers"] = self::answer("first-other-provider")["providers"].clone();
    let error = refusal(&answer, services(&answer)).await;
    assert_eq!(
        error["cause"],
        "Continuing a thread on another provider is not available on this server yet"
    );
}

/// The turn could stop for it, but the next one needs the conversation told
/// again.
#[tokio::test]
async fn a_running_turn_does_not_restart_on_another_provider() {
    let running = "run:thread:thread%3Amessage:ordinal:2";
    let restart = json!({ "type": "restart_active", "targetRunId": running });
    let other = json!({ "instanceId": "codex", "model": "gpt-5.5" });
    let mut answer = with(
        "restart",
        json!({ "dispatchMode": restart, "modelSelection": other }),
    );
    let codex = self::answer("first-other-provider")["providers"]["codex"].clone();
    answer["providers"]["codex"] = codex;
    let error = refusal(&answer, services(&answer)).await;
    assert_eq!(
        error["cause"],
        "Continuing a thread on another provider is not available on this server yet"
    );
}

/// A queue that the user stopped goes on with their next message, except with
/// one that answers a question.
#[tokio::test]
async fn an_answer_leaves_the_queue_held() {
    let answer = answer("queue-held-idle");
    let released = |plan: &Plan| {
        let runs = { plan.events.iter() }.filter(|event| event.body.kind() == "run.updated");
        let runs = runs.map(|event| event.body.payload_json().unwrap());
        runs.filter(|run| run["status"] == "queued" && run["queueHeld"] != json!(true))
            .count()
    };
    let sent = decide(&answer, services(&answer)).await.outcome.unwrap();
    assert_eq!(released(&sent), 1);
    let answered = decide_with(&answer, services(&answer), |cx| {
        cx.preserve_queue_hold = true;
    });
    let answered = answered.await.outcome.unwrap();
    assert_eq!(released(&answered), 0);
    let created = { answered.events.iter() }.find(|event| event.body.kind() == "run.created");
    let created = created.unwrap().body.payload_json().unwrap();
    assert_eq!(created.get("queueHeld"), None);
}

#[tokio::test]
async fn messages_of_other_features_are_refused() {
    let plan = json!({ "threadId": "thread:message", "planId": "plan:1" });
    let notification = json!({
        "source": { "kind": "system" },
        "outcome": "completed",
        "summary": "Done",
        "details": null,
    });
    let cases = [
        (
            json!({ "guestMessageId": "guest:1" }),
            "Sending a guest's message",
        ),
        (
            json!({ "notification": notification }),
            "Waking a thread with a result",
        ),
        (
            json!({ "restartContinuationOfRunId": RUN_1 }),
            "Continuing an interrupted run by itself",
        ),
        (
            json!({ "usageLimitContinuationOfRunId": RUN_1 }),
            "Continuing an interrupted run by itself",
        ),
        (json!({ "sourcePlanRef": plan }), "Implementing a plan"),
        (
            json!({ "outputSchema": {} }),
            "Asking for a result under a schema",
        ),
        (
            json!({ "idleCompaction": "beforeCacheExpires" }),
            "Compacting an idle thread by itself",
        ),
    ];
    for (change, what) in cases {
        not_built("second", change, what).await;
    }
}

#[tokio::test]
async fn without_agents_no_message_is_sent() {
    let answer = answer("first");
    let absent = Services {
        adapters: Want::absent(),
        ..services(&answer)
    };
    let error = refusal(&answer, absent).await;
    assert_eq!(
        error["cause"],
        "No orchestration provider adapter is registered for claudeAgent."
    );
}

struct Held;

impl WorkspaceHolds for Held {
    fn is_held(&self, _thread_id: &ThreadId) -> bool {
        true
    }
}

#[tokio::test]
async fn a_message_waits_for_the_worktree() {
    let answer = answer("second");
    let held = Services {
        holds: Want::ready(Arc::new(Held)),
        ..services(&answer)
    };
    let error = refusal(&answer, held).await;
    assert_eq!(
        error["cause"],
        "Thread thread:message is still preparing its worktree. Send the message once its worktree is set up."
    );
}

struct Rewinding(RunId);

#[async_trait]
impl QueueControl for Rewinding {
    async fn requeue_unread_steers(
        &self,
        _cx: &mut Decide<'_>,
        _command: &Command,
        _run_id: &RunId,
    ) -> Result<(), DispatchError> {
        panic!("no run ends here")
    }
    async fn start_next(&self, _lock: &ThreadGuard) -> Result<bool, DispatchError> {
        panic!("a decision starts no queued run")
    }
    fn start_after_rewind(&self, _thread_id: &ThreadId) -> Option<RunId> {
        Some(self.0.clone())
    }
}

/// The run that a rewind left waiting goes first, though nothing is active.
#[tokio::test]
async fn a_message_waits_behind_a_rewind() {
    let answer = answer("queue-held-idle");
    let waiting = id("run:thread:thread%3Amessage:ordinal:2");
    let rewinding = Services {
        queue: Want::ready(Arc::new(Rewinding(waiting))),
        ..services(&answer)
    };
    let plan = decide(&answer, rewinding).await.outcome.unwrap();
    assert!(
        plan.effects.is_empty(),
        "nothing starts: {:?}",
        plan.effects
    );
    let created = { plan.events.iter() }.find(|event| event.body.kind() == "run.created");
    let created = created.unwrap().body.payload_json().unwrap();
    assert_eq!(
        (&created["status"], &created["queuePosition"]),
        (&json!("queued"), &json!(2))
    );
}

#[test]
fn the_command_is_registered() {
    let mut app = Registry::new();
    app.add(&CmdMessage);
    let commands = app.slot::<CommandTable>();
    assert!(commands.get("message.dispatch").is_some());
}
