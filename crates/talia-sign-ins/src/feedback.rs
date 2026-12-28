//! `provider.uploadFeedback`: `/feedback` in a Codex thread sends its logs to
//! OpenAI (`ws.ts`). The name of what was sent is the answer.

use std::error::Error;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::{Need, RpcError, RpcRequest};
use talia_kernel::{Reads, RecordFilter, Sessions};
use talia_model::{RecordField, ThreadId};

#[derive(Clone)]
pub struct Feedback {
    pub reads: Need<dyn Reads>,
    pub sessions: Need<dyn Sessions>,
}

/// As `Schema.Defect` writes an error: its name and its words.
fn defect(name: &str, error: &dyn Error) -> Value {
    json!({"name": name, "message": error.to_string()})
}

impl Feedback {
    pub async fn upload(self, request: RpcRequest) -> Result<Value, RpcError> {
        let thread = request.payload["threadId"].as_str().unwrap_or_default();
        let thread: ThreadId = thread
            .parse()
            .map_err(|_| RpcError::Die("The call names no thread.".to_owned()))?;
        let reason = request.payload["reason"].as_str().map(str::to_owned);
        let sent = self.send(&thread, reason).await;
        let id = sent.map_err(|cause| {
            RpcError::Fail(json!({
                "_tag": "ProviderUploadFeedbackError", "threadId": thread, "cause": cause,
            }))
        })?;
        Ok(json!({"feedbackId": id}))
    }

