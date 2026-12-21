//! Errors whose `Display` is the message upstream shows
//! (`packages/contracts/src/vcs.ts` and `git.ts`).

use std::io;
use std::path::{Path, PathBuf};

use crate::process::OutputStream;

/// What ran: the fields every process error carries.
#[derive(Clone, Debug)]
pub struct Invocation {
    pub operation: &'static str,
    pub command: String,
    pub cwd: PathBuf,
    pub argument_count: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureKind {
    Authentication,
    NotFound,
    RateLimited,
    CommandFailed,
}

impl FailureKind {
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Authentication => "authentication",
            Self::NotFound => "not-found",
            Self::RateLimited => "rate-limited",
            Self::CommandFailed => "command-failed",
        }
    }
}

/// `VcsProcessExitError`.
#[derive(Clone, Debug)]
pub struct ExitError {
    pub at: Invocation,
    pub exit_code: i32,
    pub detail: String,
    pub failure_kind: Option<FailureKind>,
    pub retryable: bool,
    /// UTF-16 units, as JavaScript counts.
    pub stderr_length: Option<usize>,
    pub stderr_truncated: Option<bool>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("VCS process failed to spawn in {}: {} ({})", at.operation, at.command, at.cwd.display())]
    Spawn {
        at: Box<Invocation>,
        source: io::Error,
    },
    #[error(
        "VCS process failed in {}: {} ({}) exited with {} - {}",
        .0.at.operation, .0.at.command, .0.at.cwd.display(), .0.exit_code, .0.detail
    )]
    Exit(Box<ExitError>),
    #[error(
        "VCS process timed out in {}: {} ({}) after {timeout_ms}ms",
        at.operation, at.command, at.cwd.display()
    )]
    Timeout {
        at: Box<Invocation>,
        timeout_ms: u64,
    },
    #[error(
        "VCS process failed to write {bytes} bytes to stdin in {}: {} ({})",
        at.operation, at.command, at.cwd.display()
    )]
    StdinWrite {
        at: Box<Invocation>,
        bytes: usize,
        source: io::Error,
    },
    #[error(
        "VCS process failed to read {} in {}: {} ({})",
        stream.map_or_else(|| "exitCode".to_owned(), |s| s.to_string()),
        at.operation, at.command, at.cwd.display()
    )]
    OutputRead {
        at: Box<Invocation>,
        stream: Option<OutputStream>,
        source: io::Error,
    },
    #[error(
        "VCS process {stream} produced {observed_bytes} bytes in {}: {} ({}), exceeding the {max_bytes} byte limit",
        at.operation, at.command, at.cwd.display()
    )]
    OutputLimit {
        at: Box<Invocation>,
        stream: OutputStream,
        max_bytes: usize,
        observed_bytes: usize,
    },
    #[error(
        "VCS process completed without an exit code in {}: {} ({})",
        at.operation, at.command, at.cwd.display()
    )]
    MissingExitCode { at: Box<Invocation> },
    #[error("VCS repository detection failed in {operation}: {} - {detail}", cwd.display())]
    RepositoryDetection {
        operation: &'static str,
        cwd: PathBuf,
        detail: String,
    },
    #[error("VCS operation is unsupported for git in {operation}: {detail}")]
    Unsupported {
        operation: &'static str,
        detail: String,
    },
    #[error("Could not {stage} checkpoint objects.")]
    CheckpointStorage {
        operation: &'static str,
        cwd: PathBuf,
        /// `isolate` or `publish`.
        stage: &'static str,
        source: io::Error,
    },
    /// Upstream interrupts the fiber instead, which has no message.
    #[error("The Git operation was cancelled.")]
    Cancelled,
}

impl Error {
    /// The `_tag` of the upstream error.
    pub fn tag(&self) -> &'static str {
        match self {
            Self::Spawn { .. } => "VcsProcessSpawnError",
            Self::Exit(_) => "VcsProcessExitError",
            Self::Timeout { .. } => "VcsProcessTimeoutError",
            Self::StdinWrite { .. } => "VcsProcessStdinWriteError",
            Self::OutputRead { .. } => "VcsProcessOutputReadError",
            Self::OutputLimit { .. } => "VcsProcessOutputLimitError",
            Self::MissingExitCode { .. } => "VcsProcessMissingExitCodeError",
            Self::RepositoryDetection { .. } => "VcsRepositoryDetectionError",
            Self::Unsupported { .. } => "VcsUnsupportedOperationError",
            Self::CheckpointStorage { .. } => "VcsCheckpointStorageError",
            Self::Cancelled => "Cancelled",
        }
    }

    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled)
    }

    /// An exit failure an operation raises itself, after allowing a non-zero exit.
    pub(crate) fn exit(
        operation: &'static str,
        command: &str,
        cwd: &Path,
        exit_code: i32,
        detail: impl Into<String>,
    ) -> Self {
        Self::Exit(Box::new(ExitError {
            at: Invocation {
                operation,
                command: command.to_owned(),
                cwd: cwd.to_owned(),
                argument_count: 0,
            },
            exit_code,
            detail: detail.into(),
            failure_kind: None,
            retryable: false,
            stderr_length: None,
            stderr_truncated: None,
        }))
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
