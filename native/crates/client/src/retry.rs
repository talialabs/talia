//! "Run failed · Retry": what the strip over the message field says, and the failed turn's message
//! sent again, as the web app does it (`onRetryFailedRun`).

use serde_json::Value;

use crate::commands::{self, Delivery};
use crate::thread::{Kind, RunStatus, ThreadView};

/// The turn a retry would run again.
#[derive(Clone, Debug, PartialEq)]
pub struct Failed {
    pub run: String,
    text: String,
    /// The message's pictures and files, as the server stores them.
    attachments: Vec<Value>,
    /// What else it carried, `null` without.
    context: Value,
}

/// The latest turn, if it failed and the message that began it is here.
#[must_use]
pub fn failed(thread: &ThreadView) -> Option<Failed> {
    let latest = thread
        .runs
        .iter()
        .rfind(|run| run.status != RunStatus::Held)?;
    if latest.status != RunStatus::Failed {
        return None;
    }
    let of_it = |item: &&std::sync::Arc<crate::thread::Item>| item.run.as_ref() == Some(&latest.id);
    thread
        .items
        .iter()
        .filter(of_it)
        .rev()
        .find_map(|item| match &item.kind {
            Kind::User {
                text,
                attachments,
                context,
                ..
            } => Some(Failed {
                run: latest.id.clone(),
                text: text.clone(),
                attachments: attachments.clone(),
                context: context.clone(),
            }),
            _ => None,
        })
}

/// What sends it again. `command` is a new id, `model` the selection the composer stands at, if
/// another than the thread's.
#[must_use]
pub fn payload(command: &str, thread: &str, failed: &Failed, model: Option<&Value>) -> Value {
    let mut value = commands::message(command, thread, &failed.text, Delivery::Auto);
    value["retryOfRunId"] = failed.run.clone().into();
    value["attachments"] = failed.attachments.clone().into();
    if !failed.context.is_null() {
        value["context"] = failed.context.clone();
    }
    if let Some(model) = model {
        value["modelSelection"] = model.clone();
    }
    value
}

/// What prepares the workspace of a run again. `command` is a new id.
#[must_use]
pub fn prepare_again(command: &str, thread: &str, run: &str) -> Value {
    serde_json::json!({
        "type": "prepared-run.retry",
        "commandId": command,
        "threadId": thread,
        "runId": run,
    })
}

/// The words of an error as one reads them: a provider's JSON gives up its message.
#[must_use]
pub fn readable(error: &str) -> String {
    let message = |text: &str| {
        let value: Value = serde_json::from_str(text).ok()?;
        let inner = if value["error"].is_object() {
            &value["error"]
        } else {
            &value
        };
        inner["message"].as_str().map(str::to_owned)
    };
    let trimmed = error.trim();
    if let Some(message) = message(trimmed) {
        return message;
    }
    // "529 {…}": the status stays in front of what the JSON says.
    let found = trimmed.find('{').zip(trimmed.rfind('}'));
    if let Some((start, end)) = found.filter(|(start, end)| start < end)
        && let Some(message) = message(&trimmed[start..=end])
    {
        let status = trimmed[..start]
            .split(|c: char| !c.is_ascii_digit())
            .find(|part| part.len() == 3);
        return match status {
            Some(status) => format!("API Error {status}: {message}"),
            None => message,
        };
    }
    trimmed.lines().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::thread::{Item, Older, RunTimes, Status};

    fn thread(status: RunStatus) -> ThreadView {
        let message = Item {
            id: "ask".into(),
            run: Some("run:1".into()),
            status: Status::Done,
            started: None,
            completed: None,
            kind: Kind::User {
                steer: None,
                text: "import the log".into(),
                attachments: vec![json!({"type": "image", "id": "a1"})],
                context: json!([{"type": "quote", "text": "line 4182"}]),
                retried: false,
                author: Default::default(),
                fresh: false,
                script: None,
            },
            message: None,
        };
        ThreadView {
            context: None,
            workflows: Arc::default(),
            subagents: Arc::default(),
            id: "t".into(),
            turns: Arc::default(),
            work: Arc::default(),
            origins: Arc::default(),
            stop: None,
            continuation: None,
            tasks: None,
            task_line: None,
            resume: Default::default(),
            stamps: Default::default(),
            items: vec![Arc::new(message)].into(),
            runs: vec![RunTimes {
                id: "run:1".into(),
                status,
                started: None,
                completed: None,
                stop_asked: false,
                limited: false,
                retry_preparation: false,
            }]
            .into(),
            older: Older::None,
            loaded: true,
            problem: None,
            queued: Arc::default(),
            rewind: Default::default(),
        }
    }

    #[test]
    fn a_failed_turn_is_sent_again_with_all_it_carried() {
        assert_eq!(failed(&thread(RunStatus::Completed)), None);
        let turn = failed(&thread(RunStatus::Failed)).expect("failed");
        let sent = payload("command:2", "t", &turn, None);
        assert_eq!(sent["type"], "message.dispatch");
        assert_eq!(sent["retryOfRunId"], "run:1");
        assert_eq!(sent["text"], "import the log");
        assert_eq!(sent["attachments"], json!([{"type": "image", "id": "a1"}]));
        assert_eq!(
            sent["context"],
            json!([{"type": "quote", "text": "line 4182"}])
        );
        assert_eq!(sent.get("modelSelection"), None);
    }

    #[test]
    fn an_error_is_read_out_of_a_providers_json() {
        assert_eq!(readable("The service is busy."), "The service is busy.");
        let json = r#"{"error":{"type":"overloaded_error","message":"Overloaded"}}"#;
        assert_eq!(readable(json), "Overloaded");
        assert_eq!(
            readable(&format!("API Error: 529 {json}")),
            "API Error 529: Overloaded"
        );
    }
}
