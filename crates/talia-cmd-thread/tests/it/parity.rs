//! The comparison.

use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::Want;
use talia_cmd_fork::Handoffs;
use talia_cmd_message::MessageDispatch;
use talia_cmd_thread::{Services, ThreadCommands};
use talia_fold::MemoryOverlay;
use talia_kernel::testing::{CountingUuids, FakeReads, UpsertOverlay};
use talia_kernel::{
    CommandHandler, CommandTable, Decide, DispatchError, Env, KeyedLocks, Overlay, Plan, Reads,
    SettingsReader,
};
use talia_model::{ClientCommand, Command, InternalCommand, ThreadRecords, ThreadShell, Timestamp};
use talia_prims::ManualClock;

use crate::fakes::{Adapters, Cwd, Folders, LiveSessions, Recorder, Rows, Settings, TestReads};

/// Cases where upstream's plan also holds what another handler decided, and
/// which end of upstream's events is this crate's.
const NESTED: &[(&str, &str, End)] = &[
    ("create-with-message", "message.dispatch", End::First),
    ("settle-question", "runtime-request.respond", End::Last),
];

#[derive(Clone, Copy)]
enum End {
    First,
    Last,
}

fn records(value: &Value) -> ThreadRecords {
    let thread = serde_json::from_value(value["thread"].clone()).expect("a thread");
    let mut records = ThreadRecords::of(thread);
    macro_rules! lists {
        ($($field:ident = $key:literal),* $(,)?) => {
            $(if let Some(list) = value.get($key) {
                records.$field = serde_json::from_value(list.clone()).expect($key);
            })*
        };
    }
    lists!(
        runs = "runs",
        attempts = "attempts",
        nodes = "nodes",
        subagents = "subagents",
        provider_sessions = "providerSessions",
        provider_threads = "providerThreads",
        provider_turns = "providerTurns",
        runtime_requests = "runtimeRequests",
        messages = "messages",
        plans = "plans",
        turn_items = "turnItems",
        checkpoint_scopes = "checkpointScopes",
        checkpoints = "checkpoints",
        context_handoffs = "contextHandoffs",
        context_transfers = "contextTransfers",
    );
    records
}

/// Event ids are random upstream, and JavaScript has one kind of number.
fn normal(value: &mut Value) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(normal),
        Value::Object(fields) => {
            // Upstream leaves out what an import never set; the contract
            // type always writes these two, and both read back the same.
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

fn events_of(plan: &Plan) -> Vec<Value> {
    plan.events
        .iter()
        .map(|event| {
            let mut value = talia_contracts::stored::to_value(event).expect("an event");
            value["payload"] = event.body.payload_json().expect("a payload");
            value
        })
        .collect()
}

fn effects_of(plan: &Plan) -> Vec<Value> {
    plan.effects
        .iter()
        .map(|effect| {
            json!({
                "id": effect.id,
                "commandId": effect.command_id,
                "threadId": effect.thread_id,
                "request": talia_contracts::stored::to_value(&effect.request).expect("a request"),
            })
        })
        .collect()
}

fn cancelled_of(plan: &Plan) -> Value {
    plan.cancel_effects.as_ref().map_or(Value::Null, |cancel| {
        json!({
            "threadIds": cancel.thread_ids,
            "effectTypes": cancel.kinds,
            "reason": cancel.reason,
        })
    })
}

/// A session that did not exist gets a random id from each side.
fn new_sessions(value: &mut Value, before: &str) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(|item| new_sessions(item, before)),
        Value::Object(fields) => fields
            .values_mut()
            .for_each(|field| new_sessions(field, before)),
        Value::String(text)
            if text.starts_with("provider-session:") && !before.contains(text.as_str()) =>
        {
            *text = "provider-session:new".to_owned();
        }
        _ => {}
    }
}

/// The first place two values differ.
fn difference(path: &str, ours: &Value, theirs: &Value) -> Option<String> {
    match (ours, theirs) {
        (Value::Object(a), Value::Object(b)) => a.keys().chain(b.keys()).find_map(|key| {
            let path = format!("{path}.{key}");
            match (a.get(key), b.get(key)) {
                (Some(a), Some(b)) => difference(&path, a, b),
                (a, b) => Some(format!("{path}: ours {a:?}, upstream {b:?}")),
            }
        }),
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => a
            .iter()
            .zip(b)
            .enumerate()
            .find_map(|(i, (a, b))| difference(&format!("{path}[{i}]"), a, b)),
        _ if ours == theirs => None,
        _ => Some(format!("{path}: ours {ours}, upstream {theirs}")),
    }
}

struct Decided {
    result: Result<(), DispatchError>,
    plan: Plan,
    nested: Vec<Value>,
}

