//! The one long-running `ssh` of a host: it holds the loopback ports that are
//! forwarded to the hub and the agent daemon, and nothing else.

use std::io;
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, BufReader};
use tokio::process::Command;
use tokio::sync::{oneshot, watch};
use tokio_util::sync::CancellationToken;

use crate::env::HostEnv;
use crate::process::terminate;

use super::command::Target;

/// What the far side prints once `ssh` holds every forwarded port.
const HELD: &str = "t3-device-forwards-held";

const HELD_TIMEOUT: Duration = Duration::from_secs(15);
const KILL_AFTER: Duration = Duration::from_secs(2);
const STDERR_KEPT: usize = 2_000;

/// A loopback port here and the port on the host it leads to.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Port {
    pub(crate) here: u16,
    pub(crate) there: u16,
}

/// The arguments upstream forwards ports with.
pub(crate) fn forward_args(target: &Target, ports: &[Port]) -> Vec<String> {
    let mut args = target.base_args();
    args.extend(target.identity_args());
    args.extend(
        [
            "-o",
            "ExitOnForwardFailure=yes",
            // A user's config could clear the -L forwards, which ssh would then
            // never bind while still running the command that prints the
            // marker.
            "-o",
            "ClearAllForwardings=no",
            // Multiplexed clients exit after handing forwards to the master;
            // this connection is our own.
            "-o",
            "ControlMaster=no",
            "-o",
            "ControlPath=none",
            "-o",
            "ControlPersist=no",
            "-o",
            "ServerAliveInterval=10",
            "-o",
            "ServerAliveCountMax=3",
            "-T",
        ]
        .map(str::to_owned),
    );
    for port in ports {
        args.push("-L".to_owned());
        args.push(format!("127.0.0.1:{}:127.0.0.1:{}", port.here, port.there));
    }
    args.push(target.destination.clone());
    // The server holds the only write end of this stdin, so when it goes for any
    // reason the remote `cat` sees its end and `ssh` leaves once its forwarded
    // connections close, instead of being orphaned.
    args.extend(
        [
            "sh",
            "-c",
            &super::probe::quote(&format!("echo {HELD}; exec cat >/dev/null")),
        ]
        .map(str::to_owned),
    );
    args
}

pub(crate) struct Forward {
    cancel: CancellationToken,
    exited: watch::Receiver<bool>,
    stderr: Arc<Mutex<String>>,
}

fn text(stderr: &Mutex<String>) -> String {
    stderr
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

impl Forward {
    /// Starts `ssh`. The receiver answers once it holds the ports, and ends
    /// without an answer when it cannot.
    pub(crate) fn start(
        env: &HostEnv,
        args: &[String],
    ) -> io::Result<(Self, oneshot::Receiver<()>)> {
        let program = env
            .which("ssh")
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        let mut child = Command::new(program)
            .args(args)
            .env_clear()
            .envs(&env.vars)
            .current_dir(&env.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let pid = child.id().map(i64::from);
        let stdin = child.stdin.take();
        let (held, holding) = oneshot::channel();
        if let Some(out) = child.stdout.take() {
            tokio::spawn(async move {
                let mut lines = BufReader::new(out).lines();
                let mut held = Some(held);
                // Read to the end, so that nothing fills the pipe.
                while let Ok(Some(line)) = lines.next_line().await {
                    if line == HELD
                        && let Some(held) = held.take()
                    {
                        let _ = held.send(());
                    }
                }
            });
        }
        let stderr = Arc::new(Mutex::new(String::new()));
        if let Some(mut err) = child.stderr.take() {
            let stderr = stderr.clone();
            tokio::spawn(async move {
                let mut buffer = [0; 1024];
                while let Ok(read @ 1..) = err.read(&mut buffer).await {
                    let mut kept = stderr.lock().unwrap_or_else(PoisonError::into_inner);
                    kept.push_str(&String::from_utf8_lossy(&buffer[..read]));
                    let extra = kept.chars().count().saturating_sub(STDERR_KEPT);
                    if let Some((at, _)) = kept.char_indices().nth(extra) {
                        kept.drain(..at);
                    }
                }
            });
        }
        let cancel = CancellationToken::new();
        let (ended, exited) = watch::channel(false);
        let cancelled = cancel.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = child.wait() => {}
                () = cancelled.cancelled() => {
                    if let Some(pid) = pid {
                        terminate(pid);
                    }
                    if tokio::time::timeout(KILL_AFTER, child.wait()).await.is_err() {
                        let _ = child.kill().await;
                    }
                }
            }
            drop(stdin);
            ended.send_replace(true);
        });
        Ok((
            Self {
                cancel,
                exited,
                stderr,
            },
            holding,
        ))
    }

    /// Whether `ssh` confirmed the ports in time.
    pub(crate) async fn confirmed(holding: oneshot::Receiver<()>) -> bool {
        matches!(
            tokio::time::timeout(HELD_TIMEOUT, holding).await,
            Ok(Ok(()))
        )
    }

    pub(crate) fn is_running(&self) -> bool {
        !*self.exited.borrow()
    }

    pub(crate) fn exited(&self) -> watch::Receiver<bool> {
        self.exited.clone()
    }

    pub(crate) fn stderr(&self) -> String {
        text(&self.stderr)
    }

    pub(crate) async fn close(&self) {
        self.cancel.cancel();
        let mut exited = self.exited.clone();
        let _ = exited.wait_for(|done| *done).await;
    }
}

impl Drop for Forward {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
