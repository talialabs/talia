//! Holding delegated tasks back while their model's account cannot take them
//! (`DelegateLaunches.ts`). `talia-launch-slots`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use talia_contracts::{OrchestrationV2TurnItemError, ServerProvidersItemUsageLimits};
use talia_model::{ProviderInstanceId, RunAttemptId, ThreadId, Timestamp};
use talia_provider::ModelCooldown;

use crate::error::Cause;
use crate::ports::ProviderSnapshot;

/// Says when a delegated task may start, from how starts on its account went
/// lately. Always `wants`: without it every task starts at once.
#[async_trait]
pub trait DelegateLaunches: Send + Sync {
    /// Waits until the task may start. Dropping the future, or later the
    /// admission, gives the place back.
    async fn acquire(&self, launch: DelegatedLaunch) -> Result<Box<dyn Admission>, LaunchError>;
    /// The agent took the prompt of this attempt.
    async fn accepted(&self, attempt: &RunAttemptId);
    /// The attempt is over, or never started.
    async fn finish(&self, attempt: &RunAttemptId, succeeded: bool);
    /// A run stored an error: it may say that the account is at a limit.
    async fn observe(&self, report: LimitReport<'_>);
    /// A run that ended before this start of the server failed on a usage limit.
    async fn restore(&self, limit: StoredLimit);
    /// The models, or whole instances (`None`), that are at their limit.
    async fn quota_blocks(&self) -> Vec<QuotaBlock>;
}

pub type QuotaBlock = (ProviderInstanceId, Option<String>);

/// A slot that was granted.
#[async_trait]
pub trait Admission: Send + Sync {
    /// Whether the task may still start now. From then on it counts as
    /// starting.
    async fn valid(&self) -> bool;
    /// Waits for another slot in its old place, after one that is not valid.
    async fn retry(&self) -> Result<(), LaunchError>;
}

#[derive(Clone, Debug, thiserror::Error)]
pub enum LaunchError {
    /// Somebody else owns the effect by now.
    #[error("The worker no longer owns the effect lease.")]
    NotOurs,
    #[error("Failed to wait for a launch slot.")]
    Failed {
        #[source]
        cause: Cause,
    },
}

#[derive(Clone)]
pub struct DelegatedLaunch {
    pub instance: ProviderInstanceId,
    pub model: Option<String>,
    /// Tasks of different parents take turns.
    pub parent: ThreadId,
    pub attempt: RunAttemptId,
    /// One task at a time starts in a folder.
    pub checkout: Option<String>,
    pub slot: LaunchSlot,
}

/// The worker place an effect was claimed with.
#[derive(Clone)]
pub struct LaunchSlot {
    /// How many starts may be on their way at once.
    pub capacity: usize,
    /// Lets the worker claim other work while this one waits.
    pub release: Arc<dyn Fn() + Send + Sync>,
    /// For a prompt that is sent again after a restart.
    pub resend: Option<Arc<dyn ResendWait>>,
}

/// See [`crate::Outbox::set_resend_waiting`].
#[async_trait]
pub trait ResendWait: Send + Sync {
    /// False when the effect is not this worker's any more.
    async fn set_waiting(&self, waiting: bool) -> Result<bool, Cause>;
}

pub struct LimitReport<'a> {
    pub instance: &'a ProviderInstanceId,
    /// As stored.
    pub item: &'a OrchestrationV2TurnItemError,
    pub model: Option<&'a str>,
    /// The agent said so in another way than by the failure's code.
    pub rate_limited: bool,
    pub cooldown: Option<Cooldown>,
    pub retries: &'a TimedRetries,
    /// [`talia_provider::SessionRuntime::is_usage_login_current`] of the
    /// session the error came from.
    pub login_current: Option<LoginCurrent<'a>>,
}

pub type LoginCurrent<'a> = &'a (dyn Fn(Option<(&str, &str)>) -> Option<bool> + Send + Sync);

/// One model of the account is at its limit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cooldown {
    pub model: String,
    pub reported: ModelCooldown,
}

/// The retries of one run whose delay has been observed, so that the failure
/// that ends them does not add another.
#[derive(Debug, Default)]
pub struct TimedRetries(Mutex<HashMap<String, u64>>);

impl TimedRetries {
    pub fn lock(&self) -> MutexGuard<'_, HashMap<String, u64>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct StoredLimit {
    pub instance: ProviderInstanceId,
    pub model: String,
    pub reset_at: Option<String>,
    /// When the run failed.
    pub at: Timestamp,
}

/// Which delegated tasks a lane leaves in the outbox for now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum DelegateFilter {
    #[default]
    None,
    /// Those of these models, and those of a model that has a start waiting.
    Blocked(Vec<QuotaBlock>),
    All,
}

/// Whose login an instance uses. Instances with the same one share its limits.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Credentials {
    /// This server keeps it, not the agent's program.
    pub kept_here: bool,
    pub key: String,
}

/// An instance with what its account's limits are known from
/// (`usageReports`).
#[derive(Clone, Debug, PartialEq)]
pub struct InstanceUsage {
    pub snapshot: ProviderSnapshot,
    /// The last whole reading, if there was one, then what turns reported
    /// since, one for each time they did. Empty without `snapshot.usage_limits`.
    pub readings: Vec<UsageReading>,
    /// What a Console workspace told beside the whole reading when the shown
    /// windows are those of a key of its own (`workspaceUsage`). Not published.
    pub workspace: Option<ServerProvidersItemUsageLimits>,
    pub awaiting_first_check: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UsageReading {
    pub limits: ServerProvidersItemUsageLimits,
    /// Only the windows that a turn named.
    pub partial: bool,
}

impl InstanceUsage {
    /// A snapshot whose limits are one whole reading.
    #[must_use]
    pub fn whole(snapshot: ProviderSnapshot) -> Self {
        let limits = snapshot.usage_limits.clone().flatten();
        let readings = limits.map(|limits| UsageReading {
            limits,
            partial: false,
        });
        Self {
            readings: readings.into_iter().collect(),
            workspace: None,
            snapshot,
            awaiting_first_check: false,
        }
    }
}
