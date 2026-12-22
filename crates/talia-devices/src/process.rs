//! A long-running helper (the device hub): its own process group, its output
//! read line by line, stopped with `SIGTERM` and a second later `SIGKILL`.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process, kill_process_group, test_kill_process};
use tokio::io::{AsyncBufReadExt as _, AsyncRead, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

const FORCE_KILL_AFTER: Duration = Duration::from_secs(1);

/// Whether a process of this id exists and may be signalled.
pub fn is_alive(pid: i64) -> bool {
    i32::try_from(pid)
        .ok()
        .and_then(Pid::from_raw)
        .is_some_and(|pid| test_kill_process(pid).is_ok())
}

/// Sends `SIGTERM` to one process.
pub fn terminate(pid: i64) {
    if let Some(pid) = i32::try_from(pid).ok().and_then(Pid::from_raw) {
        let _ = kill_process(pid, Signal::TERM);
    }
}

pub struct Helper {
    pub pid: u32,
    stop: CancellationToken,
    exited: watch::Receiver<bool>,
}

impl Helper {
    /// Starts `program`; every line of its output goes to the returned channel.
    pub fn start(
        program: &Path,
        args: &[String],
        env: &BTreeMap<OsString, OsString>,
        cwd: &Path,
    ) -> io::Result<(Self, mpsc::UnboundedReceiver<String>)> {
        let mut child = Command::new(program)
            .args(args)
            .env_clear()
            .envs(env)
            .current_dir(cwd)
            .process_group(0)
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let pid = child
            .id()
            .ok_or_else(|| io::Error::other("the helper ended at once"))?;
        let group = i32::try_from(pid).ok().and_then(Pid::from_raw);
        let (lines, received) = mpsc::unbounded_channel();
        if let Some(out) = child.stdout.take() {
            tokio::spawn(forward(out, lines.clone()));
        }
        if let Some(err) = child.stderr.take() {
            tokio::spawn(forward(err, lines));
        }
        let stop = CancellationToken::new();
        let (ended, exited) = watch::channel(false);
        let cancelled = stop.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = child.wait() => {}
                () = cancelled.cancelled() => {
                    if let Some(group) = group {
                        let _ = kill_process_group(group, Signal::TERM);
                    }
                    if tokio::time::timeout(FORCE_KILL_AFTER, child.wait()).await.is_err() {
                        if let Some(group) = group {
                            let _ = kill_process_group(group, Signal::KILL);
                        }
                        let _ = child.wait().await;
                    }
                }
            }
            // What the helper started goes with it.
            if let Some(group) = group {
                let _ = kill_process_group(group, Signal::TERM);
            }
            ended.send_replace(true);
        });
        Ok((Self { pid, stop, exited }, received))
    }

    pub fn is_running(&self) -> bool {
        !*self.exited.borrow()
    }

    pub async fn wait(&self) {
        let mut exited = self.exited.clone();
        let _ = exited.wait_for(|done| *done).await;
    }

    pub async fn stop(&self) {
        self.stop.cancel();
        self.wait().await;
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

async fn forward(pipe: impl AsyncRead + Unpin, lines: mpsc::UnboundedSender<String>) {
    let mut reader = BufReader::new(pipe);
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        match reader.read_until(b'\n', &mut buffer).await {
            Ok(0) | Err(_) => return,
            Ok(_) => {
                let line = String::from_utf8_lossy(&buffer).trim().to_owned();
                if !line.is_empty() {
                    let _ = lines.send(line);
                }
            }
        }
    }
}
