//! What a server leaves where others can see it: its record in the data
//! folder, its lock, its log and its process.

use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rustix::io::Errno;
use rustix::process::{Pid, test_kill_process};
use serde::Deserialize;
use talia_prims::timeout;
use talia_store::{StateDir, is_owner_lock_held};

use crate::{Around, Install, Refused};

/// `server-runtime.json`, as far as it is needed here.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Running {
    pub pid: u32,
    pub port: u16,
    pub origin: String,
    pub started_at: String,
    /// Missing for the usual one, which is this machine alone.
    host: Option<String>,
    /// `--lan`.
    #[serde(default)]
    pub private_network_only: bool,
}

/// Whether others than this machine reach a server with this `--host`.
pub fn is_open(host: &str) -> bool {
    let address = host.parse::<std::net::IpAddr>();
    host != "localhost" && !address.is_ok_and(|address| address.is_loopback())
}

impl Running {
    pub fn host(&self) -> &str {
        self.host.as_deref().unwrap_or("127.0.0.1")
    }

    pub fn is_open(&self) -> bool {
        self.private_network_only || is_open(self.host())
    }

    /// Whether it lets those in that `options` say.
    pub fn serves(&self, options: &Install) -> bool {
        self.private_network_only == options.lan && (options.lan || self.host() == options.host)
    }

    /// Who can connect to it, as a sentence.
    pub fn access(&self) -> String {
        if self.private_network_only {
            "Other devices on your local network and tailnet can connect to it (--lan).".to_owned()
        } else if self.is_open() {
            format!("Other devices can connect to it (--host {}).", self.host())
        } else {
            "Only this machine can connect to it.".to_owned()
        }
    }

    /// One that is not the service's.
    pub fn by_hand(&self) -> String {
        format!(
            "One that was started by hand runs: process {}, {}, since {}. {}\n",
            self.pid,
            self.origin,
            self.started_at,
            self.access()
        )
    }
}

/// The server that has this folder now, whoever started it.
pub fn running(base_dir: &Path) -> Result<Option<Running>, Refused> {
    let Some(running) = record(base_dir) else {
        return Ok(None);
    };
    Ok(has_owner(base_dir)?.then_some(running))
}

fn state_dir(base_dir: &Path) -> PathBuf {
    base_dir.join("userdata")
}

pub fn state(base_dir: &Path) -> StateDir {
    StateDir::new(state_dir(base_dir))
}

pub fn log_file(base_dir: &Path) -> PathBuf {
    state_dir(base_dir).join("logs/talia.log")
}

/// The record that the server of this folder has written. One that was killed
/// leaves it, and then it says nothing.
pub fn record(base_dir: &Path) -> Option<Running> {
    let text = std::fs::read_to_string(state_dir(base_dir).join("server-runtime.json")).ok()?;
    let running: Running = talia_json::from_str(&text).ok()?;
    lives(running.pid).then_some(running)
}

/// What the last server of this folder that was ready has left. Another text
/// later means that one was ready since, so that somebody can have used it,
/// whether it runs or not.
pub fn last_ready(base_dir: &Path) -> [Option<String>; 2] {
    // The first is there for good. A version from before it has only the
    // second, which it removes when it is stopped.
    ["last-ready", "server-runtime.json"]
        .map(|name| std::fs::read_to_string(state_dir(base_dir).join(name)).ok())
}

/// `before`: what [`last_ready`] was.
pub fn was_ready(base_dir: &Path, before: &[Option<String>; 2]) -> bool {
    let now = last_ready(base_dir);
    now.iter()
        .zip(before)
        .any(|(now, before)| now.is_some() && now != before)
}

pub(crate) fn lives(pid: u32) -> bool {
    let pid = i32::try_from(pid).ok().and_then(Pid::from_raw);
    // One of another user is there, too.
    pid.is_some_and(|pid| test_kill_process(pid) != Err(Errno::SRCH))
}

/// Whether some server has the folder.
pub fn has_owner(base_dir: &Path) -> Result<bool, Refused> {
    is_owner_lock_held(&state(base_dir)).map_err(|error| {
        Refused(format!(
            "Could not see whether {} is in use: {error}",
            base_dir.display()
        ))
    })
}

/// Whether the server takes connections.
pub async fn answers(around: &Around, running: &Running) -> bool {
    let address = running.origin.trim_start_matches("http://");
    let connect = tokio::net::TcpStream::connect(address);
    let connected = timeout(&*around.clock, Duration::from_secs(3), connect).await;
    matches!(connected, Some(Ok(_)))
}

fn tail_of_log(base_dir: &Path) -> String {
    const TAIL: u64 = 64 * 1024;
    let read = || -> std::io::Result<Vec<u8>> {
        let mut file = std::fs::File::open(log_file(base_dir))?;
        let length = file.metadata()?.len();
        file.seek(SeekFrom::Start(length.saturating_sub(TAIL)))?;
        let mut tail = Vec::new();
        file.read_to_end(&mut tail)?;
        Ok(tail)
    };
    String::from_utf8_lossy(&read().unwrap_or_default()).into_owned()
}

/// The last errors in the log, from `since` on if that is given.
pub fn last_errors(base_dir: &Path, since: Option<&str>) -> Vec<String> {
    let tail = tail_of_log(base_dir);
    let mut errors: Vec<String> = tail
        .lines()
        .filter_map(|line| {
            let (time, rest) = line.split_once(' ')?;
            let message = rest.trim_start().strip_prefix("ERROR ")?;
            // Both are UTC in one form, where the order of text is that of time.
            since
                .is_none_or(|since| time >= since)
                .then(|| message.to_owned())
        })
        .collect();
    // Each try to start says the same.
    errors.dedup();
    errors.split_off(errors.len().saturating_sub(3))
}

/// What a process is called with, a blank between the words. Empty: it cannot be
/// told.
pub(crate) fn words_of(pid: u32) -> String {
    let said = if cfg!(target_os = "macos") {
        let ask = ["-ww", "-o", "command=", "-p", &pid.to_string()];
        let ran = std::process::Command::new("/bin/ps").args(ask).output();
        ran.map(|ran| ran.stdout)
    } else {
        std::fs::read(format!("/proc/{pid}/cmdline"))
    };
    String::from_utf8_lossy(&said.unwrap_or_default()).replace('\0', " ")
}

/// The program a process runs, links resolved.
#[cfg(target_os = "macos")]
pub fn program_of(pid: u32) -> Option<PathBuf> {
    // `ps` says the path it was started by, which can lead elsewhere by now.
    let ask = ["-a", "-p", &pid.to_string(), "-d", "txt", "-Fn"];
    let ran = std::process::Command::new("/usr/sbin/lsof")
        .args(ask)
        .output();
    let said = String::from_utf8(ran.ok()?.stdout).ok()?;
    // The first is the program, the others are libraries.
    let program = said.lines().find_map(|line| line.strip_prefix('n'))?;
    Some(program.into())
}

/// The program a process runs, links resolved.
#[cfg(not(target_os = "macos"))]
pub fn program_of(pid: u32) -> Option<PathBuf> {
    let program = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    let text = program.to_str()?;
    Some(text.strip_suffix(" (deleted)").unwrap_or(text).into())
}
