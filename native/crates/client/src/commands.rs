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

/// Sends a message. A turn that runs takes it as a word in between (upstream's `steer`, the web
/// app's default); otherwise it starts one.
#[must_use]
pub fn message(command: &str, thread: &str, text: &str, running: bool) -> Value {
    json!({
        "type": "message.dispatch",
        "commandId": command,
        "createdBy": "user",
        "creationSource": "web",
        "threadId": thread,
        // One id is enough: a command that is sent again must not make a second message.
        "messageId": command,
        "text": text,
        "attachments": [],
        "deliveryIntent": if running { "steer" } else { "auto" },
        "dispatchMode": {"type": "start_immediately"},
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
pub fn answer(command: &str, thread: &str, request: &str, answers: Map<String, Value>) -> Value {
    let mut value = respond(command, thread, request);
    value["answers"] = answers.into();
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

#[cfg(test)]
mod tests {
    use talia_contracts_rpc::OrchestrationV2Command as Command;

    use super::*;

    #[test]
    fn the_contract_reads_every_command() {
        let id = id("command", [7; 16]);
        let sent = message(&id, "thread", "Hello", true);
        let read: Command = serde_json::from_value(sent).unwrap();
        let Command::MessageDispatch(read) = read else {
            panic!("{read:?}");
        };
        assert_eq!(read.text, "Hello");
        assert!(read.delivery_intent.is_some());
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
            serde_json::from_value(answer(&id, "thread", "request", answers)).unwrap();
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
