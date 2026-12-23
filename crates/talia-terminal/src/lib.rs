//! Terminals: shells in pseudo terminals, their output and their scrollback,
//! as upstream's `apps/server/src/terminal` keeps them.

mod browser;
mod error;
mod feature;
pub mod files;
pub mod history;
mod label;
mod lifecycle;
mod manager;
pub mod output;
mod port;
pub mod process;
mod provider;
pub mod pty;
mod rpc;
pub mod sanitize;
pub mod sequence;
pub mod shell;
pub mod subprocess;

/// `apps/server/package.json` at the pinned upstream: `TERM_PROGRAM_VERSION`.
const SERVER_VERSION: &str = "0.1.17";

pub use error::TerminalError;
pub use feature::TerminalFeature;
pub use label::label;
pub use manager::{
    AttachRequest, Authorize, CloseRequest, Config, Cursor, Key, MetadataStream, ObserveRequest,
    OpenRequest, OutputStream, SplitWrite, Terminals, WritePhase, WriteRequest,
};
