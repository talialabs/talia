//! Every case of `tests/upstream/cases.mjs`, decided here.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use talia_app::Want;
use talia_cmd_fork::{Forks, Services};
use talia_contracts::{ServerSettings, stored as stored_form};
use talia_fold::MemoryOverlay;
use talia_kernel::{
    Cause, CommandHandler, CommandTable, Decide, DispatchError, Env, KeyedLocks, Overlay, Plan,
    ProjectFolders, Reads, SettingsReader,
};
use talia_model::*;
use talia_prims::{ManualClock, UuidSource};

use crate::stored::{Stored, parse};

/// Hands out the ids upstream drew, in its order.
struct Drawn {
    v7: Mutex<VecDeque<String>>,
    v4: Mutex<VecDeque<String>>,
}

impl Drawn {
    fn by(answer: &Value) -> Self {
        let events = { answer["plan"]["events"].as_array() }
            .cloned()
            .unwrap_or_default();
        let id = |id: &Value| id.as_str().map(str::to_owned);
        let v7 = { events.iter() }.filter_map(|event| {
            let id = id(&event["id"])?;
            id.strip_prefix("event:").map(str::to_owned)
        });
        // The transfer is drawn before the group the source and its fork share.
        let transfers = events.iter().filter_map(|event| {
            let created = event["type"] == "context-transfer.created";
            let id = id(&event["payload"]["id"]).filter(|_| created)?;
            id.rsplit(':').next().map(str::to_owned)
        });
        let groups = events.iter().filter_map(|event| {
            let grouped = event["type"] == "thread.tags-updated";
            id(&event["payload"]["group"]["id"]).filter(|_| grouped)
        });
        Self {
            v7: Mutex::new(v7.collect()),
            v4: Mutex::new(transfers.chain(groups).collect()),
        }
    }

    fn next(ids: &Mutex<VecDeque<String>>) -> String {
        let next = ids.lock().unwrap().pop_front();
        next.unwrap_or_else(|| "one more than upstream drew".to_owned())
    }
}

impl UuidSource for Drawn {
    fn v4(&self) -> String {
        Self::next(&self.v4)
    }
    fn v7(&self) -> String {
        Self::next(&self.v7)
    }
}

struct Settings(Arc<ServerSettings>);

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        self.0.clone()
    }
}

/// The rows of the projects that upstream looked at.
struct Folders(Vec<Value>);

#[async_trait::async_trait]
impl ProjectFolders for Folders {
    async fn workspace_root(&self, project: &ProjectId) -> Result<Option<String>, Cause> {
        let mut rows = self.0.iter();
        let row = rows.find(|row| row["project_id"] == project.as_str());
        let row = row.filter(|row| row["deleted_at"].is_null());
        Ok(row.map(|row| row["workspace_root"].as_str().unwrap().to_owned()))
    }
}

fn command(wire: &Value) -> Command {
    match wire["type"].as_str() {
        Some("thread.project.adopt-folder") => Command::from(parse::<InternalCommand>(wire)),
        _ => Command::from(parse::<ClientCommand>(wire)),
    }
}

async fn decide(answer: &Value) -> Result<Plan, DispatchError> {
    let command = command(&answer["command"]);
    let now: Timestamp = parse(&answer["now"]);
    let env = Env {
        clock: Arc::new(ManualClock::at(now.epoch_millis())),
        uuids: Arc::new(Drawn::by(answer)),
    };
    let settings = match &answer["settings"] {
        Value::Null => json!({}),
        settings => settings.clone(),
    };
    let projects = answer["before"]["tables"]["projection_projects"].as_array();
    let projects = projects.cloned();
    let handler = Forks::new(Services {
        settings: Want::ready(Arc::new(Settings(Arc::new(parse(&settings))))),
        holds: Want::absent(),
        outbox: Want::absent(),
        folders: Want::ready(Arc::new(Folders(projects.unwrap_or_default()))),
    });
    let reads: Arc<dyn Reads> = Arc::new(Stored::new(answer));
    let overlay: Arc<dyn Overlay> = Arc::new(MemoryOverlay);
    let commands = CommandTable::default();
    let locks = KeyedLocks::default();
    let lock = locks.thread(command.thread_id().clone()).await;
    let mut cx = Decide::new(&lock, &env, &reads, &overlay, &commands);
    if let Some(limit) = answer.get("limit").filter(|limit| !limit.is_null()) {
        cx.mode_limit = Some((
            parse(&limit["runtimeMode"]),
            parse(&limit["interactionMode"]),
        ));
    }
    handler.decide(&mut cx, &command).await?;
    Ok(cx.plan)
}

fn plan_json(plan: &Plan) -> Value {
    let effects = plan.effects.iter().map(|effect| {
        json!({
            "id": effect.id,
            "commandId": effect.command_id,
            "threadId": effect.thread_id,
            "request": effect.request,
        })
    });
    json!({
        "events": stored_form::to_value(&plan.events).unwrap(),
        "effects": effects.collect::<Vec<Value>>(),
    })
}

fn error_json(error: &DispatchError) -> Value {
    let (tag, cause) = match error {
        DispatchError::Dispatch { cause, .. } => ("OrchestratorDispatchError", cause.as_ref()),
        DispatchError::Projection { cause, .. } => ("OrchestratorProjectionError", cause.as_ref()),
        DispatchError::ThreadExists { .. } => ("OrchestratorThreadAlreadyExistsError", None),
        DispatchError::AboveModeLimit { .. } => ("OrchestratorThreadAboveModeLimitError", None),
        other => panic!("{other:?}"),
    };
    let cause = cause.map(ToString::to_string);
    json!({ "tag": tag, "message": error.to_string(), "cause": cause })
}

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

/// All cases at once, so that a new recording needs no line here.
#[tokio::test]
async fn upstreams_decisions() {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/upstream/expected");
    let mut wrong = Vec::new();
    let mut count = 0;
    for file in std::fs::read_dir(folder).unwrap() {
        let answer = std::fs::read_to_string(file.unwrap().path()).unwrap();
        let answer: Value = serde_json::from_str(&answer).unwrap();
        let name = answer["name"].as_str().unwrap();
        count += 1;
        match (decide(&answer).await, answer["result"].get("error")) {
            (Ok(plan), None) => differences(name, &plan_json(&plan), &answer["plan"], &mut wrong),
            (Err(error), Some(theirs)) => {
                // An error without a sentence of its own shows its cause.
                let cause = &theirs["cause"];
                let cause = match cause.get("cause") {
                    Some(cause) => cause,
                    None => cause,
                };
                let theirs =
                    json!({ "tag": theirs["tag"], "message": theirs["message"], "cause": cause });
                differences(name, &error_json(&error), &theirs, &mut wrong);
            }
            (Ok(plan), Some(error)) => wrong.push(format!("{name}: {plan:?} and not {error}")),
            (Err(error), None) => wrong.push(format!("{name}: refused: {error:?}")),
        }
    }
    assert!(count > 0);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
