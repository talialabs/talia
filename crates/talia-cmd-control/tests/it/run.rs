//! Runs the handler on an answer's starting point, with its clock and its ids,
//! and compares what it plans with what upstream planned.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::Want;
use talia_cmd_control::{Control, Services};
use talia_contracts::stored;
use talia_fold::MemoryOverlay;
use talia_kernel::testing::FakeSession;
use talia_kernel::{
    CommandHandler, CommandTable, Decide, DispatchError, Env, KeyedLocks, Overlay, Plan, Reads,
    ReleaseReason, SessionError, Sessions, TurnHold,
};
use talia_model::*;
use talia_prims::{ManualClock, UuidSource};
use talia_provider::{AdapterEvents, OpenSession, SessionRuntime};

use crate::stored::{Stored, parse};

pub fn answer(name: &str) -> Value {
    let path = format!(
        "{}/tests/upstream/expected/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"));
    serde_json::from_str(&text).unwrap()
}

/// Hands out the ids upstream drew, in its order.
struct Drawn {
    events: Mutex<VecDeque<String>>,
    sessions: Mutex<VecDeque<String>>,
}

impl Drawn {
    fn by(answer: &Value) -> Self {
        let events = answer["plan"]["events"].as_array().cloned();
        let events = events.unwrap_or_default();
        let known = answer["before"].to_string();
        let new_sessions = events.iter().filter_map(|event| {
            let session = event["payload"]["providerSessionId"].as_str()?;
            let new = event["type"] == "provider-thread.updated" && !known.contains(session);
            session.rsplit(':').next().filter(|_| new)
        });
        let ids = events.iter().map(|event| {
            let id = event["id"].as_str().unwrap();
            id.strip_prefix("event:").unwrap().to_owned()
        });
        Self {
            sessions: Mutex::new(new_sessions.map(str::to_owned).collect()),
            events: Mutex::new(ids.collect()),
        }
    }
}

impl UuidSource for Drawn {
    fn v4(&self) -> String {
        let next = self.sessions.lock().unwrap().pop_front();
        next.unwrap_or_else(|| "one more than upstream drew".to_owned())
    }
    fn v7(&self) -> String {
        let next = self.events.lock().unwrap().pop_front();
        next.unwrap_or_else(|| "one more than upstream drew".to_owned())
    }
}

/// The sessions whose records the answer's threads hold are alive.
struct Alive(Vec<Arc<FakeSession>>);

#[async_trait]
impl Sessions for Alive {
    async fn open(&self, _input: OpenSession) -> Result<Arc<dyn SessionRuntime>, SessionError> {
        panic!("a decision opens no session")
    }
    async fn get(&self, id: &ProviderSessionId) -> Option<Arc<dyn SessionRuntime>> {
        let found = self.0.iter().find(|s| s.provider_session().id == *id);
        found.map(|session| session.clone() as Arc<dyn SessionRuntime>)
    }
    async fn release(
        &self,
        _id: &ProviderSessionId,
        _reason: ReleaseReason,
        _detail: Option<String>,
    ) -> Result<(), SessionError> {
        panic!("a decision releases no session")
    }
    async fn detach(
        &self,
        _id: &ProviderSessionId,
        _thread_id: &ThreadId,
        _detail: Option<String>,
    ) -> Result<(), SessionError> {
        panic!("a decision detaches no session")
    }
    async fn hold_for_turn(
        &self,
        _id: &ProviderSessionId,
        _provider_thread_id: &ProviderThreadId,
        _run_ordinal: u64,
    ) -> TurnHold {
        TurnHold(None)
    }
    async fn turn_events(
        &self,
        _id: &ProviderSessionId,
        _provider_thread_ids: &[ProviderThreadId],
    ) -> Result<AdapterEvents, SessionError> {
        panic!("a decision follows no turn")
    }
    async fn shutdown(&self) {}
}

pub fn services(answer: &Value) -> Services {
    let threads = answer["before"]["threads"].as_object().unwrap().values();
    let mut sessions = Vec::new();
    for thread in threads {
        for session in thread["providerSessions"].as_array().unwrap() {
            let provider_thread = parse(&thread["providerThreads"][0]);
            let (session, _events, _receive) = FakeSession::new(parse(session), provider_thread);
            sessions.push(Arc::new(session));
        }
    }
    Services {
        sessions: Want::ready(Arc::new(Alive(sessions))),
        delegation: Want::absent(),
        settings: Want::absent(),
    }
}

pub struct Decided {
    pub outcome: Result<Plan, DispatchError>,
    /// Reads that upstream did not make.
    pub own_reads: Vec<Value>,
}

pub fn command_of(answer: &Value) -> Command {
    let sent = answer["command"].clone();
    match serde_json::from_value::<ClientCommand>(sent.clone()) {
        Ok(command) => Command::from(command),
        // The server's own commands are no client's.
        Err(client) => serde_json::from_value::<InternalCommand>(sent)
            .map(Command::from)
            .unwrap_or_else(|internal| panic!("{client}; {internal}")),
    }
}

