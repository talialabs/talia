//! A long-running helper (the device hub): its output read line by line,
//! stopped with `SIGTERM` to that one process. What it started, such as an
//! emulator, is the user's and keeps running.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process, test_kill_process};
use tokio::io::{AsyncBufReadExt as _, AsyncRead, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

/// Upstream waits without end for the hub to leave. This is long enough for
/// any clean-up of its own, and lets the server stop when it hangs.
const FORCE_KILL_AFTER: Duration = Duration::from_secs(30);

/// One process by its id. Ids come from files: none but a positive one is taken,
/// as the others stand for whole groups of processes.
fn process(pid: i64) -> Option<Pid> {
    let pid = i32::try_from(pid).ok().filter(|pid| *pid > 0)?;
    Pid::from_raw(pid)
}

/// Whether a process of this id exists and may be signalled.
pub fn is_alive(pid: i64) -> bool {
    process(pid).is_some_and(|pid| test_kill_process(pid).is_ok())
}

/// Sends `SIGTERM` to one process.
pub fn terminate(pid: i64) {
    if let Some(pid) = process(pid) {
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
                    terminate(i64::from(pid));
                    if tokio::time::timeout(FORCE_KILL_AFTER, child.wait()).await.is_err() {
                        let _ = child.kill().await;
                    }
                }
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

#[cfg(test)]
mod tests {
    use super::{is_alive, process};

    #[test]
    fn only_a_positive_id_names_a_process() {
        assert!(is_alive(i64::from(std::process::id())));
        for id in [0, -1, -i64::from(std::process::id()), i64::MAX] {
            assert!(process(id).is_none(), "{id}");
            assert!(!is_alive(id), "{id}");
        }
    }
}
