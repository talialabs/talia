//! Errors as clients receive them: `GitCommandError` and `GitManagerError`.

use serde_json::{Value, json};
use talia_app::RpcError;
use talia_contracts::{AuthEnvironmentScope, EnvironmentAuthorizationError, lit};
use talia_contracts_rpc::{GitCommandError, GitCommandFailureReason, GitManagerError};

/// Upstream's `GitManagerServiceError`, as far as this crate raises it.
#[derive(Clone, Debug, thiserror::Error)]
pub enum VcsError {
    #[error("Git command failed in {} ({}): {}", .0.operation, .0.cwd, .0.detail)]
    Command(Box<GitCommandError>),
    #[error("Git manager failed in {}: {}", .0.operation, .0.detail)]
    Manager(Box<GitManagerError>),
    /// talia's own refusal to remove a worktree, as the sentence for the user.
    #[error("{0}")]
    Kept(String),
    #[error("The Git operation was cancelled.")]
    Cancelled,
}

pub type Result<T, E = VcsError> = std::result::Result<T, E>;

/// An error as Effect's `Schema.Defect` writes it. Without a name it is a text.
pub(crate) fn defect(name: &str, message: impl std::fmt::Display) -> Value {
    if name.is_empty() {
        return Value::String(message.to_string());
    }
    json!({ "name": name, "message": message.to_string() })
}

fn count(value: Option<usize>) -> Option<Option<talia_contracts::Number>> {
    value.map(|value| Some(number(value as f64)))
}

fn number(value: f64) -> talia_contracts::Number {
    value.into()
}

fn reason(reason: talia_git::GitFailureReason) -> Option<GitCommandFailureReason> {
    serde_json::from_value(reason.wire_name().into()).ok()
}

/// What `VcsRepositoryDetectionError` says, else `fallback`.
fn detection_detail(error: &talia_git::Error, fallback: &str) -> String {
    match error {
        talia_git::Error::RepositoryDetection { detail, .. } => detail.clone(),
        _ => fallback.to_owned(),
    }
}

impl VcsError {
    /// A command error raised here, without a process behind it.
    pub(crate) fn command(operation: &str, command: &str, cwd: &str, detail: &str) -> Self {
        Self::Command(Box::new(GitCommandError {
            tag: lit::GitCommandError,
            operation: operation.to_owned(),
            command: command.to_owned(),
            cwd: cwd.to_owned(),
            argument_count: None,
            exit_code: None,
            stdout_length: None,
            stderr_length: None,
            output_length: None,
            reason: None,
            detail: detail.to_owned(),
            cause: None,
        }))
    }

    fn because(mut self, defect: Value) -> Self {
        match &mut self {
            Self::Command(error) => error.cause = Some(Some(defect)),
            Self::Manager(error) => error.cause = Some(Some(defect)),
            Self::Kept(_) | Self::Cancelled => {}
        }
        self
    }

    fn manager(operation: &str, cwd: &str, detail: &str) -> Self {
        Self::Manager(Box::new(GitManagerError {
            tag: lit::GitManagerError,
            operation: operation.to_owned(),
            cwd: cwd.to_owned(),
            reason: None,
            detail: detail.to_owned(),
            cause: None,
        }))
    }

    /// Finding the repository for a status failed
    /// (`detectGitRepositoryForStatus`).
    pub(crate) fn status_detection(operation: &str, cwd: &str, error: &talia_git::Error) -> Self {
        if error.is_cancelled() {
            return Self::Cancelled;
        }
        let detail = "Failed to detect a VCS repository for this Git workflow.";
        Self::manager(operation, cwd, detail).because(defect(error.tag(), error))
    }

    /// The same for a command that also answers without a repository
    /// (`detectGitRepositoryForCommand`).
    pub(crate) fn command_detection(operation: &str, cwd: &str, error: &talia_git::Error) -> Self {
        if error.is_cancelled() {
            return Self::Cancelled;
        }
        let detail = "Failed to detect a VCS repository for this Git command.";
        Self::command(operation, "vcs-route", cwd, detail).because(defect(error.tag(), error))
    }

