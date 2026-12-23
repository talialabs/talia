//! The command-line tools a git host's tracker runs (`glab`): the server runs
//! them (`VcsProcess.ts`), a test answers them itself.

use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

pub struct Call {
    pub program: &'static str,
    pub args: Vec<String>,
    pub cwd: String,
    /// Set over the server's own environment.
    pub env: Vec<(&'static str, String)>,
    pub stdin: Option<String>,
    pub timeout: Duration,
    /// Where stdout is cut.
    pub max_output: usize,
}

pub struct Output {
    pub stdout: String,
    pub truncated: bool,
}

/// Why a call has no output. What it printed is only read to tell the reason,
/// and goes nowhere else.
pub enum Failure {
    /// It could not be started.
    Missing,
    Exit {
        stderr: String,
    },
    /// It ran too long.
    TimedOut,
    /// It could not be written to or read.
    Broken,
}

#[async_trait]
pub trait Tools: Send + Sync + 'static {
    async fn run(&self, call: Call) -> Result<Output, Failure>;
    /// A variable of the environment the tools get.
    fn env(&self, name: &str) -> Option<String>;
}

/// The programs on this machine.
pub struct Processes;

/// Reads to the end, keeping the first `max` bytes.
async fn capped(source: Option<impl AsyncRead + Unpin>, max: usize) -> std::io::Result<Output> {
    let mut kept = Vec::new();
    let mut truncated = false;
    if let Some(mut source) = source {
        let mut chunk = [0_u8; 8192];
        loop {
            let read = source.read(&mut chunk).await?;
            if read == 0 {
                break;
            }
            let room = max - kept.len();
            truncated |= read > room;
            kept.extend_from_slice(&chunk[..read.min(room)]);
        }
    }
    Ok(Output {
        stdout: String::from_utf8_lossy(&kept).into_owned(),
        truncated,
    })
}

#[async_trait]
impl Tools for Processes {
    async fn run(&self, call: Call) -> Result<Output, Failure> {
        let mut command = Command::new(call.program);
        command
            .args(&call.args)
            .current_dir(&call.cwd)
            .envs(call.env)
            .stdin(match call.stdin {
                Some(_) => Stdio::piped(),
                None => Stdio::null(),
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command.spawn().map_err(|_| Failure::Missing)?;
        let (input, stdin) = (child.stdin.take(), call.stdin);
        let (out, errors) = (child.stdout.take(), child.stderr.take());
        let max = call.max_output;
        let run = async {
            let write = async {
                if let (Some(mut input), Some(text)) = (input, stdin) {
                    // A tool that ends without reading it says why itself.
                    let _ = input.write_all(text.as_bytes()).await;
                }
            };
            let (out, errors, ()) = tokio::join!(capped(out, max), capped(errors, max), write);
            Ok::<_, std::io::Error>((child.wait().await?, out?, errors?))
        };
        match tokio::time::timeout(call.timeout, run).await {
            Ok(Ok((status, out, _))) if status.success() => Ok(out),
            Ok(Ok((_, _, errors))) => Err(Failure::Exit {
                stderr: errors.stdout,
            }),
            Ok(Err(_)) => Err(Failure::Broken),
            Err(_) => Err(Failure::TimedOut),
        }
    }

    fn env(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }
}
