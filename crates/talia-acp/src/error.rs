//! What can go wrong with an agent: `effect-acp/src/errors.ts`.

use serde_json::Value;
use talia_provider::failure::ProcessExited;

pub const AUTH_REQUIRED: i64 = -32000;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL_ERROR: i64 = -32603;

#[derive(Debug, Clone, thiserror::Error)]
pub enum AcpError {
    /// The agent answered with an error, or the client refused to ask.
    #[error("{message}")]
    Request {
        code: i64,
        message: String,
        data: Option<Value>,
    },
    #[error("Failed to spawn ACP process for command: {command}")]
    Spawn { command: String, detail: String },
    #[error("ACP process exited{how}{stderr}")]
    Exited { how: String, stderr: String },
    #[error("ACP input stream ended.")]
    Ended,
    /// The client does not run the agent like this, in words for the user.
    #[error("{0}")]
    Refused(String),
    #[error("The agent sent a protocol line that is too large.")]
    LineTooLong,
    /// The client gave up on the agent.
    #[error("ACP transport operation failed for method {method}: {detail}.")]
    Transport { method: String, detail: String },
}

/// What an [`AcpError::Exited`] says to a person: the status, never the output.
/// `how` and `stderr` are as `Connection` writes them.
pub(crate) fn exited(how: &str, stderr: String) -> ProcessExited {
    let code = how.strip_prefix(" with code ");
    let signal = how.strip_prefix(" after signal ");
    ProcessExited {
        code: code.and_then(|code| code.parse().ok()),
        signal: signal.and_then(|signal| signal.parse().ok().map(signal_name)),
        stderr: Some(stderr),
    }
}

/// A Mac numbers this one otherwise.
const SIGBUS: i32 = if cfg!(target_os = "macos") { 10 } else { 7 };

/// The name Node gives a signal; a number that has none here is left out.
fn signal_name(signal: i32) -> String {
    match signal {
        1 => "SIGHUP",
        2 => "SIGINT",
        3 => "SIGQUIT",
        4 => "SIGILL",
        6 => "SIGABRT",
        SIGBUS => "SIGBUS",
        8 => "SIGFPE",
        9 => "SIGKILL",
        11 => "SIGSEGV",
        13 => "SIGPIPE",
        14 => "SIGALRM",
        15 => "SIGTERM",
        _ => "",
    }
    .to_owned()
}

impl AcpError {
    pub fn request(code: i64, message: impl Into<String>) -> Self {
        Self::Request {
            code,
            message: message.into(),
            data: None,
        }
    }

    #[must_use]
    pub fn code(&self) -> Option<i64> {
        match self {
            Self::Request { code, .. } => Some(*code),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_status_of_an_exit_is_read_back() {
        let status = |how: &str| {
            let exited = exited(how, "a secret".to_owned());
            (exited.code, exited.signal)
        };
        assert_eq!(status(" with code 1"), (Some(1), None));
        assert_eq!(
            status(" after signal 15"),
            (None, Some("SIGTERM".to_owned()))
        );
        assert_eq!(status(""), (None, None));
    }
}
