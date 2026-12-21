//! Stand-ins for the store, the adapters and the live sessions, filled from
//! the records upstream had when it decided.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::Value;
use talia_kernel::testing::FakeReads;
use talia_kernel::{
    CommandHandler, Decide, DispatchError, ReadError, Reads, RecordFilter, ReleaseReason,
    SessionError, Sessions, TurnHold,
};
use talia_model::*;
use talia_provider::*;

/// [`FakeReads`] with the single questions the thread commands ask.
#[derive(Default)]
pub struct TestReads(pub FakeReads);

#[async_trait]
impl Reads for TestReads {
    async fn find_thread(&self, thread_id: &ThreadId) -> Result<Option<Thread>, ReadError> {
        self.0.find_thread(thread_id).await
    }

    async fn thread_records(
        &self,
        thread_id: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        self.0.thread_records(thread_id, fields, filter).await
    }

    async fn turn_item(
        &self,
        thread_id: &ThreadId,
        item_id: &TurnItemId,
    ) -> Result<Option<TurnItem>, ReadError> {
        self.0.turn_item(thread_id, item_id).await
    }

    async fn next_turn_item_ordinal(&self, thread_id: &ThreadId) -> Result<u64, ReadError> {
        let items = self.0.threads.get(thread_id).map(|r| r.turn_items.iter());
        let highest = items
            .into_iter()
            .flatten()
            .filter_map(|item| serde_json::to_value(item).ok()?["ordinal"].as_u64())
            .max();
        Ok(highest.map_or(0, |ordinal| ordinal + 1))
    }

    async fn has_provider_thread(
        &self,
        thread_id: &ThreadId,
        provider_thread_id: &ProviderThreadId,
    ) -> Result<bool, ReadError> {
        Ok(self.0.threads.get(thread_id).is_some_and(|records| {
            records
                .provider_threads
                .iter()
                .any(|thread| thread.id == *provider_thread_id)
        }))
    }

    async fn has_unsettled_capture(&self, _thread_id: &ThreadId) -> Result<bool, ReadError> {
        Ok(false)
    }

    async fn live_nested_threads(
        &self,
        _thread_id: &ThreadId,
    ) -> Result<Vec<(ThreadId, ThreadId)>, ReadError> {
        let mut nested: Vec<(ThreadId, ThreadId)> = self
            .0
            .threads
            .values()
            .filter(|records| records.thread.deleted_at.is_none())
            .filter_map(|records| {
                let lineage = serde_json::to_value(&records.thread.lineage).ok()?;
                let nested = lineage["relationshipToParent"] == "subagent"
                    || lineage["sideChat"] == Value::Bool(true);
                let parent = lineage["parentThreadId"].as_str()?;
                nested.then(|| {
                    (
                        records.thread.id.clone(),
                        talia_kernel::testing::id(parent),
                    )
                })
            })
            .collect();
        nested.sort();
        Ok(nested)
    }
}

pub struct Adapter {
    instance: ProviderInstanceId,
    driver: ProviderDriverKind,
    transition: SelectionTransition,
}

#[async_trait]
impl ProviderAdapter for Adapter {
    fn instance_id(&self) -> &ProviderInstanceId {
        &self.instance
    }
    fn driver(&self) -> &ProviderDriverKind {
        &self.driver
    }
    async fn capabilities(&self) -> Result<ProviderCapabilities, AdapterError> {
        unreachable!("the thread commands read the session's capabilities")
    }
    async fn plan_selection_transition(
        &self,
        _current: &ModelSelection,
        _target: &ModelSelection,
        _session: &ProviderCapabilities,
    ) -> Result<SelectionTransition, AdapterError> {
        Ok(self.transition.clone())
    }
    async fn open_session(&self, _input: OpenSession) -> Result<OpenAdapterSession, AdapterError> {
        unreachable!("the thread commands open no session")
    }
}

pub struct Adapters(HashMap<ProviderInstanceId, Arc<Adapter>>);

impl Adapters {
    /// The `providers` of an answer.
    pub fn from_answer(providers: &Value) -> Self {
        let adapters = providers
            .as_object()
            .into_iter()
            .flatten()
            .map(|(instance, provider)| {
                let instance: ProviderInstanceId = talia_kernel::testing::id(instance);
                let driver = provider["driver"].as_str().unwrap_or(&instance);
                let transition = &provider["selectionTransition"];
                let transition = match transition["type"].as_str() {
                    Some("restart_session") => SelectionTransition::RestartSession,
                    Some("create_with_handoff") => SelectionTransition::CreateWithHandoff,
                    Some("reject") => SelectionTransition::Reject {
                        reason: transition["reason"].as_str().unwrap_or_default().to_owned(),
                    },
                    _ => SelectionTransition::ApplyOnNextTurn,
                };
                let adapter = Adapter {
                    driver: talia_kernel::testing::id(driver),
                    instance: instance.clone(),
                    transition,
                };
                (instance, Arc::new(adapter))
            })
            .collect();
        Self(adapters)
    }
}

