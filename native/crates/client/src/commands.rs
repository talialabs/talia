//! What the user can do to a thread, as commands of the contract. The tests read each of them with
//! the contract's own types.

use serde_json::{Map, Value, json};

use crate::requests::Decision;

/// Ids of new things, from random bytes the caller brings.
#[must_use]
pub fn id(kind: &str, random: [u8; 16]) -> String {
    let hex: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{kind}:{hex}")
}

/// Where a message goes: into the turn that runs (`Steer`, the web app's default), after it
/// (`Queue`), or nowhere in particular when none runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Auto,
    Steer,
    Queue,
}

/// Sends a message.
#[must_use]
pub fn message(command: &str, thread: &str, text: &str, delivery: Delivery) -> Value {
    let mut value = json!({
        "type": "message.dispatch",
        "commandId": command,
        "createdBy": "user",
        "creationSource": "web",
        "threadId": thread,
        // One id is enough: a command that is sent again must not make a second message.
        "messageId": command,
        "text": text,
        "attachments": [],
        "dispatchMode": {"type": "start_immediately"},
    });
    match delivery {
        Delivery::Auto => value["deliveryIntent"] = "auto".into(),
        Delivery::Steer => value["deliveryIntent"] = "steer".into(),
        Delivery::Queue => value["dispatchMode"] = json!({"type": "queue_after_active"}),
    }
    value
}

/// Goes on with a run that was stopped. The person writes nothing, and these words go in their
/// place, as from the web app (`MANUAL_CONTINUATION_FALLBACK_TEXT`).
#[must_use]
pub fn continuation(command: &str, thread: &str, run: &str, model: Value) -> Value {
    let words = "Continue where you left off.";
    let mut value = message(command, thread, words, Delivery::Auto);
    value["manualContinuationOfRunId"] = run.into();
    value["modelSelection"] = model;
    if let Some(value) = value.as_object_mut() {
        value.remove("deliveryIntent");
    }
    value
}

/// Lets the messages that are held in a thread's queue go.
#[must_use]
pub fn resume_queue(command: &str, thread: &str) -> Value {
    json!({"type": "queue.resume", "commandId": command, "threadId": thread})
}

/// Changes what the agent may do without asking.
#[must_use]
pub fn access(command: &str, thread: &str, mode: &str) -> Value {
    json!({
        "type": "thread.runtime-mode.set",
        "commandId": command,
        "threadId": thread,
        "runtimeMode": mode,
    })
}

/// Gives a thread another model of its account, or another effort. `selection` is
/// [`crate::catalog::selection`]'s.
#[must_use]
pub fn model(command: &str, thread: &str, selection: Value) -> Value {
    json!({
        "type": "thread.model-selection.set",
        "commandId": command,
        "threadId": thread,
        "modelSelection": selection,
    })
}

/// Records the branch a thread's folder now has checked out.
#[must_use]
pub fn branch(command: &str, thread: &str, branch: &str) -> Value {
    json!({
        "type": "thread.metadata.update",
        "commandId": command,
        "threadId": thread,
        "branch": branch,
    })
}

/// Records the branch of a thread's folder, and the worktree it works in; none is the project's
/// folder.
#[must_use]
pub fn workspace(command: &str, thread: &str, branch: &str, worktree: Option<&str>) -> Value {
    json!({
        "type": "thread.metadata.update",
        "commandId": command,
        "threadId": thread,
        "branch": branch,
        "worktreePath": worktree,
    })
}

/// Takes a queued message away.
#[must_use]
pub fn unqueue(command: &str, thread: &str, run: &str) -> Value {
    json!({"type": "queued-run.cancel", "commandId": command, "threadId": thread, "runId": run})
}

/// Puts a queued message into the turn that runs.
#[must_use]
pub fn steer_queued(command: &str, thread: &str, run: &str, into: &str) -> Value {
    json!({
        "type": "queued-message.promote-to-steer",
        "commandId": command,
        "threadId": thread,
        "queuedRunId": run,
        "targetRunId": into,
    })
}

