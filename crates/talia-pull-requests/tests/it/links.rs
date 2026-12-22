//! Every case of `link-cases.mjs` decided here and by upstream.
//! `record.sh links` writes upstream's answers to `expected/links/`.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::Want;
use talia_kernel::testing::{CountingUuids, FakeReads, UpsertOverlay};
use talia_kernel::{
    Cause, CommandCommit, CommandHandler, CommandReceipt, CommandTable, Committed, Decide,
    DispatchError, Env, EventSink, EventStream, KeyedLocks, Overlay, ProjectFolders, Reads,
    RejectedCommand, SinkError, Subscription, Write, Written,
};
use talia_model::{
    ClientCommand, Command, CommandId, ProjectId, ThreadId, ThreadRecords, Timestamp,
};
use talia_prims::ManualClock;
use talia_pull_requests::PullRequestCommands;

/// The folder of the one project the cases have.
struct Folders;

#[async_trait]
impl ProjectFolders for Folders {
    async fn workspace_root(&self, project_id: &ProjectId) -> Result<Option<String>, Cause> {
        let known = project_id.as_str() == "project:example";
        Ok(known.then(|| "/workspace-of-the-project".to_owned()))
    }
}

/// A log that has moved on since sequence zero.
struct Log;

#[async_trait]
impl EventSink for Log {
    async fn commit_command(&self, _commit: CommandCommit) -> Result<Committed, SinkError> {
        unreachable!("a decision commits nothing")
    }
    async fn commit_rejected(
        &self,
        _rejected: RejectedCommand,
    ) -> Result<CommandReceipt, SinkError> {
        unreachable!("a decision commits nothing")
    }
    async fn write(&self, _write: Write) -> Result<Written, SinkError> {
        unreachable!("a decision writes nothing")
    }
    async fn receipt(&self, _command_id: &CommandId) -> Result<Option<CommandReceipt>, SinkError> {
        unreachable!("a decision reads no receipt")
    }
    async fn latest_sequence(&self, _thread_id: Option<&ThreadId>) -> Result<i64, SinkError> {
        Ok(500)
    }
    fn subscribe(&self, _subscription: Subscription) -> EventStream {
        Box::pin(futures_util::stream::empty())
    }
}

/// Event ids are random upstream, and JavaScript has one kind of number.
fn normal(value: &mut Value) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(normal),
        Value::Object(fields) => {
            // Upstream leaves out what an import never set; the contract type
            // always writes these two, and both read back the same.
            fields.retain(|key, value| match key.as_str() {
                "pendingBackgroundTasks" => value.as_array().is_none_or(|a| !a.is_empty()),
                "goal" => !value.is_null(),
                _ => true,
            });
            fields.values_mut().for_each(normal);
        }
        Value::Number(number) => {
            if let Some(float) = number.as_f64() {
                *value = json!(float);
            }
        }
        Value::String(text) if text.starts_with("event:") => *text = "event:-".to_owned(),
        _ => {}
    }
}

async fn check(answer: &Value) -> Result<(), String> {
    let now: Timestamp = serde_json::from_value(answer["now"].clone()).expect("a time");
    let env = Env {
        clock: Arc::new(ManualClock::at(now.epoch_millis())),
        uuids: Arc::new(CountingUuids::default()),
    };
    let mut fake = FakeReads::default();
    for value in answer["before"]["threads"]
        .as_object()
        .expect("threads")
        .values()
    {
        let thread = serde_json::from_value(value["thread"].clone()).expect("a thread");
        let records = ThreadRecords::of(thread);
        fake.threads.insert(records.thread.id.clone(), records);
    }
    let command: ClientCommand =
        serde_json::from_value(answer["command"].clone()).expect("a command");
    let command = Command::from(command);

    let table = CommandTable::default();
    let reads: Arc<dyn Reads> = Arc::new(fake);
    let overlay: Arc<dyn Overlay> = Arc::new(UpsertOverlay);
    let lock = KeyedLocks::default()
        .thread(command.thread_id().clone())
        .await;
    let mut cx = Decide::new(&lock, &env, &reads, &overlay, &table);
    let commands =
        PullRequestCommands::new(Want::ready(Arc::new(Folders)), Want::ready(Arc::new(Log)));
    let result = commands.decide(&mut cx, &command).await;

    let events: Vec<Value> = cx
        .plan
        .events
        .iter()
        .map(|event| {
            let mut value = talia_contracts::stored::to_value(event).expect("an event");
            value["payload"] = event.body.payload_json().expect("a payload");
            value
        })
        .collect();
    let mut ours = json!(events);

    if let Some(error) = answer["result"].get("error") {
        // A command that changes nothing is refused by the engine, not here.
        if error["cause"] == "Command produced no domain events." {
            assert!(result.is_ok() && ours == json!([]), "{result:?} {ours}");
            return Ok(());
        }
        let Err(DispatchError::Dispatch { cause, .. }) = &result else {
            return Err(format!("upstream refused: {error}, we did {result:?}"));
        };
        let ours = cause.as_ref().map(ToString::to_string).unwrap_or_default();
        return if error["cause"] == json!(ours) {
            Ok(())
        } else {
            Err(format!("refused with {ours:?}, upstream {error}"))
        };
    }
    result.map_err(|error| format!("refused: {error:?}"))?;
    let mut theirs = match answer["plan"]["events"] {
        Value::Null => json!([]),
        ref events => events.clone(),
    };
    normal(&mut ours);
    normal(&mut theirs);
    if ours == theirs {
        Ok(())
    } else {
        Err(format!("ours {ours}\n upstream {theirs}"))
    }
}

#[tokio::test]
async fn the_link_commands_decide_as_upstream_does() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upstream/expected/links");
    let mut paths: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    paths.sort();
    assert!(paths.len() > 30, "the recorded cases are missing");
    let mut failures = Vec::new();
    for path in paths {
        let answer: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        if let Err(why) = check(&answer).await {
            failures.push(format!(
                "{}: {why}",
                path.file_stem().unwrap().to_string_lossy()
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
