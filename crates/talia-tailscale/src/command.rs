//! One call of the program.

use std::path::Path;
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use rustix::process::{Pid, Signal, kill_process_group};
use talia_prims::Clock;
use tokio::io::AsyncReadExt as _;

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
    /// A route of this server's is among those of the port, but not which of
    /// them sits under the machine's name.
    #[error("Could not tell which route is under this machine's name: tailscale status failed.")]
    Unnamed,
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

/// `killSignal: "SIGTERM"`, `forceKillAfter: "500 millis"`.
const FORCE_KILL_AFTER: Duration = Duration::from_millis(500);

/// The program and whatever it started, which share a group of their own. A
/// `tailscale` on `PATH` can be a script that starts the real one: were that
/// left alive, it could still publish a route long after this call gave up.
/// Dropped while armed, the whole group is killed.
struct Group(Option<Pid>);

impl Group {
    fn signal(&self, signal: Signal) {
        if let Some(leader) = self.0 {
            // A group with nobody left in it is not an error.
            let _ = kill_process_group(leader, signal);
        }
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        self.signal(Signal::KILL);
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
    let failed = |source| Error::Spawn { subcommand, source };
    let mut child = tokio::process::Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Of its own, so that a Ctrl+C at talia's terminal does not cut it.
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .map_err(failed)?;
    let leader = child
        .id()
        .and_then(|id| Pid::from_raw(i32::try_from(id).ok()?));
    let mut group = Group(leader);
    let pipes = (child.stdout.take(), child.stderr.take());
    let (Some(mut stdout), Some(mut stderr)) = pipes else {
        return Err(failed(std::io::Error::other("the program has no pipes")));
    };
    let finished = async {
        let (mut output, mut complaint) = (Vec::new(), Vec::new());
        let (status, read, told) = tokio::join!(
            child.wait(),
            stdout.read_to_end(&mut output),
            stderr.read_to_end(&mut complaint),
        );
        read?;
        told?;
        Ok::<_, std::io::Error>((status?, output, complaint))
    };
    let Some(finished) = talia_prims::timeout(clock, limit, finished).await else {
        group.signal(Signal::TERM);
        // What ignores that is killed; the group goes either way.
        let _ = talia_prims::timeout(clock, FORCE_KILL_AFTER, child.wait()).await;
        group.signal(Signal::KILL);
        let _ = child.wait().await;
        group.0 = None;
        return Err(Error::Timeout { subcommand, limit });
    };
    let (status, output, complaint) = finished.map_err(failed)?;
    group.0 = None;
    if !status.success() {
        return Err(Error::Exit {
            subcommand,
            // A signal has no code.
            code: status.code().unwrap_or(-1),
            diagnostic: Diagnostic::of(&String::from_utf8_lossy(&complaint)),
        });
    }
    Ok(String::from_utf8_lossy(&output).into_owned())
}
