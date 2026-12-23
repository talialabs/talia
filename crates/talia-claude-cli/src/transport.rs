//! The seam between a query and the thing it talks to: a real process
//! ([`crate::process::ProcessSpawner`]) or a script
//! ([`crate::fake::ScriptedSpawner`]).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::command::Command;
use crate::error::Error;
use crate::handlers::StderrHandler;

/// How a process ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExitStatus {
    pub code: Option<i32>,
    /// The signal number that ended it.
    pub signal: Option<i32>,
}

impl ExitStatus {
    pub const SUCCESS: Self = Self {
        code: Some(0),
        signal: None,
    };

    pub fn success(self) -> bool {
        self.code == Some(0)
    }

    /// The SDK's words for a failed exit, without the stderr tail.
    pub fn describe(self) -> String {
        match (self.code, self.signal) {
            (Some(code), _) => format!("Claude Code process exited with code {code}"),
            (None, Some(signal)) => format!(
                "Claude Code process terminated by signal {}",
                signal_name(signal)
            ),
            (None, None) => "Claude Code process exited".to_owned(),
        }
    }
}

/// The name Node gives a signal number.
fn signal_name(signal: i32) -> String {
    let name = match signal {
        1 => "SIGHUP",
        2 => "SIGINT",
        3 => "SIGQUIT",
        4 => "SIGILL",
        6 => "SIGABRT",
        8 => "SIGFPE",
        9 => "SIGKILL",
        11 => "SIGSEGV",
        13 => "SIGPIPE",
        14 => "SIGALRM",
        15 => "SIGTERM",
        other => return format!("{other}"),
    };
    name.to_owned()
}

/// The running side of a spawned CLI.
#[async_trait]
pub trait ProcessControl: Send + Sync {
    /// The process id, when there is a process.
    fn pid(&self) -> Option<u32>;
    /// `SIGTERM` to the CLI.
    fn terminate(&self);
    /// `SIGKILL` to the CLI and everything it started.
    fn kill(&self);
    /// Waits for the CLI to exit. Callable any number of times.
    async fn wait(&self) -> ExitStatus;
    /// Completes when the CLI has ended and what it left in its group is
    /// killed. Holds nothing, so that a query nobody has any more still ends.
    ///
    /// What waits for it then ends the scope of the CLI: something that wraps
    /// a control has to pass it on.
    fn gone(&self) -> Pin<Box<dyn Future<Output = ()> + Send>>;
    /// The end of stderr, at most 2048 characters. Waits briefly for stderr to
    /// close once the process has exited.
    async fn stderr_tail(&self) -> String;
}

/// A started CLI: its stdin, stdout and controls.
pub struct Connection {
    pub stdin: Box<dyn AsyncWrite + Send + Unpin>,
    pub stdout: Box<dyn AsyncRead + Send + Unpin>,
    pub control: Arc<dyn ProcessControl>,
}

/// Starts the CLI for a query.
pub trait Spawner: Send + Sync {
    fn spawn(
        &self,
        command: &Command,
        stderr: Option<Arc<dyn StderrHandler>>,
    ) -> Result<Connection, Error>;
}

/// After stdin closes, how long the CLI has before `SIGTERM`.
pub const TERMINATE_AFTER: Duration = Duration::from_secs(2);
/// After `SIGTERM`, how long before `SIGKILL`.
pub const KILL_AFTER: Duration = Duration::from_secs(5);
/// The stderr kept for errors.
pub const STDERR_TAIL: usize = 2048;

/// Keeps the last [`STDERR_TAIL`] characters.
pub(crate) fn append_tail(tail: &mut String, chunk: &str) {
    tail.push_str(chunk);
    let excess = tail.chars().count().saturating_sub(STDERR_TAIL);
    if excess > 0 {
        let cut = tail.char_indices().nth(excess).map_or(0, |(at, _)| at);
        tail.drain(..cut);
    }
}
