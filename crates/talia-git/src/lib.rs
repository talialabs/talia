//! Everything upstream's server does by running the `git` command, as a
//! library that knows nothing about threads or RPC.

mod checkpoints;
mod diffs;
mod driver;
mod error;
mod patch_path;
mod process;
mod vcs;

pub use checkpoints::{
    CHECKPOINT_DIFF_MAX_OUTPUT_BYTES, CHECKPOINT_REFS_PREFIX, Capture, CheckpointDiff,
    CheckpointRange, DiffFormat, Restore, checkpoint_ref, turn_start_ref,
};
pub use diffs::{
    DiffFile, collapse_binary_format_patches, is_binary_format, is_git_import, parse_numstat,
};
pub use driver::{GitDriver, IdSource, RandomIds, Remote, Repository, WorkspaceFiles};
pub use error::{Error, ExitError, FailureKind, Invocation, Result};
pub use process::{Env, OutputMode, OutputStream};
pub use vcs::{GIT_INDEX_LOCKED_DETAIL, GitSettings};
