//! The servers talia started, written down under the state directory so that
//! the next start stops what a crash left (`OpenCodeServerLedger.ts`,
//! `RelayClientLedger.ts`). This file and `process.rs` are all of talia that
//! signals an OpenCode process. `talia-tunnel` keeps its connector here too.
//!
//! A group is signalled only while a member recorded in this state directory
//! still has its pid, start time, group and command line or `serve` arguments,
//! and only when the talia that started it is gone. So a server somebody else
//! started, and a pid that was used again, are never touched.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rustix::process::{Pid, Signal, getpgrp, kill_process_group, test_kill_process_group};
use serde::{Deserialize, Serialize};
use talia_prims::Clock;

const DIRECTORY: &str = "opencode-servers";
const STOP_POLL: Duration = Duration::from_millis(50);
const STOP_POLLS: usize = 40;

#[derive(Clone, Debug, PartialEq)]
struct Observed {
    pid: i32,
    pgid: i32,
    start_time: String,
    command: String,
    zombie: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Identity {
    pid: i32,
    start_time: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    version: u8,
    pgid: i32,
    pid: i32,
    start_time: String,
    command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    args: Option<Vec<String>>,
    port: u16,
    state_dir: String,
    owner: Identity,
}

/// `/proc/<pid>`, `None` when it is gone or not in `group`.
fn observe_proc(pid: i32, group: Option<i32>) -> Option<Observed> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let fields: Vec<&str> = stat[stat.rfind(')')? + 1..].split_whitespace().collect();
    let pgid: i32 = fields.get(2)?.parse().ok()?;
    let start_time = (*fields.get(19)?).to_owned();
    if group.is_some_and(|group| group != pgid) {
        return None;
    }
    let mut command = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    if command.last() == Some(&0) {
        command.pop();
    }
    Some(Observed {
        pid,
        pgid,
        start_time,
        command: String::from_utf8_lossy(&command).replace('\0', " "),
        zombie: fields.first() == Some(&"Z"),
    })
}

/// One line of `ps -o pid=,pgid=,stat=,lstart=,args=`.
fn parse_ps(line: &str) -> Option<Observed> {
    regex!(
        LINE,
        r"^\s*([0-9]+)\s+([0-9]+)\s+(\S+)\s+([A-Za-z]{3} [A-Za-z]{3} +[0-9]{1,2} [0-9]{2}:[0-9]{2}:[0-9]{2} [0-9]{4})\s+(.*)$"
    );
    let found = LINE.captures(line)?;
    Some(Observed {
        pid: found[1].parse().ok()?,
        pgid: found[2].parse().ok()?,
        zombie: found[3].starts_with('Z'),
        start_time: found[4].to_owned(),
        command: found[5].trim_end().to_owned(),
    })
}

/// What macOS says, which has no `/proc`.
async fn ps(selection: &[&str], clock: &dyn Clock) -> Vec<Observed> {
    let run = tokio::process::Command::new("/bin/ps")
        .args(["-ww", "-o", "pid=,pgid=,stat=,lstart=,args="])
        .args(selection)
        .env("LC_ALL", "C")
        .env("TZ", "UTC")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    match talia_prims::timeout(clock, Duration::from_secs(5), run).await {
        Some(Ok(output)) => String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(parse_ps)
            .collect(),
        _ => Vec::new(),
    }
}

/// A folder can be named in more than one way, as through a link.
async fn is_same_folder(one: &Path, other: &Path) -> bool {
    if one == other {
        return true;
    }
    let real = [
        tokio::fs::canonicalize(one).await,
        tokio::fs::canonicalize(other).await,
    ];
    matches!(real, [Ok(one), Ok(other)] if one == other)
}

/// Whether any process is left in the group.
fn group_exists(group: Pid) -> bool {
    test_kill_process_group(group) != Err(rustix::io::Errno::SRCH)
}

/// The group of an entry, if it is one that may be signalled at all.
fn signallable(pgid: i32) -> Option<Pid> {
    // `kill(-1, …)` would reach every process. A negative number is no pid at all.
    let group = Some(pgid)
        .filter(|pgid| *pgid > 1)
        .and_then(Pid::from_raw)?;
    (group != getpgrp()).then_some(group)
}

pub struct Ledger {
    state_dir: PathBuf,
    /// Where the entries are, below the state directory.
    folder: &'static str,
    /// What they are entries of, for the log.
    what: &'static str,
    clock: Arc<dyn Clock>,
}

impl Ledger {
    pub(crate) fn new(state_dir: &Path, clock: Arc<dyn Clock>) -> Self {
        Self::of(state_dir, DIRECTORY, "an OpenCode server", clock)
    }

