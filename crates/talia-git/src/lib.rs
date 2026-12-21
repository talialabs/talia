//! Everything upstream's server does by running the `git` command, as a
//! library that knows nothing about threads or RPC.

mod driver;
mod error;
mod process;
mod vcs;

pub use driver::{GitDriver, IdSource, RandomIds, Remote, Repository, WorkspaceFiles};
pub use error::{Error, ExitError, FailureKind, Invocation, Result};
pub use process::{Env, OutputMode, OutputStream};
pub use vcs::{GIT_INDEX_LOCKED_DETAIL, GitSettings};