    async fn send(&self, id: &ThreadId, reason: Option<String>) -> Result<String, Value> {
        let (reads, sessions) = (Arc::clone(self.reads.get()), self.sessions.get());
        let fields = [RecordField::ProviderThreads];
        let records = reads.thread_records(id, &fields, RecordFilter::default());
        let records = records.await;
        let records = records.map_err(|error| defect("OrchestratorProjectionError", &error))?;
        let active = records.thread.active_provider_thread_id.as_ref();
        let mut threads = records.provider_threads.iter();
        let thread = threads.find(|thread| Some(&thread.id) == active);
        let thread = thread.or(records.provider_threads.last());
        let none = || json!("No provider session has run in this thread yet.");
        let thread = thread.ok_or_else(none)?;
        let session = thread.provider_session_id.as_ref().ok_or_else(none)?;
        let runtime = sessions.get(session).await.ok_or_else(|| {
            json!("The provider session is no longer running. Send a message first.")
        })?;
        let Some(sent) = runtime.upload_feedback(thread, reason).await else {
            return Err(json!(format!(
                "Provider '{}' does not support feedback uploads.",
                runtime.driver()
            )));
        };
        sent.map_err(|error| defect("ProviderAdapterProtocolError", &error))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use async_trait::async_trait;
    use talia_kernel::testing::{FakeSession, id};
    use talia_kernel::*;
    use talia_model::*;
    use talia_provider::{AdapterEvents, OpenSession, SessionRuntime};

    use super::*;

    const AT: &str = "1970-01-01T00:00:00.000Z";

    fn parsed<T: serde::de::DeserializeOwned>(value: Value) -> T {
        serde_json::from_value(value).unwrap()
    }

    /// A thread that was Codex's and then Claude's.
    struct Records(Option<&'static str>);

    fn conversation(name: &str, driver: &str) -> ProviderThread {
        parsed(json!({
            "id": name, "driver": driver, "providerInstanceId": driver,
            "providerSessionId": name, "appThreadId": "t1", "ownerNodeId": null,
            "nativeThreadRef": {"driver": driver, "nativeId": name, "strength": "strong"},
            "nativeConversationHeadRef": null, "status": "idle", "firstRunOrdinal": null,
            "lastRunOrdinal": null, "handoffIds": [], "forkedFrom": null,
            "createdAt": AT, "updatedAt": AT,
        }))
    }

    #[async_trait]
    impl Reads for Records {
        async fn find_thread(&self, _: &ThreadId) -> Result<Option<Thread>, ReadError> {
            unreachable!()
        }
        async fn thread_records(
            &self,
            _: &ThreadId,
            _: &[RecordField],
            _: RecordFilter,
        ) -> Result<ThreadRecords, ReadError> {
            let thread = parsed(json!({
                "createdBy": "user", "creationSource": "web", "id": "t1",
                "projectId": "project:1", "title": "A thread", "providerInstanceId": "codex",
                "modelSelection": {"instanceId": "codex", "model": "gpt-5.4"},
                "runtimeMode": "full-access", "interactionMode": "default", "branch": null,
                "worktreePath": null, "activeProviderThreadId": self.0,
                "lineage": {"parentThreadId": null, "relationshipToParent": null,
                    "rootThreadId": "t1"},
                "forkedFrom": null, "createdAt": AT, "updatedAt": AT, "archivedAt": null,
                "settledOverride": null, "settledAt": null, "lastVisitedAt": null,
                "deletedAt": null,
            }));
            let mut records = ThreadRecords::of(thread);
            records.provider_threads = vec![
                conversation("codex", "codex"),
                conversation("claude", "claudeAgent"),
            ];
            Ok(records)
        }
        async fn turn_item(
            &self,
            _: &ThreadId,
            _: &TurnItemId,
        ) -> Result<Option<TurnItem>, ReadError> {
            unreachable!()
        }
        async fn threads_to_recover(&self) -> Result<Vec<ThreadId>, ReadError> {
            unreachable!()
        }
        async fn recovery_records(&self, _: &ThreadId) -> Result<ThreadRecords, ReadError> {
            unreachable!()
        }
    }

    struct Live(BTreeMap<&'static str, Arc<FakeSession>>);

    #[async_trait]
    impl Sessions for Live {
        async fn open(&self, _: OpenSession) -> Result<Arc<dyn SessionRuntime>, SessionError> {
            unreachable!()
        }
        async fn get(&self, id: &ProviderSessionId) -> Option<Arc<dyn SessionRuntime>> {
            let found = self.0.get(id.as_str())?;
            Some(Arc::clone(found) as Arc<dyn SessionRuntime>)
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
        async fn hold_for_turn(
            &self,
            _: &ProviderSessionId,
            _: &ProviderThreadId,
            _: u64,
        ) -> TurnHold {
            unreachable!()
        }
        async fn turn_events(
            &self,
            _: &ProviderSessionId,
            _: &[ProviderThreadId],
        ) -> Result<AdapterEvents, SessionError> {
            unreachable!()
        }
        async fn shutdown(&self) {
            unreachable!()
        }
    }

    fn session(name: &str, driver: &str) -> FakeSession {
        let capabilities = include_str!("../../talia-sessions/tests/upstream/capabilities.json");
        let capabilities: Value = serde_json::from_str(capabilities).unwrap();
        let session = parsed(json!({
            "id": name, "driver": driver, "providerInstanceId": driver, "status": "ready",
            "cwd": "/", "model": null, "capabilities": capabilities,
            "createdAt": AT, "updatedAt": AT, "lastError": null,
        }));
        FakeSession::new(session, conversation(name, driver)).0
    }

    async fn upload(active: Option<&'static str>, live: Live) -> Result<Value, RpcError> {
        let feedback = Feedback {
            reads: Need::ready(Arc::new(Records(active)) as Arc<dyn Reads>),
            sessions: Need::ready(Arc::new(live) as Arc<dyn Sessions>),
        };
        let payload = json!({"threadId": "t1", "reason": "it stopped"});
        let request = RpcRequest::local("provider.uploadFeedback", payload);
        feedback.upload(request).await
    }

    /// The logs go from the conversation that is at work, and never from one that the thread had
    /// before.
    #[tokio::test]
    async fn a_thread_another_program_works_in_uploads_nothing() {
        let codex = Arc::new(session("codex", "codex").with_feedback());
        let claude = Arc::new(session("claude", "claudeAgent"));
        let both = Live(BTreeMap::from([
            ("codex", Arc::clone(&codex)),
            ("claude", claude),
        ]));
        assert!(upload(Some("claude"), both).await.is_err());
        // Also where the other program's session has ended.
        let one = Live(BTreeMap::from([("codex", Arc::clone(&codex))]));
        assert!(upload(Some("claude"), one).await.is_err());
        assert_eq!(codex.uploads(), []);

        let one = Live(BTreeMap::from([("codex", Arc::clone(&codex))]));
        let sent = upload(Some("codex"), one).await.unwrap();
        assert_eq!(sent, json!({"feedbackId": "feedback-1"}));
        let asked: (ProviderThreadId, _) = (id("codex"), Some("it stopped".to_owned()));
        assert_eq!(codex.uploads(), [asked]);
    }
}