/// Answers an approval, with a text for the agent if the request takes one.
#[must_use]
pub fn decide(
    command: &str,
    thread: &str,
    request: &str,
    decision: Decision,
    feedback: Option<&str>,
) -> Value {
    let mut value = respond(command, thread, request);
    value["decision"] = decision.wire().into();
    if let Some(feedback) = feedback {
        value["feedback"] = feedback.into();
    }
    value
}

/// Answers the questions of a request.
#[must_use]
pub fn answer(
    command: &str,
    thread: &str,
    request: &str,
    answers: Map<String, Value>,
    attached: Map<String, Value>,
) -> Value {
    let mut value = respond(command, thread, request);
    value["answers"] = answers.into();
    if !attached.is_empty() {
        value["attachmentsByQuestionId"] = attached.into();
    }
    value
}

fn respond(command: &str, thread: &str, request: &str) -> Value {
    json!({
        "type": "runtime-request.respond",
        "commandId": command,
        "threadId": thread,
        "requestId": request,
    })
}

/// Takes a question away without answering it.
#[must_use]
pub fn dismiss(command: &str, thread: &str, request: &str) -> Value {
    json!({
        "type": "thread.user-input.dismiss",
        "commandId": command,
        "threadId": thread,
        "requestId": request,
    })
}

/// Stops whatever runs in a thread.
#[must_use]
pub fn stop(command: &str, thread: &str) -> Value {
    json!({"type": "thread.stop", "commandId": command, "threadId": thread})
}

/// Stops one subagent of a run, and nothing else of its thread.
#[must_use]
pub fn stop_subagent(command: &str, thread: &str, run: &str, subagent: &str) -> Value {
    json!({
        "type": "subagent.stop",
        "commandId": command,
        "threadId": thread,
        "runId": run,
        "subagentId": subagent,
    })
}

#[cfg(test)]
mod tests {
    use talia_contracts_rpc::OrchestrationV2Command as Command;

    use super::*;

    #[test]
    fn the_contract_reads_every_command() {
        let id = id("command", [7; 16]);
        let sent = message(&id, "thread", "Hello", Delivery::Steer);
        let read: Command = serde_json::from_value(sent).unwrap();
        let Command::MessageDispatch(read) = read else {
            panic!("{read:?}");
        };
        assert_eq!(read.text, "Hello");
        assert!(read.delivery_intent.is_some());
        let others = [
            message(&id, "thread", "Later", Delivery::Queue),
            access(&id, "thread", "full-access"),
            unqueue(&id, "thread", "run"),
            stop_subagent(&id, "thread", "run", "subagent"),
            branch(&id, "thread", "main"),
            steer_queued(&id, "thread", "run", "now"),
            continuation(
                &id,
                "thread",
                "run",
                json!({"instanceId": "codex", "model": "m"}),
            ),
            resume_queue(&id, "thread"),
        ];
        for sent in others {
            serde_json::from_value::<Command>(sent).unwrap();
        }
        let read: Command = serde_json::from_value(stop(&id, "thread")).unwrap();
        assert!(matches!(read, Command::ThreadStop(_)), "{read:?}");
        let declined = decide(&id, "thread", "request", Decision::Decline, Some("No."));
        let read: Command = serde_json::from_value(declined).unwrap();
        let Command::RuntimeRequestRespond(read) = read else {
            panic!("{read:?}");
        };
        assert!(read.decision.is_some() && read.feedback.is_some());
        let answers = [("q".to_owned(), json!(["a"]))].into_iter().collect();
        let read: Command =
            serde_json::from_value(answer(&id, "thread", "request", answers, Map::new())).unwrap();
        assert!(
            matches!(read, Command::RuntimeRequestRespond(_)),
            "{read:?}"
        );
        let read: Command = serde_json::from_value(dismiss(&id, "thread", "request")).unwrap();
        assert!(
            matches!(read, Command::ThreadUserInputDismiss(_)),
            "{read:?}"
        );
    }
}