/// Decides `command` where upstream decided the answer's.
pub async fn decide_command(
    answer: &Value,
    command: Command,
    stored: Stored,
    set_up: impl FnOnce(&mut Decide<'_>),
) -> Decided {
    let message = crate::message::handler(answer);
    decide_sending(answer, command, stored, set_up, message).await
}

/// The same, with another handler for the message an answer may send.
pub async fn decide_sending(
    answer: &Value,
    command: Command,
    stored: Stored,
    set_up: impl FnOnce(&mut Decide<'_>),
    message: Arc<dyn CommandHandler>,
) -> Decided {
    let services = services(answer);
    decide_with(answer, command, stored, set_up, message, services).await
}

/// The same, with other services than the recording's sessions alone.
pub async fn decide_with(
    answer: &Value,
    command: Command,
    stored: Stored,
    set_up: impl FnOnce(&mut Decide<'_>),
    message: Arc<dyn CommandHandler>,
    services: Services,
) -> Decided {
    let now: Timestamp = serde_json::from_value(answer["now"].clone()).unwrap();
    let env = Env {
        clock: Arc::new(ManualClock::at(now.epoch_millis())),
        uuids: Arc::new(Drawn::by(answer)),
    };
    let stored = Arc::new(stored);
    let reads: Arc<dyn Reads> = stored.clone();
    let overlay: Arc<dyn Overlay> = Arc::new(MemoryOverlay);
    // An answer sent as a message is decided by that command's own handler.
    let mut commands = CommandTable::default();
    commands.insert("message.dispatch", message);
    let locks = KeyedLocks::default();
    let lock = locks.thread(command.thread_id().clone()).await;
    let mut cx = Decide::new(&lock, &env, &reads, &overlay, &commands);
    set_up(&mut cx);
    let result = Control::new(services).decide(&mut cx, &command).await;
    let own_reads = stored.own.lock().unwrap().clone();
    Decided {
        outcome: result.map(|()| cx.plan),
        own_reads,
    }
}

pub async fn decide(answer: &Value) -> Decided {
    let limit = answer.get("limit").map(|limit| {
        (
            parse(&limit["runtimeMode"]),
            parse(&limit["interactionMode"]),
        )
    });
    let stored = Stored::new(answer);
    decide_command(answer, command_of(answer), stored, |cx| {
        cx.mode_limit = limit
    })
    .await
}

pub fn plan_json(plan: &Plan) -> Value {
    let effects: Vec<Value> = { plan.effects.iter() }
        .map(|effect| {
            json!({
                "id": effect.id,
                "commandId": effect.command_id,
                "threadId": effect.thread_id,
                "request": effect.request,
            })
        })
        .collect();
    let mut out = json!({
        "events": stored::to_value(&plan.events).unwrap(),
        "effects": effects,
    });
    if let Some(cancel) = &plan.cancel_effects {
        assert!(cancel.thread_ids.is_empty());
        out["cancelUnsettledEffects"] = json!({
            "effectTypes": cancel.kinds,
            "reason": cancel.reason,
        });
    }
    out
}

/// An error as `upstream-decide` describes one.
fn error_json(error: &DispatchError) -> Value {
    let (tag, cause) = match error {
        DispatchError::Dispatch { cause, .. } => ("OrchestratorDispatchError", cause.as_ref()),
        DispatchError::Rejected { cause, .. } => {
            ("OrchestratorCommandRejectedError", cause.as_ref())
        }
        DispatchError::Projection { cause, .. } => ("OrchestratorProjectionError", cause.as_ref()),
        DispatchError::ThreadMoved { .. } => ("OrchestratorThreadMovedError", None),
        DispatchError::AboveModeLimit { .. } => ("OrchestratorThreadAboveModeLimitError", None),
        other => panic!("{other:?}"),
    };
    let mut out = json!({ "tag": tag, "message": error.to_string() });
    if let Some(cause) = cause {
        out["cause"] = json!(cause.to_string());
    }
    out
}

/// Decides the case and checks it is what upstream did: the same events and
/// effects in the same order, or the same refusal.
pub async fn matches_upstream(name: &str) {
    matches_upstream_composing(name, &[]).await;
}

/// The same, where upstream has a query of its own that is made here of reads of
/// the `composed` lists.
pub async fn matches_upstream_composing(name: &str, composed: &[&str]) {
    let answer = answer(name);
    let decided = decide(&answer).await;
    let expected = &answer["result"];
    match decided.outcome {
        Ok(plan) if expected["error"]["cause"] == "Command produced no domain events." => {
            assert_eq!(
                plan_json(&plan),
                json!({ "events": [], "effects": [] }),
                "{name}"
            );
        }
        Ok(plan) => {
            assert!(
                expected.get("ok").is_some(),
                "{name}: upstream refused: {expected}"
            );
            let mine = plan_json(&plan);
            // Nothing was committed: upstream took the command and changed nothing.
            let nothing = json!({ "events": [], "effects": [] });
            let theirs = match &answer["plan"] {
                Value::Null => &nothing,
                plan => plan,
            };
            let events = mine["events"].as_array().unwrap();
            let upstream = theirs["events"].as_array().unwrap();
            for (index, (mine, theirs)) in events.iter().zip(upstream).enumerate() {
                assert_eq!(mine, theirs, "{name}: event {index}");
            }
            assert_eq!(&mine, theirs, "{name}");
        }
        // Upstream's store refuses a command that changes nothing; ours is
        // the engine's to refuse, so the decision is an empty plan.
        Err(error) if expected["error"]["cause"] == "Command produced no domain events." => {
            panic!("{name}: upstream changed nothing, but: {error:?}")
        }
        Err(error) => {
            assert!(
                expected.get("error").is_some(),
                "{name}: upstream accepted, but: {error:?}"
            );
            let mut upstream = expected["error"].clone();
            { upstream.as_object_mut().unwrap() }.remove("fields");
            // A cause that is an error of its own reads as its message.
            if let Some(message) = upstream["cause"].get("message") {
                upstream["cause"] = message.clone();
            }
            assert_eq!(error_json(&error), upstream, "{name}");
        }
    }
    let mut own = decided.own_reads;
    own.retain(|read| {
        let lists = read[0].as_array().unwrap();
        !(lists.iter()).all(|list| composed.iter().any(|name| list == name))
    });
    assert_eq!(own, Vec::<Value>::new(), "{name}: own reads");
}
