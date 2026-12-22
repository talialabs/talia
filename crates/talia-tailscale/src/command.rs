//! One call of the program.

use std::path::Path;
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use talia_prims::Clock;

/// What the program's complaint says, so that a log holds no more of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Diagnostic {
    NoExistingHandler,
    NotLoggedIn,
    NotRunning,
    PermissionDenied,
    UnsupportedTarget,
    Unknown,
}

impl Diagnostic {
    /// `TailscaleStderrDiagnostic`.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::NoExistingHandler => "no-existing-handler",
            Self::NotLoggedIn => "not-logged-in",
            Self::NotRunning => "not-running",
            Self::PermissionDenied => "permission-denied",
            Self::UnsupportedTarget => "unsupported-target",
            Self::Unknown => "unknown",
        }
    }

    /// `stderrDiagnosticOf`: nothing for an empty complaint.
    #[must_use]
    pub fn of(stderr: &str) -> Option<Self> {
        static PATTERNS: LazyLock<Vec<(Regex, Diagnostic)>> = LazyLock::new(|| {
            [
                (r"(?i)handler does not exist", Diagnostic::NoExistingHandler),
                (
                    r"(?i)not logged in|logged out|needs? login",
                    Diagnostic::NotLoggedIn,
                ),
                (
                    r"(?i)doesn't appear to be running|tailscaled\.service not running|tailscale is stopped|tailscaled: the system cannot find the file specified|failed to connect to local tailscale[\s\S]*(connection refused|no such file or directory|cannot find the file)",
                    Diagnostic::NotRunning,
                ),
                (
                    r"(?i)permission denied|access denied|must be root|operation not permitted",
                    Diagnostic::PermissionDenied,
                ),
                (
                    r"(?i)doesn't support connecting to remote destinations",
                    Diagnostic::UnsupportedTarget,
                ),
            ]
            .into_iter()
            .filter_map(|(pattern, found)| Some((Regex::new(pattern).ok()?, found)))
            .collect()
        });
        if talia_prims::js::trim(stderr).is_empty() {
            return None;
        }
        let found = PATTERNS
            .iter()
            .find(|(pattern, _)| pattern.is_match(stderr));
        Some(found.map_or(Self::Unknown, |(_, found)| *found))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Failed to spawn tailscale {subcommand}.")]
    Spawn {
        subcommand: &'static str,
        source: std::io::Error,
    },
    #[error("tailscale {subcommand} exited with code {code}.")]
    Exit {
        subcommand: &'static str,
        code: i32,
        diagnostic: Option<Diagnostic>,
    },
    #[error("tailscale {subcommand} timed out after {}ms.", limit.as_millis())]
    Timeout {
        subcommand: &'static str,
        limit: Duration,
    },
    #[error("Failed to decode tailscale status JSON.")]
    Status,
    #[error(
        "Tailscale Serve needs HTTPS enabled on the tailnet. Enable HTTPS certificates at \
         https://login.tailscale.com/admin/dns."
    )]
    HttpsDisabled,
}

impl Error {
    /// What a log line says of it.
    #[must_use]
    pub fn diagnostic(&self) -> Option<Diagnostic> {
        match self {
            Self::Exit { diagnostic, .. } => *diagnostic,
            _ => None,
        }
    }
}

/// The program's output when it ends with 0 in time; it is killed otherwise.
pub(crate) async fn run(
    clock: &dyn Clock,
    program: &Path,
    subcommand: &'static str,
    arguments: &[String],
    limit: Duration,
) -> Result<String, Error> {
    let call = tokio::process::Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = talia_prims::timeout(clock, limit, call)
        .await
        .ok_or(Error::Timeout { subcommand, limit })?
        .map_err(|source| Error::Spawn { subcommand, source })?;
    if !output.status.success() {
        return Err(Error::Exit {
            subcommand,
            // A signal has no code.
            code: output.status.code().unwrap_or(-1),
            diagnostic: Diagnostic::of(&String::from_utf8_lossy(&output.stderr)),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}
