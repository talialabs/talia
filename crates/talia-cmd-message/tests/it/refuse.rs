//! What is not built says so and plans nothing, and what a missing or an
//! answering service changes.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{EnvironmentCapabilities, Registry, Want};
use talia_cmd_message::{CmdMessage, Services};
use talia_kernel::testing::id;
use talia_kernel::{CommandTable, DispatchError, QueueControl, ThreadGuard, WorkspaceHolds};
use talia_model::{RunId, ThreadId};

use crate::run::{answer, decide, error_json, services};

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

/// A server that cannot tell another agent about a conversation.
fn no_handoffs(answer: &Value) -> Services {
    Services {
        handoffs: Want::absent(),
        ..services(answer)
    }
}

#[tokio::test]
async fn a_started_conversation_stays_on_its_provider() {
    let mut answer = with(
        "second",
        json!({ "modelSelection": { "instanceId": "codex", "model": "gpt-5.5" } }),
    );
    answer["providers"] = self::answer("first-other-provider")["providers"].clone();
    let error = refusal(&answer, no_handoffs(&answer)).await;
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
    let error = refusal(&answer, no_handoffs(&answer)).await;
    assert_eq!(
        error["cause"],
        "Continuing a thread on another provider is not available on this server yet"
    );
}

#[tokio::test]
async fn messages_of_other_features_are_refused() {
    let plan = json!({ "threadId": "thread:message", "planId": "plan:1" });
    let cases = [(json!({ "sourcePlanRef": plan }), "Implementing a plan")];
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

/// Resume of the stopped run before it waits there too, shown as a notice.
#[tokio::test]
async fn a_resume_waits_behind_a_rewind() {
    let answer = with(
        "queue-held-idle",
        json!({
            "text": "Continue",
            "manualContinuationOfRunId": "run:thread:thread%3Amessage:ordinal:1",
            "dispatchMode": { "type": "start_immediately" },
        }),
    );
    let waiting = id("run:thread:thread%3Amessage:ordinal:2");
    let rewinding = Services {
        queue: Want::ready(Arc::new(Rewinding(waiting))),
        ..services(&answer)
    };
    let plan = decide(&answer, rewinding).await.outcome.unwrap();
    assert!(plan.effects.is_empty(), "{:?}", plan.effects);
    let payload = |kind: &str| {
        let event = { plan.events.iter() }.find(|event| event.body.kind() == kind);
        event.unwrap().body.payload_json().unwrap()
    };
    assert_eq!(payload("run.created")["status"], "queued");
    let message = payload("message.updated");
    assert_eq!(
        (&message["text"], &message["notification"]["summary"]),
        (&json!(""), &json!("Resumed thread"))
    );
}

#[test]
fn the_command_is_registered() {
    let mut app = Registry::new();
    app.add(&CmdMessage);
    let commands = app.slot::<CommandTable>();
    assert!(commands.get("message.dispatch").is_some());
}

#[test]
fn the_feature_announces_what_it_takes_and_decides() {
    let mut app = Registry::new();
    app.add(&CmdMessage);
    let announced = &app.slot::<EnvironmentCapabilities>().0;
    for name in [
        "freshContext",
        "inlineMessageContext",
        "serverResolvedCommandContext",
    ] {
        assert_eq!(announced.get(name), Some(&true.into()), "{name}");
    }
}

/// A newer client says which run its message retries, and reads that back to
/// show the message once. The pinned upstream drops the key, so everything else
/// is as it answers.
#[tokio::test]
async fn a_retry_is_recorded_on_the_message_and_its_card() {
    const FIRST: &str = "run:thread:thread%3Amessage:ordinal:1";
    for (name, cards) in [("second", 2), ("queue", 1), ("steer-explicit", 2)] {
        let plain = payloads(&answer(name)).await;
        let retried = with(name, json!({ "retryOfRunId": FIRST }));
        let mut retried = payloads(&retried).await;
        let mut marked = 0;
        for (kind, payload) in &mut retried {
            let of_the_user = payload["role"] == "user" || payload["type"] == "user_message";
            let removed = payload.as_object_mut().unwrap().remove("retryOfRunId");
            assert_eq!(removed.is_some(), of_the_user, "{name}: {kind}");
            if let Some(run) = removed {
                assert_eq!(run, FIRST, "{name}: {kind}");
                marked += 1;
            }
        }
        assert_eq!(marked, cards, "{name}");
        assert_eq!(retried, plain, "{name}");
    }
}

/// A client hides a message that tries a run again. One that names a run this
/// thread does not have would be hidden with nothing in its place.
#[tokio::test]
async fn a_retry_of_a_run_of_another_thread_is_a_plain_message() {
    let elsewhere = json!({ "retryOfRunId": "run:thread:thread%3Aother:ordinal:1" });
    for name in ["second", "queue", "steer-explicit"] {
        let plain = payloads(&answer(name)).await;
        let sent = payloads(&with(name, elsewhere.clone())).await;
        assert_eq!(sent, plain, "{name}");
    }
}

/// What a command would store.
async fn payloads(answer: &Value) -> Vec<(&'static str, Value)> {
    let plan = decide(answer, services(answer)).await.outcome.unwrap();
    let events = plan.events.iter();
    events
        .map(|event| (event.body.kind(), event.body.payload_json().unwrap()))
        .collect()
}
