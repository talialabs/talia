//! What other parts of the server make terminals do: a deleted or archived
//! thread loses its terminals, a settled one those it does not use. Removing a
//! thread's worktree leaves them alone, as upstream does.

use async_trait::async_trait;
use talia_app::Want;
use talia_contracts::OrchestrationV2AppThreadSettledOverride as Settled;
use talia_kernel::{Cause, EffectError, EffectHandler, PendingEffect, Reactor, ThreadDeviceClaims};
use talia_model::{EventBody, StoredEvent};
use tokio_util::sync::CancellationToken;

use crate::feature::Shared;
use crate::manager::CloseRequest;

/// The effect `terminal.cleanup`, queued when a thread is deleted or archived:
/// it closes the thread's terminals and releases its device claims. Both are
/// tried whatever the other does, and the effect is tried again while either
/// fails.
pub(crate) struct Cleanup {
    pub services: Shared,
    pub devices: Want<dyn ThreadDeviceClaims>,
}

#[async_trait]
impl EffectHandler for Cleanup {
    async fn execute(
        &self,
        effect: &PendingEffect,
        _will_retry: bool,
        _cancelled: CancellationToken,
    ) -> Result<(), EffectError> {
        let close = CloseRequest {
            thread_id: effect.thread_id.to_string(),
            delete_history: true,
            ..CloseRequest::default()
        };
        let closed = self.services.get().terminals.close(close).await;
        let released = match self.devices.get() {
            Some(devices) => devices.release(&effect.thread_id).await,
            None => Ok(()),
        };
        let failed = |message: String, cause: Cause| EffectError {
            message,
            retry: true,
            cause: Some(cause),
        };
        closed.map_err(|error| failed(error.to_string(), talia_kernel::cause(error)))?;
        released.map_err(|error| failed(error.to_string(), error))
    }
}

pub(crate) struct Settlement(pub Shared);

#[async_trait]
impl Reactor for Settlement {
    fn name(&self) -> &'static str {
        "terminal-settlement"
    }

    fn wants(&self, event: &StoredEvent) -> bool {
        matches!(event.event.body, EventBody::ThreadSettled(_))
    }

    async fn handle(&self, event: &StoredEvent) -> Result<(), Cause> {
        if let EventBody::ThreadSettled(thread) = &event.event.body
            && thread.deleted_at.is_none()
            && thread.settled_override == Some(Settled::Settled)
        {
            let thread_id = event.event.thread_id.to_string();
            self.0.get().terminals.close_on_settle(&thread_id).await;
        }
        Ok(())
    }
}
