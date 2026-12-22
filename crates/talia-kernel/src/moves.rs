//! Moving a thread to a linked environment: what the agent tools of a move need
//! (`talia-handoff`), and the files a move carries (`talia-web`).

use std::path::PathBuf;

use async_trait::async_trait;
use serde_json::{Map, Value};
use talia_model::{ProviderInstanceId, ProviderInteractionMode, RuntimeMode, ThreadId};

use crate::{AgentToolFailure, Cause};

/// `t3_thread_import` of a linked environment. Who may call was checked, and
/// the modes are those the new thread gets.
#[derive(Clone, Debug)]
pub struct ThreadImport {
    /// As the caller gave them; they fit the tool's input schema.
    pub arguments: Map<String, Value>,
    pub runtime_mode: RuntimeMode,
    pub interaction_mode: ProviderInteractionMode,
    /// The link the call came over: an `OrchestrationV2LinkOrigin`.
    pub link_origin: Value,
    /// Who the pending uploads of this caller belong to.
    pub upload_owner: String,
    /// Labs → Thread groups is on.
    pub thread_groups: bool,
}

/// Always `wants`: without it agents move nothing. `talia-handoff`.
#[async_trait]
pub trait ThreadMoves: Send + Sync {
    /// `t3_thread_handoff`: asks the user, in a card of the calling thread, to
    /// move it.
    async fn propose(
        &self,
        thread_id: &ThreadId,
        instance_id: &ProviderInstanceId,
        arguments: &Map<String, Value>,
    ) -> Result<Value, AgentToolFailure>;

    /// The thread a linked environment moves here.
    async fn import(&self, import: ThreadImport) -> Result<Value, AgentToolFailure>;

    /// `t3_attachment_prepare_upload`: the signed address. Only `owner` may use
    /// the file.
    async fn prepare_upload(
        &self,
        owner: &str,
        upload: &Value,
    ) -> Result<Value, AgentToolFailure>;

    /// `t3_attachment_discard`.
    async fn discard_upload(
        &self,
        owner: &str,
        attachment_id: &str,
    ) -> Result<(), AgentToolFailure>;
}

/// Uploads no thread has claimed. `talia-web`.
#[async_trait]
pub trait PendingUploads: Send + Sync {
    /// A signed address to send one file to (`issueAttachmentUploadUrl`):
    /// `attachmentId`, `relativeUrl`, `expiresAt`.
    async fn create_url(&self, upload: &Value) -> Result<Value, Cause>;

    /// Whether the id is one of a pending upload, stored or not.
    fn is_pending(&self, attachment_id: &str) -> bool;

    /// The stored file of a pending upload, once its bytes arrived.
    async fn path(&self, attachment_id: &str) -> Option<PathBuf>;

    /// Deletes a pending upload.
    async fn delete(&self, attachment_id: &str);
}