    /// The same for a command that needs one (`ensureGitCommand`). `None` is
    /// a folder without a repository.
    pub(crate) fn no_repository(
        operation: &str,
        cwd: &str,
        error: Option<&talia_git::Error>,
    ) -> Self {
        const FALLBACK: &str = "Failed to resolve the VCS driver for this Git command.";
        match error {
            Some(error) if error.is_cancelled() => Self::Cancelled,
            Some(error) => {
                Self::command(operation, "vcs-route", cwd, &detection_detail(error, FALLBACK))
                    .because(defect(error.tag(), error))
            }
            None => Self::command(operation, "vcs-route", cwd, FALLBACK).because(defect(
                "VcsUnsupportedOperationError",
                format!(
                    "VCS operation is unsupported for unknown in VcsDriverRegistry.resolve: No supported VCS repository was detected at {cwd}."
                ),
            )),
        }
    }

    pub fn into_value(self) -> Result<Value, RpcError> {
        let value = match self {
            Self::Command(error) => serde_json::to_value(error),
            Self::Manager(error) => serde_json::to_value(error),
            // The app shows `Could not remove <folder>. <message>` and cuts it
            // off after four lines. The message of a `GitCommandError` starts with
            // the operation and the whole path, which leaves no room for the
            // reason. This is the only other error the method has, and the app
            // does nothing with it but show its message.
            Self::Kept(message) => serde_json::to_value(EnvironmentAuthorizationError {
                tag: lit::EnvironmentAuthorizationError,
                message,
                required_scope: AuthEnvironmentScope::SourceControlWrite,
                required_permission: None,
            }),
            Self::Cancelled => return Err(RpcError::Interrupted),
        };
        value.map_err(|error| RpcError::Die(error.to_string()))
    }
}

/// The failure of a command that `vcs.*` methods pass on as the driver raised it
/// (`VcsProcess*Error`).
pub(crate) fn process_error(error: talia_git::Error) -> RpcError {
    use talia_git::Error;
    let tag = error.tag();
    let at = |at: &talia_git::Invocation, rest: Value| {
        let mut wire = json!({
            "_tag": tag,
            "operation": at.operation,
            "command": at.command,
            "cwd": at.cwd.to_string_lossy(),
            "argumentCount": at.argument_count,
        });
        if let (Value::Object(wire), Value::Object(rest)) = (&mut wire, rest) {
            wire.extend(rest.into_iter().filter(|(_, value)| !value.is_null()));
        }
        RpcError::Fail(wire)
    };
    match error {
        Error::Exit(exit) => at(
            &exit.at,
            json!({
                "exitCode": exit.exit_code,
                "detail": exit.detail,
                "failureKind": exit.failure_kind.map(|kind| kind.wire_name()),
                "retryable": exit.retryable.then_some(true),
                "stderrLength": exit.stderr_length,
                "stderrTruncated": exit.stderr_truncated,
            }),
        ),
        Error::Spawn {
            at: process,
            source,
        } => at(
            &process,
            json!({ "cause": defect("PlatformError", source) }),
        ),
        Error::Timeout {
            at: process,
            timeout_ms,
        } => at(&process, json!({ "timeoutMs": timeout_ms })),
        Error::MissingExitCode { at: process } => at(&process, json!({})),
        other => VcsError::from(other).into(),
    }
}

impl From<talia_git::Error> for VcsError {
    fn from(error: talia_git::Error) -> Self {
        match error {
            talia_git::Error::Cancelled => Self::Cancelled,
            talia_git::Error::Git(error) => {
                let error = *error;
                let mut wire = match Self::command(
                    error.operation,
                    error.command,
                    &error.cwd.to_string_lossy(),
                    &error.detail,
                ) {
                    Self::Command(wire) => wire,
                    other => return other,
                };
                wire.reason = error.reason.and_then(reason);
                wire.argument_count = count(error.argument_count);
                wire.exit_code = error.exit_code.map(|code| Some(number(code.into())));
                wire.stdout_length = count(error.stdout_length);
                wire.stderr_length = count(error.stderr_length);
                wire.cause = { error.cause }.map(|cause| Some(defect(cause.0, &cause.1)));
                Self::Command(wire)
            }
            // The driver below the commands has errors of its own, which
            // upstream's commands never let through as they are.
            other => {
                let detail = other.to_string();
                Self::command("GitVcsDriver", "git", "", &detail)
                    .because(defect(other.tag(), &other))
            }
        }
    }
}

impl From<VcsError> for RpcError {
    fn from(error: VcsError) -> Self {
        match error.into_value() {
            Ok(value) => Self::Fail(value),
            Err(error) => error,
        }
    }
}
