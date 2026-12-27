//! What a server leaves where others can see it: its record in the data
//! folder, its lock, its log and its process.

use std::ffi::OsStr;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::os::unix::ffi::OsStrExt as _;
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
    /// `--tailscale-serve`: the https port it is to be published at.
    #[serde(default)]
    pub tailscale_serve_port: Option<u16>,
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

/// Whether the process is there and has not ended.
pub(crate) fn lives(pid: u32) -> bool {
    let id = i32::try_from(pid).ok().and_then(Pid::from_raw);
    // One of another user is there, too.
    id.is_some_and(|id| test_kill_process(id) != Err(Errno::SRCH)) && !is_left_over(pid)
}

/// Linux keeps the number of a process that ended until its parent has asked how.
/// In a container the first process may never ask.
fn is_left_over(pid: u32) -> bool {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    // The state is behind the name, which can have anything in it.
    let state = stat.rsplit_once(')').map(|(_, rest)| rest.trim_start());
    state.is_some_and(|state| state.starts_with(['Z', 'X']))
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

/// Whether the process is a server that an app's script, or an update after it,
/// started with this data: another talia can have the number by now. The same
/// folder can be written in two ways, as where `HOME` ends in a slash.
pub(crate) fn serves(pid: u32, base_dir: &Path) -> bool {
    if cfg!(target_os = "macos") {
        let ask = ["-ww", "-o", "command=", "-p", &pid.to_string()];
        // Without it `ps` writes letters outside of ASCII in a way of its own.
        let ran = std::process::Command::new("/bin/ps")
            .args(ask)
            .env("LC_ALL", "en_US.UTF-8")
            .output();
        let said = ran.map(|ran| ran.stdout).unwrap_or_default();
        return line_serves(&String::from_utf8_lossy(&said), base_dir);
    }
    let said = std::fs::read(format!("/proc/{pid}/cmdline"));
    words_serve(&said.unwrap_or_default(), base_dir)
}

fn words_serve(said: &[u8], base_dir: &Path) -> bool {
    let words: Vec<&[u8]> = said.split(|byte| *byte == 0).collect();
    words.windows(3).any(|words| {
        let folder = Path::new(OsStr::from_bytes(words[2]));
        words[0] == b"serve" && words[1] == b"--base-dir" && folder == base_dir
    })
}

/// The same of one line, where a blank can also be in the folder's name: another
/// option follows, or nothing.
fn line_serves(said: &str, base_dir: &Path) -> bool {
    let one_slash = |text: &str| {
        let mut last = None;
        let is_new = |ch: &char| last.replace(*ch) != Some('/') || *ch != '/';
        text.chars().filter(is_new).collect::<String>()
    };
    let words = one_slash(&format!("serve --base-dir {}", base_dir.display()));
    let said = one_slash(said.trim_end());
    said.ends_with(&words) || said.contains(&format!("{words} --"))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn a_process_that_ended_does_not_live_before_its_parent_has_asked() {
        use rustix::process::{WaitId, WaitIdOptions, waitid};

        let mut child = std::process::Command::new("cat")
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let pid = child.id();
        assert!(lives(pid));
        drop(child.stdin.take());
        // Its end, without taking it away.
        let id = WaitId::Pid(Pid::from_child(&child));
        waitid(id, WaitIdOptions::EXITED | WaitIdOptions::NOWAIT).unwrap();
        assert!(!lives(pid));
        child.wait().unwrap();
        assert!(!lives(pid));
    }

    #[test]
    fn a_server_is_known_by_its_folder_however_that_is_written() {
        for (base, folder, fits) in [
            ("/home/u/.talia", "/home/u/.talia", true),
            ("/home/u/.talia", "/home/u//.talia", true),
            ("/home/u//.talia", "/home/u/.talia", true),
            ("/home/some body/.talia", "/home/some body//.talia", true),
            ("/home/ü/.talia", "/home/ü/.talia", true),
            ("/home/u/.talia", "/home/u/.talia-2", false),
            ("/home/u/.talia", "/home/u/.talia 2", false),
            ("/home/u/.talia", "/home/u/.talia/2", false),
            ("/home/u/.talia", "/srv/home/u/.talia", false),
        ] {
            let base = Path::new(base);
            for rest in [" --host 127.0.0.1", ""] {
                let line = format!("/x/talia serve --base-dir {folder}{rest}\n");
                assert_eq!(line_serves(&line, base), fits, "{line}");
                let rest = rest.replace(' ', "\0");
                let words = format!("/x/talia\0serve\0--base-dir\0{folder}{rest}\0");
                assert_eq!(words_serve(words.as_bytes(), base), fits, "{words:?}");
            }
        }
        assert!(!words_serve(
            b"/x/talia\0status\0",
            Path::new("/home/u/.talia")
        ));
        assert!(!words_serve(b"", Path::new("/home/u/.talia")));
    }
}
