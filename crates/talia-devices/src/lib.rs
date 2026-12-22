//! Phones and simulators for the web app's Device panel (`apps/server/src/device`
//! upstream): the hosts that have them, what they can do, the device hub whose
//! picture the panel shows, and which thread watches which device.

// The errors are upstream's, with their causes; they are not on a hot path.
#![allow(clippy::result_large_err)]

mod accounts;
mod actions;
mod agent_target;
mod configured;
mod directory;
mod eas;
mod env;
mod error;
mod expo;
mod feature;
mod host;
mod http;
mod hub;
mod local;
mod maintenance;
mod model;
mod png;
mod process;
mod proxy;
mod service;
mod settings;
mod shim;
mod simlock;
mod ssh;
mod still_frame;
mod toolchain;
mod tools;

pub use env::{HostEnv, Os, Ran, RunOptions};
pub use error::{BootReason, DeviceError, OperationReason, UnavailableReason};
pub use feature::DeviceFeature;
pub use host::{
    AgentBinding, AgentEndpoint, AgentReady, AgentRelease, DeviceHost, DeviceOperations, Helpers,
    HostDevice, HostError, HostRun, HubEndpoint, HubRouter, HubUpstream, Listing, OnPhase,
    OpenContext, Phase, Ready,
};
pub use http::Http;
pub use local::{LocalConfig, LocalHost, PortSource, reserve_loopback_port};
pub use model::{
    Availability, Device, HostKind, HostSummary, LOCAL_HOST_ID, Platform, Session, State, Status,
    ToolVersion, ToolVersions,
};
pub use proxy::{HubProxy, ROUTE_PREFIX};
pub use service::operations::{ActionInput, CloseInput, OpenInput, ShutdownInput, Target};
pub use service::{Deps, DeviceService, Launchers, LocalInstaller, ReadyHost, ToolInstaller};
pub use settings::{Flags, Settings};
pub use toolchain::Tool;
pub use tools::DeviceTools;
