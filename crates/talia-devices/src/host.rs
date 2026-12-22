//! What a device host is (`DeviceHost.ts`): this machine, another machine over
//! SSH, or a service that lends devices. The service only knows this.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::env::{Ran, RunOptions};
use crate::error::{DeviceError, defect};
use crate::model::{Availability, HostSummary, Platform};

/// Why a host could not get ready.
#[derive(Clone, Debug)]
pub enum HostError {
    Step {
        host_id: String,
        step: &'static str,
        /// What the user can do something about, shown instead of the step.
        actionable: Option<String>,
    },
    Timeout {
        host_id: String,
        timeout_ms: u64,
    },
    AgentStart {
        host_id: String,
        state_dir: String,
        exit_code: Option<i64>,
        reason: AgentStartReason,
    },
    NodeUnavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentStartReason {
    LockNotDirectory,
    RegistrationUnproven,
    RetirementUnconfirmed,
    CommandFailed,
}

/// `nodeRuntimeUnavailableMessage`.
pub fn node_unavailable(feature: &str) -> String {
    format!(
        "{feature} requires Node.js. Install Node.js and make sure node is on PATH, then retry."
    )
}

impl HostError {
    pub fn step(host_id: &str, step: &'static str) -> Self {
        Self::Step {
            host_id: host_id.to_owned(),
            step,
            actionable: None,
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::Step { host_id, step, .. } => {
                format!("Device host {host_id} failed while {step}.")
            }
            Self::Timeout {
                host_id,
                timeout_ms,
            } => format!("Device host {host_id} did not start agent tools within {timeout_ms} ms."),
            Self::AgentStart {
                state_dir,
                exit_code,
                reason,
                ..
            } => {
                let exit = exit_code
                    .map(|code| format!(" (exit code {code})"))
                    .unwrap_or_default();
                let detail = match reason {
                    AgentStartReason::LockNotDirectory => {
                        "Daemon registration ownership could not be verified: daemon.lock is not \
                         a directory."
                    }
                    AgentStartReason::RegistrationUnproven => {
                        "Daemon registration ownership could not be verified."
                    }
                    AgentStartReason::RetirementUnconfirmed => {
                        "Daemon replacement could not be confirmed."
                    }
                    AgentStartReason::CommandFailed => "The AgentDevice startup command failed.",
                };
                let recovery = if *reason == AgentStartReason::CommandFailed {
                    format!("Inspect daemon diagnostics in {state_dir}.")
                } else {
                    format!(
                        "Inspect daemon.lock and daemon diagnostics in {state_dir}. Stop older \
                         clients and daemons with their original CLI before manually repairing \
                         retained state."
                    )
                };
                format!("Agent tools failed to start{exit}. {detail} {recovery}")
            }
            Self::NodeUnavailable => node_unavailable("Local device support"),
        }
    }

    /// What a status says when the host failed.
    pub fn detail(&self) -> String {
        match self {
            Self::Step {
                actionable: Some(text),
                ..
            } => text.clone(),
            other => other.message(),
        }
    }

    pub fn tag(&self) -> &'static str {
        match self {
            Self::Step { .. } => "DeviceHostError",
            Self::Timeout { .. } => "DeviceHostTimeoutError",
            Self::AgentStart { .. } => "AgentDeviceStartError",
            Self::NodeUnavailable => "NodeRuntimeUnavailableError",
        }
    }

    pub fn as_defect(&self) -> Value {
        defect(self.tag(), &self.message())
    }
}

/// A device as a host lists it, before it is named as one of the host's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostDevice {
    pub id: String,
    pub name: String,
    pub version: String,
    pub platform: Platform,
    pub booted: bool,
    pub physical: bool,
}

impl HostDevice {
    pub fn wire(&self) -> Value {
        json!({
            "id": self.id, "name": self.name, "version": self.version,
            "platform": self.platform, "booted": self.booted, "physical": self.physical,
        })
    }
}

/// `DeviceOperations.list`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listing {
    pub devices: Vec<HostDevice>,
    pub detail: Option<String>,
    /// Some Android virtual devices could not be listed; the rest are.
    pub android_discovery_incomplete: bool,
    /// Platforms that could not be listed; their last known devices stay.
    pub incomplete_platforms: Vec<Platform>,
}

/// Where a device is being opened from, for hosts whose devices depend on the
/// project.
#[derive(Clone, Debug, Default)]
pub struct OpenContext {
    pub workspace_root: Option<String>,
}

