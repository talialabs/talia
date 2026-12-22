use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Need, Want};
use talia_kernel::testing::{FakeReads, FakeSession, FakeSink, env, id};
use talia_kernel::{Dispatcher, EventSink, NativeHistory, Reads, SignInGate};
use talia_model::{ProviderCapabilities, ProviderDriverKind, ProviderInstanceId, ThreadRecords};
use talia_provider::{
    AdapterCatalog, AdapterError, OpenAdapterSession, OpenSession, ProviderAdapter,
    SelectionTransition, ThreadSnapshot,
};

use super::Native;

const AT: &str = "2026-01-02T03:04:05.000Z";
const CAPABILITIES: &str =
    include_str!("../../../../../talia-sessions/tests/upstream/capabilities.json");

fn thread(origin: Option<&str>) -> Value {
    json!({
        "createdBy": "user",
        "creationSource": "web",
        "id": "thread-1",
        "projectId": "project-1",
        "title": "Continued",
        "providerInstanceId": "acp-one",
        "modelSelection": { "instanceId": "acp-one", "model": "default" },
        "runtimeMode": "full-access",
        "interactionMode": "default",
        "branch": null,
        "worktreePath": null,
        "activeProviderThreadId": "bound",
        "historyOrigin": origin,
        "lineage": {
            "parentThreadId": null,
            "relationshipToParent": null,
            "rootThreadId": "thread-1",
        },
        "forkedFrom": null,
        "createdAt": AT,
        "updatedAt": AT,
        "archivedAt": null,
        "deletedAt": null,
    })
}

fn bound() -> Value {
    json!({
        "id": "bound",
        "driver": "acp",
        "providerInstanceId": "acp-one",
        "providerSessionId": null,
        "appThreadId": "thread-1",
        "ownerNodeId": null,
        "nativeThreadRef": { "driver": "acp", "nativeId": "session-9", "strength": "strong" },
        "nativeConversationHeadRef": null,
        "status": "idle",
        "firstRunOrdinal": null,
        "lastRunOrdinal": null,
        "handoffIds": [],
        "forkedFrom": null,
        "createdAt": AT,
        "updatedAt": AT,
    })
}

fn message(name: &str, role: &str, text: &str) -> Value {
    json!({
        "createdBy": "user",
        "creationSource": "server",
        "id": name,
        "threadId": "thread-1",
        "runId": null,
        "nodeId": null,
        "role": role,
        "text": text,
        "attachments": [],
        "streaming": false,
        "createdAt": AT,
        "updatedAt": AT,
    })
}

fn records(origin: Option<&str>) -> ThreadRecords {
    let thread = serde_json::from_value(thread(origin)).expect("a thread");
    let mut records = ThreadRecords::of(thread);
    records.provider_threads = vec![serde_json::from_value(bound()).expect("a provider thread")];
    records
}

fn snapshot() -> ThreadSnapshot {
    let said = [
        message("m1", "user", "The password is heron."),
        message("m2", "assistant", "Keep it short."),
        message("m3", "assistant", "Kept."),
        message("m4", "system", "a rule"),
        message("m5", "assistant", "  \n"),
    ];
    ThreadSnapshot {
        provider_thread: serde_json::from_value(bound()).expect("a provider thread"),
        messages: said
            .into_iter()
            .map(|message| serde_json::from_value(message).expect("a message"))
            .collect(),
        reasoning_messages: vec![id("m2")],
        runtime_requests: Vec::new(),
        provider_payload: None,
    }
}

/// An agent whose one session replays [`snapshot`].
struct Agent {
    instance: ProviderInstanceId,
    driver: ProviderDriverKind,
    opened: Mutex<Vec<OpenSession>>,
    session: Mutex<Option<Arc<FakeSession>>>,
}

impl Agent {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            instance: id("acp-one"),
            driver: id("acp"),
            opened: Mutex::default(),
            session: Mutex::default(),
        })
    }

    fn opened(&self) -> Vec<OpenSession> {
        let opened = self.opened.lock().unwrap_or_else(PoisonError::into_inner);
        opened.clone()
    }
}

