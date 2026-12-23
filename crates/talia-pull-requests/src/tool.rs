//! A forge's program, run as upstream's `VcsProcess` runs one: it leads a
//! process group of its own, which is ended whole when the time is up or the
//! request is dropped, and its output is limited while it is read.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::time::Duration;

use talia_git::{Env, Output, OutputMode, RunError, Spec, run};
use talia_prims::Clock;
use tokio_util::sync::CancellationToken;

/// Why a program gave no answer.
#[derive(Debug)]
pub(crate) enum Unrun {
    /// There is no such program.
    Missing,
    /// It printed more than it may.
    TooMuch,
    /// It could not be started.
    Unstarted,
    /// It did not end in time, or its output was lost.
    Failed,
}

pub(crate) struct Tool<'a> {
    pub(crate) program: &'a str,
    pub(crate) args: Vec<OsString>,
    pub(crate) env: &'a HashMap<String, String>,
    /// Set over `env`.
    pub(crate) set: &'a [(&'a str, &'a str)],
    pub(crate) cwd: &'a str,
    /// Without it standard input is closed.
    pub(crate) stdin: Option<&'a str>,
    pub(crate) timeout: Duration,
    /// Of each of the two streams.
    pub(crate) max_bytes: usize,
}

impl Tool<'_> {
    pub(crate) async fn run(self, clock: &dyn Clock) -> Result<Output, Unrun> {
        self.ran(clock, OutputMode::Error).await
    }

    /// As [`Tool::run`], keeping the start of a stream that is over the limit.
    pub(crate) async fn run_cut(self, clock: &dyn Clock) -> Result<Output, Unrun> {
        self.ran(clock, OutputMode::Truncate).await
    }

    async fn ran(self, clock: &dyn Clock, output_mode: OutputMode) -> Result<Output, Unrun> {
        let mut env: Env = self
            .env
            .iter()
            .map(|(name, value)| (name.into(), value.into()))
            .collect();
        for (name, value) in self.set {
            env.insert(name.into(), value.into());
        }
        let never = CancellationToken::new();
        let spec = Spec {
            program: Path::new(self.program),
            args: &self.args,
            env: &env,
            cwd: Some(Path::new(self.cwd)),
            stdin: self.stdin.map(str::as_bytes),
            // The injected clock limits it: a dropped run ends its group.
            timeout: None,
            max_output_bytes: self.max_bytes,
            output_mode,
            truncated_marker: "",
            stop_at_limit: false,
            cancel: &never,
            on_stdout: None,
            on_stderr: None,
            on_spawn: None,
        };
        let done = talia_prims::timeout(clock, self.timeout, run(spec)).await;
        done.ok_or(Unrun::Failed)?.map_err(|error| match error {
            RunError::Spawn(error) if error.kind() == io::ErrorKind::NotFound => Unrun::Missing,
            RunError::Spawn(_) => Unrun::Unstarted,
            RunError::OutputLimit { .. } => Unrun::TooMuch,
            _ => Unrun::Failed,
        })
    }
}
