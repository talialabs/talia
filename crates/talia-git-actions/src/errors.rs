//! Errors as clients receive them.

use std::path::Path;

use serde::Serialize;
use serde_json::{Value, json};
use talia_app::RpcError;
use talia_contracts::{Number, lit};
use talia_contracts_rpc::{
    GitCommandError, GitCommandFailureReason, VcsDriverKind, VcsRepositoryDetectionError,
    VcsUnsupportedOperationError,
};

/// An error as Effect's `Schema.Defect` writes it.
pub(crate) fn defect(name: &str, message: impl std::fmt::Display) -> Value {
    if name.is_empty() {
        return Value::String(message.to_string());
    }
    json!({ "name": name, "message": message.to_string() })
}

pub(crate) fn fail(error: impl Serialize) -> RpcError {
    match serde_json::to_value(error) {
        Ok(value) => RpcError::Fail(value),
        Err(error) => RpcError::Die(error.to_string()),
    }
}

pub(crate) fn detection(
    operation: &str,
    cwd: &str,
    detail: impl Into<String>,
    cause: Option<Value>,
) -> RpcError {
    fail(VcsRepositoryDetectionError {
        tag: lit::VcsRepositoryDetectionError,
        operation: operation.to_owned(),
        cwd: cwd.to_owned(),
        detail: detail.into(),
        cause: cause.map(Some),
    })
}

pub(crate) fn unsupported(operation: &str, kind: VcsDriverKind, detail: &str) -> RpcError {
    fail(VcsUnsupportedOperationError {
        tag: lit::VcsUnsupportedOperationError,
        operation: operation.to_owned(),
        kind,
        detail: detail.to_owned(),
    })
}

fn number(value: f64) -> Option<Option<Number>> {
    Some(Some(value.into()))
}

fn count(value: Option<usize>) -> Option<Option<Number>> {
    #[allow(clippy::cast_precision_loss, reason = "lengths fit a double exactly")]
    value.and_then(|value| number(value as f64))
}

fn command(error: talia_git::GitCommandError) -> RpcError {
    let reason = error.reason.and_then(|reason| {
        serde_json::from_value::<GitCommandFailureReason>(reason.wire_name().into()).ok()
    });
    fail(GitCommandError {
        tag: lit::GitCommandError,
        operation: error.operation.to_owned(),
        command: error.command.to_owned(),
        cwd: error.cwd.to_string_lossy().into_owned(),
        argument_count: count(error.argument_count),
        exit_code: error.exit_code.and_then(|code| number(code.into())),
        stdout_length: count(error.stdout_length),
        stderr_length: count(error.stderr_length),
        output_length: None,
        reason,
        detail: error.detail,
        cause: error.cause.map(|cause| Some(defect(cause.0, &cause.1))),
    })
}

/// The `VcsProcess*Error`s of the driver below the commands.
fn process(error: talia_git::Error) -> RpcError {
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
        Error::Spawn { at: run, source } => {
            at(&run, json!({ "cause": defect("PlatformError", source) }))
        }
        Error::Timeout {
            at: run,
            timeout_ms,
        } => at(&run, json!({ "timeoutMs": timeout_ms })),
        Error::MissingExitCode { at: run } => at(&run, json!({})),
        other => RpcError::Die(other.to_string()),
    }
}

pub(crate) fn git(error: talia_git::Error) -> RpcError {
    use talia_git::Error;
    match error {
        Error::Cancelled => RpcError::Interrupted,
        Error::Git(error) => command(*error),
        Error::RepositoryDetection {
            operation,
            cwd,
            detail,
        } => detection(operation, &cwd.to_string_lossy(), detail, None),
        Error::Unsupported { operation, detail } => {
            unsupported(operation, VcsDriverKind::Git, &detail)
        }
        other => process(other),
    }
}

/// A folder that is not there, or cannot be resolved.
pub(crate) fn unresolved(path: &Path, cause: &std::io::Error) -> RpcError {
    detection(
        "ReviewService.assertWorkspaceBoundCwd.canonicalizePath",
        &path.to_string_lossy(),
        "Failed to resolve a path while validating the review workspace.",
        Some(defect("PlatformError", cause)),
    )
}