    /// Of other processes that lead a group of their own.
    #[must_use]
    pub fn of(
        state_dir: &Path,
        folder: &'static str,
        what: &'static str,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            state_dir: state_dir.to_owned(),
            folder,
            what,
            clock,
        }
    }

    async fn observe(&self, pid: i32) -> Option<Observed> {
        if cfg!(target_os = "linux") {
            tokio::task::spawn_blocking(move || observe_proc(pid, None))
                .await
                .ok()?
        } else {
            let pid_text = pid.to_string();
            let found = ps(&["-p", &pid_text], &*self.clock).await;
            found.into_iter().find(|it| it.pid == pid)
        }
    }

    async fn observe_group(&self, pgid: i32) -> Vec<Observed> {
        if cfg!(target_os = "linux") {
            let scan = move || {
                let entries = std::fs::read_dir("/proc").into_iter().flatten().flatten();
                entries
                    .filter_map(|entry| entry.file_name().to_str()?.parse::<i32>().ok())
                    .filter_map(|pid| observe_proc(pid, Some(pgid)))
                    .collect()
            };
            tokio::task::spawn_blocking(scan).await.unwrap_or_default()
        } else {
            let mut found = ps(&["-A"], &*self.clock).await;
            found.retain(|it| it.pgid == pgid);
            found
        }
    }

    async fn owner(&self) -> Option<Identity> {
        let pid = i32::try_from(std::process::id()).ok()?;
        let observed = self.observe(pid).await?;
        Some(Identity {
            pid,
            start_time: observed.start_time,
        })
    }

    /// Writes down the server of group `pid`. The entry is for [`Self::forget`]
    /// once the group has ended.
    pub async fn track(&self, pid: u32, port: u16, args: &[String]) -> Option<PathBuf> {
        let pgid = i32::try_from(pid).ok()?;
        let group = signallable(pgid)?;
        let leader = self.observe(pgid).await;
        let members = match leader {
            Some(leader) if !leader.zombie && leader.pgid == pgid => vec![leader],
            _ => {
                let mut members = self.observe_group(pgid).await;
                members.retain(|it| !it.zombie);
                members
            }
        };
        let serve = format!(" {}", args.join(" "));
        let member = members
            .iter()
            .find(|it| it.command.ends_with(&serve))
            .or_else(|| members.first());
        let (Some(owner), Some(member)) = (self.owner().await, member) else {
            if group_exists(group) {
                tracing::warn!(
                    pid = pgid,
                    port,
                    "Could not record {}; it will keep running if this server crashes",
                    self.what
                );
            }
            return None;
        };
        let entry = Entry {
            version: 1,
            pgid,
            pid: member.pid,
            start_time: member.start_time.clone(),
            command: member.command.clone(),
            args: Some(args.to_vec()),
            port,
            state_dir: self.state_dir.display().to_string(),
            owner,
        };
        match self.write(&entry).await {
            Ok(path) => Some(path),
            Err(error) => {
                tracing::warn!(%error, "Could not record {}", self.what);
                None
            }
        }
    }

    async fn write(&self, entry: &Entry) -> std::io::Result<PathBuf> {
        let directory = self.state_dir.join(self.folder);
        tokio::fs::create_dir_all(&directory).await?;
        let path = directory.join(format!("{}.json", entry.pgid));
        let partial = directory.join(format!("{}.json.partial", entry.pgid));
        let text = talia_json::to_string(entry).map_err(std::io::Error::other)?;
        tokio::fs::write(&partial, text).await?;
        tokio::fs::rename(&partial, &path).await?;
        Ok(path)
    }

    pub async fn forget(&self, entry: &Path) {
        match tokio::fs::remove_file(entry).await {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                tracing::warn!(%error, "Could not forget {} that stopped", self.what);
            }
            _ => {}
        }
    }

    /// Stops the servers whose talia is gone, and forgets them.
    pub async fn reap(&self) {
        let directory = self.state_dir.join(self.folder);
        let Ok(mut entries) = tokio::fs::read_dir(&directory).await else {
            return;
        };
        let mut recorded = Vec::new();
        while let Ok(Some(entry)) = entries.next_entry().await {
            let name = entry.file_name();
            let number = name.to_str().and_then(|name| name.strip_suffix(".json"));
            if number.is_some_and(|it| !it.is_empty() && it.bytes().all(|b| b.is_ascii_digit())) {
                recorded.push(entry.path());
            }
        }
        for path in recorded {
            self.reap_entry(&path).await;
        }
    }

    async fn reap_entry(&self, path: &Path) {
        let text = match tokio::fs::read(path).await {
            Ok(text) => text,
            Err(error) => {
                tracing::warn!(%error, "Could not clean up {} of an earlier start", self.what);
                return;
            }
        };
        let entry: Option<Entry> = serde_json::from_slice(&text).ok();
        let entry = entry.filter(|entry| entry.version == 1);
        if let Some(entry) = entry
            && is_same_folder(Path::new(&entry.state_dir), &self.state_dir).await
        {
            let owner = self.observe(entry.owner.pid).await;
            if owner.is_some_and(|it| !it.zombie && it.start_time == entry.owner.start_time) {
                return;
            }
            self.stop_orphan(&entry).await;
        }
        self.forget(path).await;
    }

    async fn stop_orphan(&self, entry: &Entry) {
        let Some(group) = signallable(entry.pgid) else {
            return;
        };
        let Some(observed) = self.observe(entry.pid).await else {
            return;
        };
        let serves = entry
            .args
            .as_ref()
            .is_some_and(|args| observed.command.ends_with(&format!(" {}", args.join(" "))));
        if observed.zombie
            || observed.start_time != entry.start_time
            || observed.pgid != entry.pgid
            || (observed.command != entry.command && !serves)
        {
            return;
        }
        tracing::info!(
            pid = entry.pgid,
            port = entry.port,
            "Stopping {} left by a previous T3 Code server",
            self.what
        );
        let _ = kill_process_group(group, Signal::TERM);
        for _ in 0..STOP_POLLS {
            if !group_exists(group) {
                return;
            }
            self.clock.sleep(STOP_POLL).await;
        }
        // The group never emptied, so its id cannot have been used again.
        if group_exists(group) {
            let _ = kill_process_group(group, Signal::KILL);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use talia_prims::SystemClock;
    use tokio::process::{Child, Command};

    use super::*;

    /// What a server talia started looks like to the ledger: a process in a
    /// group of its own, ended when the test lets go of it.
    fn serving() -> Child {
        let mut command = Command::new("sleep");
        command.arg("60").process_group(0).kill_on_drop(true);
        command.spawn().expect("sleep starts")
    }

    async fn change(path: &Path, set: impl FnOnce(&mut Value)) {
        let mut entry: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        set(&mut entry);
        std::fs::write(path, entry.to_string()).unwrap();
    }

    /// The talia that wrote the entry is gone: its pid is another's now.
    fn orphaned(entry: &mut Value) {
        entry["owner"]["startTime"] = json!("another");
    }

    #[tokio::test]
    async fn only_a_group_it_can_tell_for_its_own_is_ended() {
        let folder = tempfile::tempdir().unwrap();
        let ledger = Ledger::new(folder.path(), Arc::new(SystemClock::new()));
        let mut server = serving();
        let pid = server.id().unwrap();
        let record = async || ledger.track(pid, 1, &["60".to_owned()]).await.unwrap();

        // The talia that started it still runs.
        let path = record().await;
        ledger.reap().await;
        assert!(path.exists() && server.try_wait().unwrap().is_none());

        // The pid is another process's now, or the entry is of another state
        // folder: forgotten, and nothing is signalled.
        for differs in [
            ("startTime", json!("another")),
            ("stateDir", json!("/elsewhere")),
        ] {
            let path = record().await;
            change(&path, |entry| {
                orphaned(entry);
                entry[differs.0] = differs.1;
            })
            .await;
            ledger.reap().await;
            assert!(!path.exists(), "{}", differs.0);
            assert!(server.try_wait().unwrap().is_none(), "{}", differs.0);
        }

        // One left by a talia that is gone.
        let path = record().await;
        change(&path, orphaned).await;
        let (_, ended) = tokio::join!(ledger.reap(), server.wait());
        assert!(!ended.unwrap().success());
        assert!(!path.exists());
    }

    #[test]
    fn a_line_of_ps_is_read() {
        let line = "  812   810 S+   Tue Dec  8 09:05:01 2026 /usr/bin/node serve --port=1  ";
        let observed = parse_ps(line).expect("a process");
        assert_eq!(
            (observed.pid, observed.pgid, observed.zombie),
            (812, 810, false)
        );
        assert_eq!(observed.start_time, "Tue Dec  8 09:05:01 2026");
        assert_eq!(observed.command, "/usr/bin/node serve --port=1");
    }

    #[test]
    fn init_and_the_own_group_are_never_signalled() {
        for pgid in [-5, 0, 1, getpgrp().as_raw_nonzero().get()] {
            assert_eq!(signallable(pgid), None, "{pgid}");
        }
    }
}
