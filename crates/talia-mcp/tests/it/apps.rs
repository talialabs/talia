//! `mcpApps.*` and the notes apps leave, compared with upstream's
//! `McpAppRequests` and `McpAppModelContext` over the same stored events and
//! calls (`tests/upstream/TaliaMcpApps.test.ts`).

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Feature, Need, Registry, RpcError};
use talia_fold::Fold;
use talia_kernel::testing::FakeSession;
use talia_kernel::{EventSink, ReleaseReason, SessionError, Sessions, TurnHold, Write};
use talia_log::LogFeature;
use talia_model::{
    Event, ProviderDriverKind, ProviderSession, ProviderSessionId, ProviderThread,
    ProviderThreadId, ThreadId,
};
use talia_provider::{
    AdapterError, AdapterEvents, AppContextNotes, McpApps, OpenSession, SessionRuntime,
};
use talia_reads::ReadsFeature;
use talia_store::{Options, StateDir, Store};

use crate::support::World;

type Services = (Need<dyn EventSink>, Need<dyn AppContextNotes>);

struct Stack {
    store: Arc<Store>,
    live: Arc<Live>,
    services: Mutex<Option<Services>>,
}

impl Feature for Stack {
    fn name(&self) -> &'static str {
        "stack"
    }
    fn register(&self, app: &mut Registry) {
        app.provides::<Store>(Arc::clone(&self.store));
        LogFeature.register(app);
        ReadsFeature.register(app);
        Fold.register(app);
        talia_engine::EngineFeature.register(app);
        app.provides::<dyn Sessions>(Arc::clone(&self.live) as Arc<dyn Sessions>);
        *self.services.lock().unwrap() = Some((app.needs(), app.needs()));
    }
}

/// What the fake agent does for the step being run, and what it was asked.
#[derive(Default)]
struct Agent {
    tools: Vec<Value>,
    fail: Mutex<Option<String>>,
    asked: Mutex<Vec<Value>>,
}

impl Agent {
    // `AdapterError` is as large as the trait below makes it.
    #[allow(clippy::result_large_err)]
    fn answered<T>(&self, kind: &str, asked: Value, value: T) -> Result<T, AdapterError> {
        let mut entry = json!({ "kind": kind });
        for (key, value) in asked.as_object().unwrap() {
            entry[key] = value.clone();
        }
        self.asked.lock().unwrap().push(entry);
        let fail = self.fail.lock().unwrap().clone();
        let failing = match &fail {
            Some(fail) if kind == "call" => Some(fail.trim_start_matches("call-")),
            Some(fail) if !fail.starts_with("call-") => Some(fail.as_str()),
            _ => None,
        };
        let driver: ProviderDriverKind = serde_json::from_value(json!("codex")).unwrap();
        match failing {
            Some("stopped") => Err(AdapterError::SessionStopped { driver }),
            Some("protocol") => Err(AdapterError::Protocol {
                driver,
                detail: "It broke.".to_owned(),
                reason: None,
                payload: None,
                cause: None,
            }),
            _ => Ok(value),
        }
    }
}

#[async_trait]
impl McpApps for Agent {
    async fn list_tools(
        &self,
        thread: &ProviderThread,
        server: &str,
    ) -> Result<Vec<Value>, AdapterError> {
        let asked = json!({ "providerThread": thread.id, "server": server });
        self.answered("list", asked, self.tools.clone())
    }

    async fn call_tool(
        &self,
        thread: &ProviderThread,
        server: &str,
        tool: &str,
        arguments: Value,
    ) -> Result<Value, AdapterError> {
        let asked = json!({
            "providerThread": thread.id, "server": server, "tool": tool,
            "arguments": arguments,
        });
        let result = json!({ "content": [{ "type": "text", "text": "ok" }] });
        self.answered("call", asked, result)
    }

    async fn read_resource(
        &self,
        thread: &ProviderThread,
        server: &str,
        uri: &str,
    ) -> Result<Value, AdapterError> {
        let asked = json!({ "providerThread": thread.id, "server": server, "uri": uri });
        let result = json!({ "contents": [{ "uri": uri, "text": "data" }] });
        self.answered("read", asked, result)
    }
}

/// The live sessions: `ps-app` when the scenario opened it.
struct Live(Option<Arc<dyn SessionRuntime>>);

#[async_trait]
impl Sessions for Live {
    async fn open(&self, _input: OpenSession) -> Result<Arc<dyn SessionRuntime>, SessionError> {
        panic!("an app never starts a session");
    }
    async fn get(&self, id: &ProviderSessionId) -> Option<Arc<dyn SessionRuntime>> {
        self.0.clone().filter(|_| id.as_str() == "ps-app")
    }
    async fn release(
        &self,
        _id: &ProviderSessionId,
        _reason: ReleaseReason,
        _detail: Option<String>,
    ) -> Result<(), SessionError> {
        unreachable!()
    }
    async fn detach(
        &self,
        _id: &ProviderSessionId,
        _thread_id: &ThreadId,
        _detail: Option<String>,
    ) -> Result<(), SessionError> {
        unreachable!()
    }
    async fn hold_for_turn(&self, _: &ProviderSessionId, _: &ProviderThreadId, _: u64) -> TurnHold {
        unreachable!()
    }
    async fn turn_events(
        &self,
        _: &ProviderSessionId,
        _: &[ProviderThreadId],
    ) -> Result<AdapterEvents, SessionError> {
        unreachable!()
    }
    async fn shutdown(&self) {}
}

