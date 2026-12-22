//! The line between the orchestration and the agents it drives: upstream's
//! `packages/provider-core/src/server/ProviderAdapter.ts`.
//!
//! An adapter crate (`talia-claude`) depends on this crate and not on the
//! kernel. The session manager opens sessions and pumps [`AdapterEvent`]s; no
//! other crate reads an adapter's event stream.

mod error;
mod event;
pub mod failure;
mod input;
mod mcp;
mod session;

pub use error::{AdapterError, KnownFailure, NativeSessionLoadFailed, OutcomeUnknown, find_cause};
pub use event::{
    AdapterEvent, Disposition, ModelCooldown, SelectionChange, SteerStatus, TerminalStatus,
    TurnFailure,
};
pub use input::*;
pub use mcp::{MCP_SERVER, McpCapability, McpServer, McpSession, McpSessions, McpTools};
pub use session::{
    AdapterCatalog, AdapterEvents, InstanceMetadata, OpenAdapterSession, ProviderAdapter,
    SessionFeatures, SessionRuntime,
};
