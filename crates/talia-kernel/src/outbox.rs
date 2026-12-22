use async_trait::async_trait;
use talia_model::*;
use tokio_util::sync::CancellationToken;

use crate::effect::{Lane, PendingEffect};
use crate::error::cause;
use crate::sink::SinkError;

/// The stored effects as the worker sees them (`EffectOutbox.ts:255-358`).
/// Effects are added by the [`crate::EventSink`], in the transaction of the
/// events they belong to. Implemented by `talia-log`, used by `talia-engine`.
#[async_trait]
pub trait Outbox: Send + Sync {
    /// Takes the next due effect of a lane. Effects of one thread that must not
    /// overlap are not handed out together; the query decides
    /// (`EffectOutbox.ts:claimNext`).
    async fn claim_next(
        &self,
        lane: Lane,
        worker: &str,
    ) -> Result<Option<ClaimedEffect>, SinkError>;
    /// When a waiting effect of the lane becomes due.
    async fn next_due(&self, lane: Lane) -> Result<Option<Timestamp>, SinkError>;
    /// Resolves when effects of the lane may have been added. The future counts
    /// from its first poll and may be dropped at any time.
    async fn wait_available(&self, lane: Lane);
    /// The three endings. False when the worker no longer owns the effect.
    async fn succeed(&self, effect_id: &str, worker: &str) -> Result<bool, SinkError>;
    async fn retry(
        &self,
        effect_id: &str,
        worker: &str,
        error: &str,
        delay_ms: u64,
    ) -> Result<bool, SinkError>;
    async fn fail(&self, effect_id: &str, worker: &str, error: &str) -> Result<bool, SinkError>;
    /// Resolves once the effect is no longer pending or running; true when it
    /// ended as failed. At once for an effect that is not stored.
    async fn wait_settled(&self, _effect_id: &str) -> Result<bool, SinkError> {
        Err(not_built("wait_settled"))
    }
    /// The first effect of this command that is pending or running.
    async fn unsettled_of_command(
        &self,
        _command_id: &CommandId,
    ) -> Result<Option<String>, SinkError> {
        Err(not_built("unsettled_of_command"))
    }
    /// At startup: requeues what is safe to repeat and cancels the rest.
    /// Returns both counts.
    async fn reconcile_after_process_loss(&self) -> Result<(usize, usize), SinkError>;
}

fn not_built(what: &str) -> SinkError {
    SinkError::Write {
        event_count: 0,
        cause: Some(cause(format!("the outbox cannot do {what} yet"))),
    }
}

#[derive(Clone, Debug)]
pub struct ClaimedEffect {
    pub effect: PendingEffect,
    /// 1 for the first attempt.
    pub attempt: u32,
    /// Fires when a command cancels the effect, also one that commits right
    /// after the claim.
    pub cancelled: CancellationToken,
}