/// Decides the command of an answer on the records of that answer.
async fn decide(name: &str, answer: &Value, busy: bool) -> Decided {
    let now: Timestamp = serde_json::from_value(answer["now"].clone()).expect("a time");
    let env = Env {
        clock: Arc::new(ManualClock::at(now.epoch_millis())),
        uuids: Arc::new(CountingUuids::default()),
    };
    let threads = answer["before"]["threads"].as_object().expect("threads");
    let mut fake = FakeReads::default();
    for value in threads.values() {
        let records = records(value);
        fake.threads.insert(records.thread.id.clone(), records);
    }
    let mut sessions = LiveSessions::from_threads(fake.threads.values());
    sessions.busy = busy;
    let adapters = || Arc::new(Adapters::from_answer(&answer["providers"]));
    let settings = match answer.get("settings") {
        Some(settings) => {
            let settings = serde_json::from_value(settings.clone()).expect("settings");
            Want::ready(Arc::new(Settings(Arc::new(settings))) as Arc<dyn SettingsReader>)
        }
        None => Want::absent(),
    };
    // What upstream read of other threads, in the order it read it.
    let (mut members, mut rows) = (Vec::new(), Rows::default());
    for read in answer["reads"].as_array().into_iter().flatten() {
        let found = match read["method"].as_str() {
            Some("getShellSnapshot") => read["result"]["threads"].as_array().cloned(),
            _ => Some(vec![read["result"].clone()]),
        };
        for shell in found.unwrap_or_default() {
            let shell: ThreadShell = serde_json::from_value(shell).expect("a thread row");
            if read["method"] == "getShellSnapshot" {
                members.push(shell.id.clone());
            }
            rows.0.push(shell);
        }
    }
    let services = Services {
        settings,
        shells: Want::ready(Arc::new(rows)),
        adapters: Want::ready(adapters()),
        handoffs: Want::ready(Arc::new(Handoffs {
            adapters: Want::ready(adapters()),
        })),
        sessions: Want::ready(Arc::new(sessions)),
        compactions: Want::absent(),
    };
    // Only the server sends these.
    let internal = [
        "thread.workspace.move",
        "thread.guest-share.open",
        "thread.guest-share.redeem",
        "thread.guest-message.submit",
    ];
    let command = if internal
        .iter()
        .any(|kind| answer["command"]["type"] == *kind)
    {
        let command: InternalCommand =
            serde_json::from_value(answer["command"].clone()).expect("a command");
        Command::from(command)
    } else {
        let command: ClientCommand =
            serde_json::from_value(answer["command"].clone()).expect("a command");
        Command::from(command)
    };

    let nested = NESTED.iter().find(|(case, ..)| *case == name);
    let recorder = Arc::new(Recorder::default());
    let mut table = CommandTable::default();
    if let Some((_, kind, _)) = nested {
        table.insert(kind, recorder.clone());
    }

    // A continuation is a message, decided by the handler that decides it for
    // real, on records that see the move.
    let continues = name.starts_with("continue-");
    if continues {
        let sessions = LiveSessions::from_threads(fake.threads.values());
        let message = talia_cmd_message::Services {
            adapters: Want::ready(adapters()),
            policy: Want::ready(Arc::new(Cwd)),
            sessions: Want::ready(Arc::new(sessions)),
            queue: Want::absent(),
            holds: Want::absent(),
            settings: Want::absent(),
            handoffs: Want::ready(Arc::new(Handoffs {
                adapters: Want::ready(adapters()),
            })),
            delegation: Want::absent(),
        };
        table.insert("message.dispatch", Arc::new(MessageDispatch::new(message)));
    }

    // The answers keep no outbox: this case is the one with a capture left in it.
    let saving = name == "move-saving";
    let reads: Arc<dyn Reads> = Arc::new(TestReads(fake, saving, members));
    let overlay: Arc<dyn Overlay> = if continues {
        Arc::new(MemoryOverlay)
    } else {
        Arc::new(UpsertOverlay)
    };
    let lock = KeyedLocks::default()
        .thread(command.thread_id().clone())
        .await;
    let mut cx = Decide::new(&lock, &env, &reads, &overlay, &table);
    cx.cascade = talia_engine::cascade(&command, reads.as_ref())
        .await
        .expect("the fakes answer");
    let result = ThreadCommands::new(services)
        .with_projects(Want::ready(Arc::new(Folders)))
        .decide(&mut cx, &command)
        .await;
    let plan = std::mem::take(&mut cx.plan);
    let nested = recorder.0.lock().expect("the lock").clone();
    Decided {
        result,
        plan,
        nested,
    }
}

