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
