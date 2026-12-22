//! Starts and talks to the `claude` CLI, doing what the JavaScript Agent SDK
//! does for upstream. It knows nothing of threads, events or storage.
//!
//! [`Query::start`] takes [`Options`] and a [`Spawner`]: [`ProcessSpawner`] for
//! the real CLI, [`fake::ScriptedSpawner`] for tests.
//!
//! [`Transcripts`] reads and copies the files the CLI keeps of its sessions.

pub mod command;
pub mod control;
pub mod error;
pub mod executable;
pub mod fake;
pub mod handlers;
pub mod ids;
pub mod message;
pub mod options;
pub mod process;
pub mod query;
pub mod transcripts;
pub mod transport;

pub use command::{Command, SDK_VERSION, build_command};
pub use control::{InitializeResponse, InterruptReceipt, McpSetServers};
pub use error::Error;
pub use handlers::{
    CanUseTool, DecisionClassification, ElicitationAction, ElicitationHandler, ElicitationRequest,
    ElicitationResult, HandlerError, HookCallback, HookInput, PermissionResult, PermissionUpdate,
    SdkMcpServer, StderrHandler, ToolPermissionRequest, UserDialogHandler, UserDialogRequest,
    UserDialogResult,
};
pub use ids::{Ids, RandomIds, SequentialIds};
pub use message::{Body, Message, Priority, UserMessage};
pub use options::{
    Env, HookMatcher, Options, PermissionMode, Plugin, Settings, SystemPrompt, Thinking, Tools,
    process_env,
};
pub use process::{PROCESS_MARKER, ProcessSpawner, kill_marked};
pub use query::{Messages, Query};
pub use transcripts::{ForkError, ForkOptions, TranscriptState, Transcripts};
pub use transport::{ExitStatus, Spawner};
