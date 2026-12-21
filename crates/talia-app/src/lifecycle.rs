use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use crate::rpc::BoxFuture;

/// When a start hook runs. The phases run one after another, in this order; the
/// hooks of one phase run in feature order. The order is upstream's
/// `serverRuntimeStartup.ts:552-650`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Phase {
    /// Keybindings, settings, environment id.
    Configure,
    /// Repairs what the last process left behind. No command is accepted yet.
    Recover,
    /// Delegated tasks, after runs are repaired.
    RecoverDelegatedTasks,
    /// Effect workers and event reactors.
    StartWorkers,
    /// The first project, then the lifecycle `welcome` and `ready` events.
    Welcome,
    /// Everything that may be late: fetches, probes, sweeps.
    Background,
}

pub type HookError = Box<dyn std::error::Error + Send + Sync>;
pub type HookFuture = BoxFuture<'static, Result<(), HookError>>;
/// The token is cancelled when the server shuts down. Long-running work is
/// spawned from the hook and ends on it.
pub type StartHook = Arc<dyn Fn(CancellationToken) -> HookFuture + Send + Sync>;
pub type StopHook = Arc<dyn Fn() -> HookFuture + Send + Sync>;