#[async_trait]
impl ProviderAdapter for Agent {
    fn instance_id(&self) -> &ProviderInstanceId {
        &self.instance
    }
    fn driver(&self) -> &ProviderDriverKind {
        &self.driver
    }
    async fn capabilities(&self) -> Result<ProviderCapabilities, AdapterError> {
        unreachable!("an import asks for no capabilities")
    }
    async fn plan_selection_transition(
        &self,
        _current: &talia_model::ModelSelection,
        _target: &talia_model::ModelSelection,
        _session: &ProviderCapabilities,
    ) -> Result<SelectionTransition, AdapterError> {
        unreachable!("an import switches no model")
    }
    async fn open_session(&self, input: OpenSession) -> Result<OpenAdapterSession, AdapterError> {
        let capabilities: Value = serde_json::from_str(CAPABILITIES).expect("capabilities");
        let session = serde_json::from_value(json!({
            "id": input.provider_session_id,
            "driver": "acp",
            "providerInstanceId": "acp-one",
            "status": "ready",
            "cwd": "/work",
            "model": "default",
            "capabilities": capabilities,
            "createdAt": AT,
            "updatedAt": AT,
            "lastError": null,
        }))
        .expect("a session");
        let provider_thread = serde_json::from_value(bound()).expect("a provider thread");
        let (runtime, _send, events) = FakeSession::new(session, provider_thread);
        let runtime = Arc::new(runtime.with_snapshot(snapshot()));
        let mut held = self.session.lock().unwrap_or_else(PoisonError::into_inner);
        *held = Some(Arc::clone(&runtime));
        let mut opened = self.opened.lock().unwrap_or_else(PoisonError::into_inner);
        opened.push(input);
        Ok(OpenAdapterSession { runtime, events })
    }
}

struct Catalog(Arc<Agent>);

#[async_trait]
impl AdapterCatalog for Catalog {
    async fn get(&self, instance: &ProviderInstanceId) -> Option<Arc<dyn ProviderAdapter>> {
        (instance == &self.0.instance).then(|| Arc::clone(&self.0) as _)
    }
    async fn list(&self) -> Vec<ProviderInstanceId> {
        vec![self.0.instance.clone()]
    }
}

fn native(records: ThreadRecords, sink: &FakeSink, agent: &Arc<Agent>) -> Native {
    let reads: Arc<dyn Reads> = Arc::new(FakeReads::with(records));
    let sink: Arc<dyn EventSink> = Arc::new(sink.clone());
    let adapters: Arc<dyn AdapterCatalog> = Arc::new(Catalog(Arc::clone(agent)));
    Native {
        env: Need::ready(Arc::new(env())),
        reads: Want::ready(reads),
        sink: Want::ready(sink),
        dispatcher: Want::<dyn Dispatcher>::absent(),
        adapters: Want::ready(adapters),
        sign_ins: Want::<dyn SignInGate>::absent(),
    }
}

#[tokio::test]
async fn a_bound_thread_takes_its_session_as_history() {
    let (sink, agent) = (FakeSink::default(), Agent::new());
    let native = native(records(None), &sink, &agent);
    let copied = native
        .import_native_history(&id("thread-1"), "/work")
        .await
        .expect("the history");
    assert_eq!(copied, 3);

    let opened = agent.opened();
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0].runtime_policy.cwd.as_deref(), Some("/work"));
    assert_eq!(
        opened[0].initial_native_thread_id.as_deref(),
        Some("session-9")
    );
    let session = agent.session.lock().unwrap_or_else(PoisonError::into_inner);
    let calls = session.as_ref().expect("a session").calls();
    assert!(matches!(calls[..], [talia_kernel::testing::Call::Close]));

    let events: Vec<Value> = sink
        .events()
        .iter()
        .map(|stored| serde_json::to_value(&stored.event).expect("an event"))
        .collect();
    let kinds: Vec<_> = events.iter().filter_map(|e| e["type"].as_str()).collect();
    assert_eq!(
        kinds,
        [
            "message.updated",
            "turn-item.updated",
            "turn-item.updated",
            "message.updated",
            "turn-item.updated",
            "thread.metadata-updated",
        ]
    );
    assert_eq!(events[2]["payload"]["type"], "reasoning");
    assert_eq!(events[2]["payload"]["ordinal"], 2);
    assert_eq!(events[3]["payload"]["id"], "thread-1:000002");
    let marker = &events[5];
    assert_eq!(marker["payload"]["historyOrigin"], "v1_import");
    assert_eq!(marker["providerInstanceId"], "acp-one");
}

#[tokio::test]
async fn a_thread_that_has_its_history_opens_nothing() {
    let (sink, agent) = (FakeSink::default(), Agent::new());
    let native = native(records(Some("v1_import")), &sink, &agent);
    let copied = native
        .import_native_history(&id("thread-1"), "/work")
        .await
        .expect("nothing to do");
    assert_eq!(copied, 0);
    assert!(agent.opened().is_empty());
    assert!(sink.events().is_empty());
}