async fn check(name: &str, answer: &Value) -> Option<String> {
    let Decided {
        result: decided,
        plan,
        nested: asked,
    } = decide(name, answer, false).await;
    let nested = NESTED.iter().find(|(case, ..)| *case == name);

    if let Some(error) = answer["result"].get("error") {
        let Err(ours) = decided else {
            return Some(format!("upstream refused: {error}"));
        };
        return refusal(&ours, error);
    }
    if let Err(error) = decided {
        return Some(format!("refused: {error:?}"));
    }

    let empty = json!({ "events": [], "effects": [] });
    let theirs = Some(&answer["plan"])
        .filter(|plan| !plan.is_null())
        .unwrap_or(&empty);
    let mut ours = json!({ "events": events_of(&plan), "effects": effects_of(&plan) });
    let mut theirs = json!({
        "events": theirs["events"],
        "effects": theirs["effects"],
        "cancel": theirs.get("cancelUnsettledEffects"),
    });
    ours["cancel"] = cancelled_of(&plan);
    if let Some((_, kind, end)) = nested {
        if asked.len() != 1 || asked[0]["type"] != *kind {
            return Some(format!("expected one nested {kind}: {asked:?}"));
        }
        let all = theirs["events"].as_array().cloned().unwrap_or_default();
        let count = plan.events.len().min(all.len());
        theirs["events"] = match end {
            End::First => json!(all[..count]),
            End::Last => json!(all[all.len() - count..]),
        };
        // The effects of such a case are the nested handler's.
        ours.as_object_mut().expect("an object").remove("effects");
        theirs.as_object_mut().expect("an object").remove("effects");
    }
    let before = answer["before"].to_string();
    for side in [&mut ours, &mut theirs] {
        normal(side);
        new_sessions(side, &before);
    }
    difference("plan", &ours, &theirs)
}

fn refusal(ours: &DispatchError, theirs: &Value) -> Option<String> {
    let text = format!("{ours:?}");
    let cause = theirs["cause"]
        .as_str()
        .or_else(|| theirs["cause"]["message"].as_str());
    let tag = theirs["tag"].as_str().unwrap_or_default();
    let tagged = match ours {
        DispatchError::Dispatch { .. } => tag == "OrchestratorDispatchError",
        DispatchError::Projection { .. } => tag == "OrchestratorProjectionError",
        DispatchError::ThreadExists { .. } => tag == "OrchestratorThreadAlreadyExistsError",
        DispatchError::Adapter { .. } => tag == "OrchestratorProviderAdapterError",
        DispatchError::SelectionBusy { .. } => tag == "OrchestratorProviderSelectionBusyError",
        _ => false,
    };
    let said = match ours {
        DispatchError::Dispatch { .. } => cause.is_none_or(|cause| {
            let quoted = format!("{cause:?}");
            text.contains(&quoted[1..quoted.len() - 1])
        }),
        _ => true,
    };
    (!tagged || !said).then(|| format!("ours {text}, upstream {theirs}"))
}

fn answer(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/expected")
        .join(format!("{name}.json"));
    let text = std::fs::read_to_string(path).expect("an answer");
    serde_json::from_str(&text).expect("JSON")
}

/// Upstream's stub agent is never busy, so these have no recorded answer.
#[tokio::test]
async fn a_change_that_would_end_background_work_is_refused() {
    for name in [
        "model-restart",
        "runtime-mode-finished",
        "worktree-ran",
        "move-finished",
        // `provider.switch`, which hands the conversation to another provider.
        "switch-finished",
    ] {
        let decided = decide(name, &answer(name), true).await;
        let said = format!("{:?}", decided.result);
        assert!(
            said.contains("still running background agents or commands"),
            "{name}: {said}"
        );
    }
    // Archiving ends the sessions whatever they are doing.
    let decided = decide("archive-finished", &answer("archive-finished"), true).await;
    assert!(decided.result.is_ok(), "{:?}", decided.result);
}

#[tokio::test]
async fn decides_as_upstream_does() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/expected");
    let mut files: Vec<_> = std::fs::read_dir(folder)
        .expect("the answers")
        .map(|entry| entry.expect("a file").path())
        .collect();
    files.sort();
    assert!(files.len() > 100, "regenerate.sh writes the answers");

    let mut wrong = Vec::new();
    for path in files {
        let name = path
            .file_stem()
            .expect("a name")
            .to_string_lossy()
            .into_owned();
        let text = std::fs::read_to_string(&path).expect("an answer");
        let answer: Value = serde_json::from_str(&text).expect("JSON");
        if let Some(why) = check(&name, &answer).await {
            wrong.push(format!("{name}: {why}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} differ:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[tokio::test]
async fn no_provider_is_switched_while_the_thread_rewinds() {
    use std::error::Error as _;
    // The switch upstream allows of a finished thread, once it rewinds.
    let answer = include_str!("../expected/switch-finished.json");
    let mut answer: Value = serde_json::from_str(answer).unwrap();
    let thread = &mut answer["before"]["threads"]["thread:example"]["thread"];
    thread["rollbackRequestId"] = json!("command:rewind");
    let decided = decide("switch-finished", &answer, false).await;
    let refusal = decided.result.unwrap_err();
    assert_eq!(
        refusal.source().unwrap().to_string(),
        "Wait for the thread to finish rewinding before changing providers."
    );
    // A rewind that is over stays on the thread's record and is in nobody's way.
    let thread = &mut answer["before"]["threads"]["thread:example"]["thread"];
    thread["rollbackRequestId"] = json!("command:rewind-that-is-over");
    let decided = decide("switch-finished", &answer, false).await;
    assert!(decided.result.is_ok());
}
