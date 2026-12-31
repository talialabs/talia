//! The processes of this machine, as far as terminals care about them.

use std::collections::BTreeMap;
use std::io;
use std::sync::Arc;
use std::time::Duration;

use rustix::process::{Pid, Signal};
use talia_prims::Clock;

use crate::pty::PtyProcess;

/// How often the last processes of a closed terminal are looked for.
const SWEEP_POLL: Duration = Duration::from_millis(20);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessInfo {
    pub pid: i32,
    pub parent: i32,
    pub group: i32,
    pub session: i32,
    /// The process group in the foreground of its terminal, or 0.
    pub foreground_group: i32,
    /// The command's name, ` <defunct>` after it for a zombie, as `ps` shows.
    pub name: String,
    pub zombie: bool,
}

/// One line of `/proc/<pid>/stat`: `pid (name) state ppid pgrp session tty tpgid ..`.
#[cfg(target_os = "linux")]
fn parse_stat(line: &str) -> Option<ProcessInfo> {
    let (pid, rest) = line.split_once(" (")?;
    // The name may hold spaces and parentheses; the last `)` ends it.
    let (name, fields) = rest.rsplit_once(") ")?;
    let mut fields = fields.split(' ');
    let zombie = fields.next()? == "Z";
    let mut number = || fields.next()?.parse::<i32>().ok();
    let parent = number()?;
    let group = number()?;
    let session = number()?;
    let _terminal = number()?;
    let foreground_group = number()?.max(0);
    let mut name = name.to_owned();
    if zombie {
        name.push_str(" <defunct>");
    }
    Some(ProcessInfo {
        pid: pid.trim().parse().ok()?,
        parent,
        group,
        session,
        foreground_group,
        name,
        zombie,
    })
}

/// Every process there is. Reads files: not for an async worker.
#[cfg(target_os = "linux")]
pub fn table() -> io::Result<Vec<ProcessInfo>> {
    let mut processes = Vec::new();
    for entry in std::fs::read_dir("/proc")? {
        let entry = entry?;
        let name = entry.file_name();
        if !name.as_encoded_bytes().iter().all(u8::is_ascii_digit) {
            continue;
        }
        // A process that ended since the listing has no file left.
        let Ok(line) = std::fs::read(entry.path().join("stat")) else {
            continue;
        };
        processes.extend(parse_stat(&String::from_utf8_lossy(&line)));
    }
    Ok(processes)
}

/// Every process there is. Runs `ps`: not for an async worker.
#[cfg(not(target_os = "linux"))]
pub fn table() -> io::Result<Vec<ProcessInfo>> {
    let output = std::process::Command::new("ps")
        .args(["-eo", "pid=,ppid=,pgid=,tpgid=,stat=,comm="])
        .output()?;
    let text = String::from_utf8_lossy(&output.stdout);
    Ok(text
        .lines()
        .filter_map(|line| {
            let mut rest = line.trim_start();
            let mut field = || {
                let (value, after) = rest.split_once(char::is_whitespace)?;
                rest = after.trim_start();
                Some(value)
            };
            let pid: i32 = field()?.parse().ok()?;
            let parent = field()?.parse().ok()?;
            let group = field()?.parse().ok()?;
            let foreground_group = field()?.parse::<i32>().ok()?.max(0);
            let zombie = field()?.starts_with('Z');
            let session = Pid::from_raw(pid)
                .and_then(|pid| rustix::process::getsid(Some(pid)).ok())
                .map_or(0, |session| session.as_raw_nonzero().get());
            Some(ProcessInfo {
                pid,
                parent,
                group,
                session,
                foreground_group,
                name: rest.to_owned(),
                zombie,
            })
        })
        .collect())
}

/// Whether a process asked to outlive its terminal, as `nohup` does.
fn ignores_hangup(pid: i32) -> bool {
    let Ok(status) = std::fs::read_to_string(format!("/proc/{pid}/status")) else {
        return false;
    };
    status
        .lines()
        .find_map(|line| line.strip_prefix("SigIgn:"))
        .and_then(|mask| u64::from_str_radix(mask.trim(), 16).ok())
        // SIGHUP is signal 1, the lowest bit.
        .is_some_and(|mask| mask & 1 != 0)
}

/// The processes a closed terminal takes with it: those of the shell's session,
/// however deep, that did not ask to stay. A daemon has a session of its own.
fn left_behind(leaders: &[i32]) -> BTreeMap<i32, i32> {
    let processes = table().unwrap_or_else(|error| {
        tracing::warn!(%error, "could not list processes");
        Vec::new()
    });
    processes
        .iter()
        .filter(|p| !p.zombie && leaders.contains(&p.session) && !ignores_hangup(p.pid))
        .map(|p| (p.pid, p.session))
        .collect()
}

fn signal_all(pids: impl Iterator<Item = i32>, signal: Signal) {
    for pid in pids.filter_map(Pid::from_raw) {
        let _ = rustix::process::kill_process(pid, signal);
    }
}

async fn sweep(leader: i32) -> BTreeMap<i32, i32> {
    tokio::task::spawn_blocking(move || left_behind(&[leader]))
        .await
        .unwrap_or_default()
}

/// Ends a terminal's processes. The shell first, as upstream does it: hang up
/// and terminate, then kill after `grace`. Then whatever its session still
/// holds, the same way; upstream leaves those to the shell.
pub async fn terminate(process: &PtyProcess, clock: &Arc<dyn Clock>, grace: Duration) {
    process.signal(Signal::HUP);
    process.signal(Signal::TERM);
    tokio::select! {
        () = process.exited() => {}
        () = clock.sleep(grace) => process.signal(Signal::KILL),
    }

    let leader = process.pid();
    let mut left = sweep(leader).await;
    if left.is_empty() {
        return;
    }
    // A Mac does not say which of them asked to outlive the terminal. So they
    // only get what closing a terminal sends, which `nohup` ignores.
    if cfg!(target_os = "macos") {
        signal_all(left.keys().copied(), Signal::HUP);
        signal_all(left.keys().copied(), Signal::CONT);
        return;
    }
    for signal in [Signal::HUP, Signal::TERM, Signal::CONT] {
        signal_all(left.keys().copied(), signal);
    }
    let deadline = clock.monotonic() + grace;
    while !left.is_empty() && clock.monotonic() < deadline {
        clock.sleep(SWEEP_POLL).await;
        left = sweep(leader).await;
    }
    signal_all(left.keys().copied(), Signal::KILL);
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn a_name_with_spaces_and_parentheses_is_read_whole() {
        let line = "41 (a) b (c) Z 7 40 39 34816 -1 0";
        let process = parse_stat(line).expect("a line");
        assert_eq!(process.name, "a) b (c <defunct>");
        assert_eq!((process.pid, process.parent), (41, 7));
        assert_eq!((process.group, process.session), (40, 39));
        assert_eq!(process.foreground_group, 0);
        assert!(process.zombie);
    }
}
