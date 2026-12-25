//! A failed run: the row of the conversation that says its error, and the failed turn's message
//! sent again, as the web app does it (`onRetryFailedRun`).

use std::sync::Arc;

use serde_json::Value;

use crate::commands::{self, Delivery};
use crate::thread::{Item, Kind, RunStatus, RunTimes, Status, ThreadView};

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

fn latest(thread: &ThreadView) -> Option<&RunTimes> {
    let mut runs = thread.runs.iter();
    runs.rfind(|run| run.status != RunStatus::Held)
}

/// The failed error row a run ended with (`latestRootProviderFailureItem`).
fn failure_of<'a>(thread: &'a ThreadView, run: &str) -> Option<&'a Arc<Item>> {
    let of_it = |item: &&Arc<Item>| {
        item.run.as_deref() == Some(run)
            && item.status == Status::Failed
            && matches!(item.kind, Kind::Error(_))
    };
    let errors = thread.items.iter().filter(of_it);
    errors.max_by_key(|item| item.completed)
}

/// The error row of the latest run, if that failed: where its Retry stands.
#[must_use]
pub fn latest_failure(thread: &ThreadView) -> Option<&Arc<Item>> {
    let latest = latest(thread).filter(|run| run.status == RunStatus::Failed)?;
    failure_of(thread, &latest.id)
}

/// The row `error` came from, if the conversation has it, so that nothing else says it: the
/// redesigned web app's `threadErrorSource` with its `threadErrorHasTimelineRow`. The words are
/// compared as they came. An error is the latest run's, or else that of the run that ended last;
/// the same words of an older turn do not count.
#[must_use]
pub fn source<'a>(thread: &'a ThreadView, error: &str) -> Option<&'a Arc<Item>> {
    let says = |item: &&Arc<Item>| matches!(&item.kind, Kind::Error(it) if it.detail == error);
    latest_failure(thread).filter(says).or_else(|| {
        let ended = thread
            .runs
            .iter()
            .rfind(|run| matches!(run.status, RunStatus::Completed | RunStatus::Failed))?;
        failure_of(thread, &ended.id).filter(says)
    })
}

/// The latest turn, if it failed and the message that began it is here.
#[must_use]
pub fn failed(thread: &ThreadView) -> Option<Failed> {
    let latest = latest(thread).filter(|run| run.status == RunStatus::Failed)?;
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
    use crate::thread::{Older, ThreadFold};

    fn thread(status: RunStatus) -> ThreadView {
        let message = Item {
            id: "ask".into(),
            run: Some("run:1".into()),
            status: Status::Done,
            ending: None,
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
                switch: None,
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
                ended: false,
            }]
            .into(),
            older: Older::None,
            loaded: true,
            behind: false,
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

    fn folded(case: &Value) -> ThreadView {
        let items = case["items"].as_array().expect("items");
        let visible: Vec<Value> = items
            .iter()
            .enumerate()
            .map(|(position, item)| {
                json!({"position": position, "visibility": "local", "sourceThreadId": "t",
                    "sourceItemId": item["id"], "item": item})
            })
            .collect();
        let snapshot = json!({"kind": "snapshot", "snapshotSequence": 1, "projection": {
            "runs": case["runs"], "turnItems": items, "visibleTurnItems": visible}});
        let mut fold = ThreadFold::new("t");
        fold.apply(serde_json::from_value(snapshot).expect("a snapshot"))
            .expect("applies");
        fold.view()
    }

    #[test]
    fn an_errors_row_is_the_one_the_redesigned_web_app_takes() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../tests/upstream/expected/thread_error.json"))
                .expect("expected");
        for case in &cases {
            let view = folded(case);
            let error = case["error"].as_str().expect("an error");
            let row = source(&view, error).map(|item| item.id.as_str());
            assert_eq!(row, case["row"].as_str(), "{}", case["name"]);
        }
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