#[async_trait]
impl AdapterCatalog for Adapters {
    async fn get(&self, instance: &ProviderInstanceId) -> Option<Arc<dyn ProviderAdapter>> {
        let adapter = self.0.get(instance)?;
        Some(adapter.clone())
    }
    async fn list(&self) -> Vec<ProviderInstanceId> {
        self.0.keys().cloned().collect()
    }
}

/// A session whose agent is idle and takes a new model while it runs, like
/// upstream's stub.
struct Idle(ProviderSession);

#[async_trait]
impl SessionRuntime for Idle {
    fn instance_id(&self) -> &ProviderInstanceId {
        &self.0.provider_instance_id
    }
    fn driver(&self) -> &ProviderDriverKind {
        &self.0.driver
    }
    fn provider_session(&self) -> &ProviderSession {
        &self.0
    }
    fn features(&self) -> SessionFeatures {
        SessionFeatures {
            apply_model_selection: true,
            ..SessionFeatures::default()
        }
    }
    async fn ensure_thread(&self, _: EnsureThread) -> Result<ProviderThread, AdapterError> {
        unreachable!()
    }
    async fn resume_thread(&self, _: ResumeThread) -> Result<ProviderThread, AdapterError> {
        unreachable!()
    }
    async fn start_turn(&self, _: StartTurn) -> Result<(), AdapterError> {
        unreachable!()
    }
    async fn steer_turn(&self, _: SteerTurn) -> Result<(), AdapterError> {
        unreachable!()
    }
    async fn interrupt_turn(&self, _: InterruptTurn) -> Result<(), AdapterError> {
        unreachable!()
    }
    async fn respond_to_request(&self, _: RequestResponse) -> Result<(), AdapterError> {
        unreachable!()
    }
    async fn read_thread_snapshot(
        &self,
        _: &ProviderThread,
    ) -> Result<ThreadSnapshot, AdapterError> {
        unreachable!()
    }
    async fn rollback_thread(&self, _: RollbackThread) -> Result<ThreadSnapshot, AdapterError> {
        unreachable!()
    }
    async fn fork_thread(&self, _: ForkThread) -> Result<ProviderThread, AdapterError> {
        unreachable!()
    }
    async fn close(&self) {}
}

pub struct LiveSessions(pub HashMap<ProviderSessionId, ProviderSession>);

impl LiveSessions {
    pub fn from_threads<'a>(threads: impl Iterator<Item = &'a ThreadRecords>) -> Self {
        let mut stopped = HashSet::new();
        let mut live = HashMap::new();
        for session in threads.flat_map(|records| &records.provider_sessions) {
            let status = serde_json::to_value(session.status).unwrap_or_default();
            if status == "stopped" || status == "error" {
                stopped.insert(session.id.clone());
            } else {
                live.insert(session.id.clone(), session.clone());
            }
        }
        live.retain(|id, _| !stopped.contains(id));
        Self(live)
    }
}

#[async_trait]
impl Sessions for LiveSessions {
    async fn open(
        &self,
        _: OpenSession,
    ) -> Result<Arc<dyn SessionRuntime>, SessionError> {
        unreachable!()
    }
    async fn get(&self, id: &ProviderSessionId) -> Option<Arc<dyn SessionRuntime>> {
        let session = self.0.get(id)?.clone();
        Some(Arc::new(Idle(session)))
    }
    async fn release(
        &self,
        _: &ProviderSessionId,
        _: ReleaseReason,
        _: Option<String>,
    ) -> Result<(), SessionError> {
        unreachable!()
    }
    async fn detach(
        &self,
        _: &ProviderSessionId,
        _: &ThreadId,
        _: Option<String>,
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

/// Stands for the handlers of other crates and keeps what it was asked.
#[derive(Default)]
pub struct Recorder(pub Mutex<Vec<Value>>);

#[async_trait]
impl CommandHandler for Recorder {
    async fn decide(&self, _: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        if let Command::Client(client) = command
            && let Ok(mut asked) = self.0.lock()
        {
            asked.push(serde_json::to_value(client).unwrap_or_default());
        }
        Ok(())
    }
}
