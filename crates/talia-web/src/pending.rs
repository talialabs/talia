//! The uploads of a move (`PendingUploads`): the same signed address and store
//! as `attachments.createUploadUrl`, for a server's own features.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_kernel::{Cause, PendingUploads, cause};

use crate::{Web, store, upload};

pub(crate) struct Pending(pub Arc<Web>);

#[async_trait]
impl PendingUploads for Pending {
    async fn create_url(&self, upload: &Value) -> Result<Value, Cause> {
        upload::create_url(&self.0, upload)
            .await
            .map_err(|error| cause(format!("{error:?}")))
    }

    fn is_pending(&self, attachment_id: &str) -> bool {
        store::parse_id(attachment_id).is_some_and(|parsed| parsed.segment == store::PENDING)
    }

    async fn path(&self, attachment_id: &str) -> Option<PathBuf> {
        if !self.is_pending(attachment_id) {
            return None;
        }
        store::path_by_id(&self.0.attachments_dir(), attachment_id).await
    }

    async fn delete(&self, attachment_id: &str) {
        let payload = json!({ "attachmentId": attachment_id });
        // Deleting what is not there is no failure.
        let _ = upload::delete(&self.0, &payload).await;
    }
}
