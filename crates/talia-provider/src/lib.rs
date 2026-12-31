//! The line between the orchestration and the agents it drives: upstream's
//! `packages/provider-core/src/server/ProviderAdapter.ts`.
//!
//! An adapter crate (`talia-claude`) depends on this crate and not on the
//! kernel. The session manager opens sessions and pumps [`AdapterEvent`]s; no
//! other crate reads an adapter's event stream.

mod approvals;
mod apps;
mod compaction;
mod continuation;
mod error;
mod event;
pub mod failure;
mod input;
mod mcp;
mod native;
mod session;
mod sign_in;
mod tool_results;

pub use approvals::{ApprovalRequest, ApprovalRequests, KeptApproval};
pub use apps::{AppContextNotes, McpApps};
pub use compaction::{
    BackgroundCompactions, CompactionSource, CompactionStart, DroppedCompaction,
    PreparedCompaction, ReadyCompaction,
};
pub use continuation::{ContinuationDelivery, ContinuationRequest, Continuations};
pub use error::{AdapterError, KnownFailure, NativeSessionLoadFailed, OutcomeUnknown, find_cause};
pub use event::{
    AdapterEvent, Disposition, ModelCooldown, SelectionChange, SteerStatus, TerminalStatus,
    TurnFailure,
};
pub use input::*;
pub use mcp::{
    MCP_SERVER, McpCapability, McpProject, McpServer, McpSession, McpSessions, McpTools,
    StartupFailure, USER_ACTION_INSTRUCTIONS,
};
pub use native::{NativeLog, NativeSink, SessionLog};
pub use session::{
    AdapterCatalog, AdapterEvents, AwaitTasks, InstanceMetadata, OpenAdapterSession,
    ProviderAdapter, ReportedEvents, SessionFeatures, SessionRuntime, UnmatchedTasks,
    adapter_missing,
};
pub use sign_in::{McpSignIn, McpSignInError, oauth_callback_url, pasted_url};
pub use tool_results::ToolAnswer;
