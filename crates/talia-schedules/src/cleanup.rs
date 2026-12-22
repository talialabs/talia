//! The effect `scheduled-tasks.cleanup`, queued when a thread is deleted: the
//! tasks bound to it go with it.

use async_trait::async_trait;
use talia_kernel::{EffectError, EffectHandler, PendingEffect};
use tokio_util::sync::CancellationToken;

use crate::service::Schedules;

pub(crate) struct Cleanup(pub Schedules);

#[async_trait]
impl EffectHandler for Cleanup {
    async fn execute(
        &self,
        effect: &PendingEffect,
        _will_retry: bool,
        _cancelled: CancellationToken,
    ) -> Result<(), EffectError> {
        self.0
            .delete_for_thread(&effect.thread_id)
            .await
            .map_err(|error| EffectError {
                message: error.message.clone(),
                retry: true,
                cause: Some(talia_kernel::cause(error)),
            })
    }
}
