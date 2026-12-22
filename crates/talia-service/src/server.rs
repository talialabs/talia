//! What a server leaves where others can see it: its record in the data
//! folder, its lock, its log and its process.

use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use talia_prims::timeout;
use talia_store::{StateDir, is_owner_lock_held};

use crate::{Around, Refused};

/// `server-runtime.json`, as far as it is needed here.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Running {
    pub pid: u32,
    pub port: u16,
    pub origin: String,
    pub started_at: String,
}

fn state_dir(base_dir: &Path) -> PathBuf {
    base_dir.join("userdata")
}

pub fn log_file(base_dir: &Path) -> PathBuf {
    state_dir(base_dir).join("logs/talia.log")
}

/// The record that the server of this folder has written. One that was killed
/// leaves it, and then it says nothing.
pub fn record(base_dir: &Path) -> Option<Running> {
    let text = std::fs::read_to_string(state_dir(base_dir).join("server-runtime.json")).ok()?;
    let running: Running = talia_json::from_str(&text).ok()?;
    let lives = Path::new("/proc").join(running.pid.to_string()).exists();
    lives.then_some(running)
}

/// Whether some server has the folder.
pub fn has_owner(base_dir: &Path) -> Result<bool, Refused> {
    is_owner_lock_held(&StateDir::new(state_dir(base_dir))).map_err(|error| {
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

/// The last errors in the log, from `since` on if that is given.
pub fn last_errors(base_dir: &Path, since: Option<&str>) -> Vec<String> {
    const TAIL: u64 = 64 * 1024;
    let read = || -> std::io::Result<Vec<u8>> {
        let mut file = std::fs::File::open(log_file(base_dir))?;
        let length = file.metadata()?.len();
        file.seek(SeekFrom::Start(length.saturating_sub(TAIL)))?;
        let mut tail = Vec::new();
        file.read_to_end(&mut tail)?;
        Ok(tail)
    };
    let tail = read().unwrap_or_default();
    let tail = String::from_utf8_lossy(&tail);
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

/// The program a process runs, links resolved. Only Linux says.
pub fn program_of(pid: u32) -> Option<PathBuf> {
    let program = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    let text = program.to_str()?;
    Some(text.strip_suffix(" (deleted)").unwrap_or(text).into())
}
