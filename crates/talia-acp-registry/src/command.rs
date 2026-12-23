//! Runs a package manager or an unpacker to its end (`runCommand`): in a
//! process group of its own, which is ended with it, keeping at most
//! [`MOST_OUTPUT`] bytes of what it writes and the end of what it complains.
//!
//! Everything this crate runs apart from agents runs here.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process_group};
use talia_claude_cli::Env;
use talia_contracts_rpc::AcpRegistryOperationErrorReason as Reason;
use talia_prims::{Clock, timeout};
use tokio::io::{AsyncRead, AsyncReadExt as _};
use tokio::process::Command;

use crate::refusal::Refusal;

/// The most a command may write to its output.
pub const MOST_OUTPUT: usize = 1024 * 1024;
/// How much of its complaints is kept: the end, where npm and uv say why.
const COMPLAINT: usize = 1_000;

pub struct Run<'a> {
    pub program: &'a Path,
    pub args: &'a [&'a str],
    pub env: &'a Env,
    pub timeout: Duration,
    /// The most it may write; more is a failure, as half a list would mislead.
    pub most_output: usize,
    /// The reason given when it wrote more.
    pub too_much: Reason,
}

/// Ends the whole group, whatever way the run ends.
struct Group(Option<Pid>);

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            let _ = kill_process_group(pid, Signal::KILL);
        }
    }
}

fn failed(message: String) -> Refusal {
    Refusal::new(Reason::InstallFailed, message)
}

/// The first `most` bytes, and whether there was more.
async fn head(mut from: impl AsyncRead + Unpin, most: usize) -> std::io::Result<(Vec<u8>, bool)> {
    let (mut kept, mut more) = (Vec::new(), false);
    let mut chunk = vec![0_u8; 8192];
    loop {
        let read = from.read(&mut chunk).await?;
        if read == 0 {
            return Ok((kept, more));
        }
        let room = most.saturating_sub(kept.len());
        more |= read > room;
        kept.extend_from_slice(&chunk[..read.min(room)]);
    }
}

/// The last [`COMPLAINT`] characters, trimmed.
async fn tail(mut from: impl AsyncRead + Unpin) -> std::io::Result<String> {
    let mut kept = Vec::new();
    let mut chunk = vec![0_u8; 8192];
    loop {
        let read = from.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        kept.extend_from_slice(&chunk[..read]);
        // Four bytes hold any character.
        if kept.len() > 8 * COMPLAINT {
            kept.drain(..kept.len() - 4 * COMPLAINT);
        }
    }
    let text = String::from_utf8_lossy(&kept);
    let skipped = text.chars().count().saturating_sub(COMPLAINT);
    Ok(talia_prims::js::trim(&text.chars().skip(skipped).collect::<String>()).to_owned())
}

/// How a command ended.
pub struct Ended {
    /// Counted from 128 for a command that a signal ended.
    pub code: i32,
    pub output: String,
    /// The end of what it complained.
    pub complaint: String,
    /// It wrote more than was kept.
    pub more: bool,
}

/// Why a command did not end by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Broken {
    /// There is no such program.
    NotFound,
    Failed,
    TimedOut,
}

/// Runs a command in a process group of its own, which is ended with it, and
/// keeps at most `most_output` bytes of what it writes. `clock` times it.
pub async fn to_end(
    program: &Path,
    args: &[&str],
    env: &Env,
    within: Duration,
    most_output: usize,
    clock: &dyn Clock,
) -> Result<Ended, Broken> {
    to_end_in(program, args, env, None, within, most_output, clock).await
}

/// [`to_end`] in a folder of the caller's choosing.
pub async fn to_end_in(
    program: &Path,
    args: &[&str],
    env: &Env,
    cwd: Option<&Path>,
    within: Duration,
    most_output: usize,
    clock: &dyn Clock,
) -> Result<Ended, Broken> {
    let mut command = Command::new(program);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let mut child = command
        .args(args)
        .env_clear()
        .envs(env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => Broken::NotFound,
            _ => Broken::Failed,
        })?;
    let pid = child.id().and_then(|id| i32::try_from(id).ok());
    let _group = Group(pid.and_then(Pid::from_raw));
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return Err(Broken::Failed);
    };
    let done = async { tokio::try_join!(head(stdout, most_output), tail(stderr), child.wait()) };
    let ((output, more), complaint, status) = timeout(clock, within, done)
        .await
        .ok_or(Broken::TimedOut)?
        .map_err(|_| Broken::Failed)?;
    // A command ended by a signal has no code; upstream counts it from 128.
    let code = status.code().unwrap_or_else(|| {
        use std::os::unix::process::ExitStatusExt as _;
        status.signal().map_or(1, |signal| 128 + signal)
    });
    Ok(Ended {
        code,
        output: String::from_utf8_lossy(&output).into_owned(),
        complaint,
        more,
    })
}

impl Run<'_> {
    /// Its output. `clock` times it.
    pub async fn output(&self, clock: &dyn Clock) -> Result<String, Refusal> {
        let name = self.program.display();
        let ended = to_end(
            self.program,
            self.args,
            self.env,
            self.timeout,
            self.most_output,
            clock,
        );
        let ended = ended.await.map_err(|broken| match broken {
            Broken::TimedOut => failed(format!(
                "Timed out running ACP Registry install command '{name}'."
            )),
            Broken::NotFound | Broken::Failed => failed(format!(
                "Could not run ACP Registry install command '{name}'."
            )),
        })?;
        let (code, complaint) = (ended.code, &ended.complaint);
        if code != 0 {
            return Err(failed(format!(
                "ACP Registry install command '{name}' exited with code {code}: {complaint}"
            )));
        }
        if ended.more {
            return Err(Refusal::new(
                self.too_much,
                format!(
                    "ACP Registry install command '{name}' produced more output than expected."
                ),
            ));
        }
        Ok(ended.output)
    }
}
