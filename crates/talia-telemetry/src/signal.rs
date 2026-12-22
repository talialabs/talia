//! `server.signalProcess`: the call that signals a process a person picked on
//! the Diagnostics page. Which process may be signaled is decided here and
//! nowhere else.
//!
//! Upstream `diagnostics/ProcessDiagnostics.ts`, `signal`: never the server
//! itself, and only a process that a reading taken for this call finds below
//! the server with the start time the page showed.

use std::io;
use std::sync::Arc;

use rustix::process::{Pid, Signal};
use serde_json::Value;
use talia_app::{RpcError, RpcRequest};
use talia_contracts::{EffectOption, TrimmedNonEmptyString};
use talia_contracts_rpc::{
    ResourceTelemetryProcessCategory as Category, ServerProcessSignal, ServerSignalProcessInput,
    ServerSignalProcessResult,
};

use crate::monitor::Monitor;

/// Sends one signal to one process.
pub type SignalProcess = Arc<dyn Fn(u32, ServerProcessSignal) -> io::Result<()> + Send + Sync>;

pub(crate) fn signal_process() -> SignalProcess {
    Arc::new(|pid, signal| {
        // `kill` takes zero and negative numbers to mean whole groups.
        let pid = i32::try_from(pid).ok().filter(|pid| *pid > 0);
        let Some(pid) = pid.and_then(Pid::from_raw) else {
            return Err(rustix::io::Errno::SRCH.into());
        };
        let signal = match signal {
            ServerProcessSignal::Sigint => Signal::INT,
            ServerProcessSignal::Sigkill => Signal::KILL,
        };
        Ok(rustix::process::kill_process(pid, signal)?)
    })
}

/// The kinds of process the server started.
fn signalable(category: Category) -> bool {
    matches!(
        category,
        Category::ServerChild | Category::ProviderRoot | Category::TerminalRoot
    )
}

/// Signals the process, or says why it was not.
async fn attempt(
    monitor: &Arc<Monitor>,
    send: &SignalProcess,
    input: &ServerSignalProcessInput,
) -> Result<(), String> {
    let pid = input.pid;
    if pid == u64::from(monitor.server_pid()) {
        return Err("Refusing to signal the T3 server process.".to_owned());
    }
    let Some(snapshot) = monitor.refresh().await else {
        return Err(format!(
            "Could not refresh process {pid}; refusing to signal a stale identity."
        ));
    };
    let selected = snapshot.processes.iter().find(|entry| {
        entry.identity.pid == pid && entry.identity.start_time_ms == input.start_time_ms
    });
    let Some(selected) = selected else {
        return Err(format!(
            "Process {pid} no longer matches the selected process identity."
        ));
    };
    if !signalable(selected.category) {
        return Err(format!(
            "Process {pid} is not a signalable T3 backend descendant."
        ));
    }
    let failed = || {
        let signal = input.signal.as_str();
        format!("Failed to signal process {pid} with {signal}.")
    };
    let pid = u32::try_from(pid).map_err(|_| failed())?;
    send(pid, input.signal).map_err(|error| {
        tracing::warn!(%error, pid, "a process could not be signaled");
        failed()
    })
}

/// `server.signalProcess`.
pub(crate) async fn call(
    monitor: &Arc<Monitor>,
    send: &SignalProcess,
    request: RpcRequest,
) -> Result<Value, RpcError> {
    let die = |error: serde_json::Error| RpcError::Die(error.to_string());
    let input: ServerSignalProcessInput = serde_json::from_value(request.payload).map_err(die)?;
    let outcome = attempt(monitor, send, &input).await;
    let answer = ServerSignalProcessResult {
        pid: input.pid,
        signal: input.signal,
        signaled: outcome.is_ok(),
        message: EffectOption(
            outcome
                .err()
                .and_then(|message| TrimmedNonEmptyString::new(message).ok()),
        ),
    };
    serde_json::to_value(answer).map_err(die)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_processes_the_server_started_may_be_signaled() {
        use Category::*;
        for category in [ServerChild, ProviderRoot, TerminalRoot] {
            assert!(signalable(category), "{category:?}");
        }
        for category in [
            Server,
            ElectronMain,
            ElectronRenderer,
            ElectronGpu,
            ElectronUtility,
            ResourceMonitor,
            UnknownT3,
        ] {
            assert!(!signalable(category), "{category:?}");
        }
    }

    /// `kill` takes these for a group of processes, or they are no number of
    /// one.
    #[test]
    fn a_number_that_is_no_process_reaches_no_signal() {
        for pid in [0, 1 << 31, u32::MAX] {
            assert!(signal_process()(pid, ServerProcessSignal::Sigint).is_err());
        }
    }
}