fn live(scenario: &Value, agent: &Arc<Agent>) -> Live {
    if scenario["open"] != true {
        return Live(None);
    }
    let thread = scenario["events"][1]["payload"].clone();
    let thread: ProviderThread = serde_json::from_value(thread).unwrap();
    // What a session says it can do plays no part here.
    let capabilities = include_str!("../../../talia-claude/data/capabilities.json");
    let capabilities: Value = serde_json::from_str(capabilities).unwrap();
    let session: ProviderSession = serde_json::from_value(json!({
        "id": "ps-app", "driver": "codex", "providerInstanceId": "codex", "status": "ready",
        "cwd": "/w", "model": "gpt-5.4",
        "capabilities": capabilities,
        "createdAt": "1970-01-01T00:00:00.000Z", "updatedAt": "1970-01-01T00:00:00.000Z",
        "lastError": null,
    }))
    .unwrap();
    let (session, _events, _) = FakeSession::new(session, thread);
    let session = match scenario["mcpApps"] == true {
        true => session.with_apps(Arc::clone(agent) as Arc<dyn McpApps>),
        false => session,
    };
    Live(Some(Arc::new(session)))
}

async fn played(scenario: &Value, tools: &[Value]) -> Vec<Value> {
    let agent = Arc::new(Agent {
        tools: tools.to_vec(),
        ..Agent::default()
    });
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(directory.path().join("environment-id"), "here\n").unwrap();
    let store = Store::open(Options::new(StateDir::new(directory.path())));
    let stack = Stack {
        store: Arc::new(store.await.unwrap()),
        live: Arc::new(live(scenario, &agent)),
        services: Mutex::default(),
    };
    let world = World::stored(directory.path(), &stack);
    world.clock.set_millis(0).await;
    let (sink, notes) = stack.services.lock().unwrap().take().unwrap();
    let apply = async |event: &Value| {
        let event: Event = serde_json::from_value(event.clone()).unwrap();
        let write = Write {
            events: vec![event],
            ..Write::default()
        };
        sink.get().write(write).await.unwrap();
    };
    for event in scenario["events"].as_array().unwrap() {
        apply(event).await;
    }
    let mut results = Vec::new();
    let mut now = 0;
    for step in scenario["steps"].as_array().unwrap() {
        now += 1000;
        world.clock.set_millis(now).await;
        if let Some(event) = step.get("event") {
            apply(event).await;
            continue;
        }
        if let Some(thread) = step["entries"].as_str() {
            let thread: ThreadId = serde_json::from_value(json!(thread)).unwrap();
            let entries = notes.get().for_provider(&thread).await;
            let entries = entries.into_iter().map(
                |note| json!({ "key": note.key, "text": note.text, "updatedAt": note.updated_at }),
            );
            results.push(json!({ "entries": entries.collect::<Vec<_>>() }));
            continue;
        }
        *agent.fail.lock().unwrap() = step["fail"].as_str().map(str::to_owned);
        agent.asked.lock().unwrap().clear();
        let method = format!("mcpApps.{}", step["call"].as_str().unwrap());
        let mut result = match world.rpc(&method, step["input"].clone()).await {
            Ok(value) => json!({ "ok": value }),
            Err(RpcError::Fail(error)) => json!({ "error": error }),
            Err(error) => panic!("{error:?}"),
        };
        result["asked"] = agent.asked.lock().unwrap().clone().into();
        results.push(result);
    }
    results
}

/// An entry of `forThread` as `forProvider` sends it.
fn as_sent(entry: &Value) -> Value {
    let id = entry["itemId"].as_str().unwrap();
    json!({ "key": format!("mcp_app_{id}"), "text": entry["text"], "updatedAt": entry["updatedAt"] })
}

#[tokio::test]
async fn apps_are_answered_as_upstream_answers_them() {
    let script: Value = serde_json::from_str(include_str!("../upstream/apps-scenarios.json"))
        .expect("the scenarios");
    let recorded = crate::support::fixture("wire/apps.json");
    let tools = script["tools"].as_array().unwrap();
    for scenario in script["scenarios"].as_array().unwrap() {
        let name = scenario["name"].as_str().unwrap();
        let ours = played(scenario, tools).await;
        let mut theirs = recorded[name].as_array().unwrap().clone();
        for result in &mut theirs {
            if let Some(entries) = result.get("entries").and_then(Value::as_array) {
                let sent: Vec<Value> = entries.iter().map(as_sent).collect();
                result["entries"] = sent.into();
            }
        }
        assert_eq!(ours.len(), theirs.len(), "{name}");
        for (step, (ours, theirs)) in ours.iter().zip(&theirs).enumerate() {
            assert_eq!(ours, theirs, "{name}: result {step}");
        }
    }
}
