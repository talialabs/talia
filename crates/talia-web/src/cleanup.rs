//! The effect `attachment.cleanup` (`EffectWorker.ts:692`,
//! `ResourceCleanupService.cleanupAttachments`): the files a deleted thread or
//! an edited queued message let go of.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use talia_app::{Need, ServerOptions};
use talia_kernel::{EffectError, EffectHandler, EffectRequest, Env, PendingEffect, Reads, cause};
use tokio_util::sync::CancellationToken;

use crate::copies::Making;
use crate::store;

pub(crate) struct AttachmentCleanup {
    pub reads: Need<dyn Reads>,
    pub options: Need<ServerOptions>,
    pub env: Need<Env>,
    pub copies: Making,
}

#[async_trait]
impl EffectHandler for AttachmentCleanup {
    async fn execute(
        &self,
        effect: &PendingEffect,
        _will_retry: bool,
        _cancelled: CancellationToken,
    ) -> Result<(), EffectError> {
        let EffectRequest::AttachmentCleanup {
            attachment_ids,
            skip_referenced,
        } = &effect.request
        else {
            return Ok(());
        };
        // Another message or answer may share the file, or a stale queued edit
        // may restore it.
        let referenced: HashSet<String> = if skip_referenced == &Some(true) {
            let reads = self.reads.get();
            let ids = reads.thread_attachment_ids(&effect.thread_id, true).await;
            let ids = ids.map_err(|error| failed("could not read the thread's files", error))?;
            ids.into_iter().collect()
        } else {
            HashSet::new()
        };
        let directory = self.options.get().state_dir.join("attachments");
        let mut refused = None;
        for id in attachment_ids.iter().filter(|id| !referenced.contains(*id)) {
            let Some(path) = stored(&directory, id).await else {
                continue;
            };
            // Every file is tried, so that one that cannot go keeps no other.
            if let Err(error) = store::remove_all(&path).await {
                refused = Some(failed("could not remove an attachment", error));
            }
        }
        // The small copies of those that have gone go too.
        let now = self.env.get().clock.now_millis();
        self.copies.sweep(self.options.get(), now);
        refused.map_or(Ok(()), Err)
    }
}

/// Where the file of an id is, or would be: always directly inside
/// `directory`, as the id is one plain name.
async fn stored(directory: &Path, id: &str) -> Option<PathBuf> {
    if let Some(path) = store::path_by_id(directory, id).await {
        return Some(path);
    }
    // The text extracted from a file can outlive it.
    let parsed = store::parse_id(id)?;
    let extension = parsed.extension?;
    Some(directory.join(format!("{}.{extension}", parsed.normalized)))
}

fn failed(what: &str, error: impl std::error::Error + Send + Sync + 'static) -> EffectError {
    EffectError {
        message: what.to_owned(),
        retry: true,
        cause: Some(cause(error)),
    }
}