/// An agent-device daemon.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentEndpoint {
    pub base_url: String,
    pub token: String,
    pub entry_path: String,
}

/// The daemon a device is driven through, for hosts with one per device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentBinding {
    pub base_url: String,
    pub token: String,
    /// `None` when the session alone picks the device.
    pub agent_device_id: Option<String>,
    /// The one session the device is leased to, shared by every thread.
    pub session: Option<String>,
    pub state_dir: Option<String>,
    pub install_directory: Option<String>,
}

/// Discovery and lifecycle for the devices a ready host can run.
#[async_trait]
pub trait DeviceOperations: Send + Sync {
    async fn list(&self) -> Result<Listing, DeviceError>;
    /// Boots the device and prepares its stream. Android AVDs change id when
    /// they boot, so the returned id is authoritative.
    async fn boot(&self, device: &HostDevice, context: &OpenContext)
    -> Result<String, DeviceError>;
    /// Prepares the stream of a device that is already booted.
    async fn attach(&self, device: &HostDevice) -> Result<(), DeviceError>;
    async fn shutdown(&self, id: &str, platform: Platform) -> Result<(), DeviceError>;
    async fn screenshot(&self, device: &HostDevice) -> Result<Vec<u8>, DeviceError>;
    async fn agent_endpoint(&self, _device_id: &str) -> Option<Result<AgentBinding, DeviceError>> {
        None
    }
    /// Hosts that end devices on their own, so a session on a device the host
    /// stops listing is dropped.
    fn ends_devices(&self) -> bool {
        false
    }
}

/// Runs a program on the host.
#[async_trait]
pub trait HostRun: Send + Sync {
    async fn run(&self, command: &str, args: &[&str], options: RunOptions) -> Ran;
}

/// Ends an agent-device session on the daemon that serves a device.
#[async_trait]
pub trait AgentRelease: Send + Sync {
    async fn release(&self, session: &str, device_id: &str) -> Result<(), DeviceError>;
}

/// Where the proxy sends a device hub request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HubUpstream {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub protocols: Vec<String>,
}

/// Routes hub requests itself, for hosts that serve several upstreams.
#[async_trait]
pub trait HubRouter: Send + Sync {
    async fn upstream(&self, hub_path: &str, query: &[(String, String)]) -> Option<HubUpstream>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HubEndpoint {
    pub origin: String,
    /// The hub's session token, which it requires on every request.
    pub token: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Helpers {
    pub serve_sim_ax_settings: Option<String>,
    pub serve_sim_cli: Option<String>,
}

#[derive(Clone)]
pub struct Ready {
    pub node_path: String,
    pub release_agent_session: Option<Arc<dyn AgentRelease>>,
    pub hub: HubEndpoint,
    pub devices: Arc<dyn DeviceOperations>,
    pub run: Arc<dyn HostRun>,
    pub helpers: Helpers,
    pub upstream: Option<Arc<dyn HubRouter>>,
}

#[derive(Clone)]
pub struct AgentReady {
    pub ready: Ready,
    /// `None` when each device has its own daemon.
    pub agent: Option<AgentEndpoint>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Installing,
    Starting,
}

/// Told what a host that is getting ready does.
pub type OnPhase = Arc<dyn Fn(Phase, Option<String>) + Send + Sync>;

#[async_trait]
pub trait DeviceHost: Send + Sync {
    fn id(&self) -> &str;
    fn label(&self) -> &str;
    async fn summary(&self) -> HostSummary;
    async fn inspect(&self) -> Result<HostSummary, HostError> {
        Ok(self.summary().await)
    }
    async fn platform_availability(&self, platform: Platform) -> Availability;
    async fn ensure_ready(&self, on_phase: OnPhase) -> Result<Ready, HostError>;
    async fn ensure_agent_ready(&self, on_phase: OnPhase) -> Result<AgentReady, HostError>;
    async fn current(&self) -> Option<Ready>;
    /// `false` once the hub that [`current`](Self::current) names has exited.
    fn hub_running(&self) -> bool {
        true
    }
    async fn stop_agent(&self);
    /// Stops helpers. Devices themselves keep running; the user owns those.
    async fn stop(&self);
    /// Gives up, for good, what the host is in the middle of installing or
    /// connecting: called when it is going away, before anything that would
    /// wait for that work.
    fn interrupt(&self) {}
}
