//! Processes, their folders and their marks as a Mac tells them, which has no
//! `/proc`. It compiles and is tried on Linux too, so the logic on top of it is
//! tested on both.
//!
//! **Cannot tell** is not "no". The list of processes is `ps`'s, which runs as
//! root and so has all of them; a process's folder and environment are asked of
//! the kernel through `sysinfo`, which answers for the user's own processes. A
//! Mac keeps the environment of its own programs (`/bin/sh`, `/bin/sleep`,
//! `git`) to itself while System Integrity Protection is on, so a mark is found
//! only where the system shows it.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::SystemTime;

use rustix::process::{Pid, test_kill_process};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

/// The computer's name, which Linux has in `/proc/sys/kernel/hostname`
/// (`os.hostname()`).
pub fn host_name() -> std::io::Result<String> {
    let name = rustix::system::uname();
    let name = name.nodename().to_str().map_err(std::io::Error::other)?;
    Ok(name.to_owned())
}

/// A process, as `ps` has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    pub pid: i32,
    pub parent: i32,
    /// The effective user.
    pub user: u32,
    pub group: i32,
    pub zombie: bool,
    /// Only to the second.
    pub started: Option<SystemTime>,
    /// The short name, at most 16 characters.
    pub name: String,
}

/// Where a process works.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Folder {
    In(PathBuf),
    /// The system does not say.
    Unknown,
    /// It has ended.
    Gone,
}

fn ps(args: &[&str]) -> Option<String> {
    let done = Command::new("/bin/ps")
        .args(args)
        .env("LC_ALL", "C")
        .env("TZ", "UTC0")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    done.status
        .success()
        .then(|| String::from_utf8_lossy(&done.stdout).into_owned())
}

/// `Wed Dec 23 08:00:00 2026`, in UTC.
fn date(words: &[&str]) -> Option<SystemTime> {
    let [_, month, day, time, year] = words else {
        return None;
    };
    let text = format!("{month} {day} {time} {year}");
    let at = jiff::civil::DateTime::strptime("%b %d %H:%M:%S %Y", text).ok()?;
    let at = jiff::tz::TimeZone::UTC.to_timestamp(at).ok()?;
    SystemTime::try_from(at).ok()
}

/// One line of `ps -o pid=,ppid=,uid=,pgid=,stat=,lstart=,ucomm=`.
fn line(text: &str) -> Option<Process> {
    let mut words = text.split_ascii_whitespace();
    let pid = words.next()?.parse().ok()?;
    let parent = words.next()?.parse().ok()?;
    let user = words.next()?.parse().ok()?;
    let group = words.next()?.parse().ok()?;
    let zombie = words.next()?.starts_with('Z');
    let start: Vec<&str> = words.by_ref().take(5).collect();
    Some(Process {
        pid,
        parent,
        user,
        group,
        zombie,
        started: date(&start),
        name: words.collect::<Vec<_>>().join(" "),
    })
}

/// Every process there is, or `None` when that cannot be told: `ps` cannot be
/// run, or what it says does not have this one.
#[must_use]
pub fn processes() -> Option<Vec<Process>> {
    let columns = "pid=,ppid=,uid=,pgid=,stat=,lstart=,ucomm=";
    let said = ps(&["-A", "-ww", "-o", columns])?;
    let all: Vec<Process> = said.lines().filter_map(line).collect();
    let own = i32::try_from(std::process::id()).ok()?;
    let whole = all.len() == said.lines().filter(|line| !line.trim().is_empty()).count();
    (whole && all.iter().any(|process| process.pid == own)).then_some(all)
}

/// The command line of a process, empty when it cannot be had.
#[must_use]
pub fn command_line(pid: i32) -> Vec<u8> {
    let said = ps(&["-ww", "-o", "command=", "-p", &pid.to_string()]);
    said.map(|said| said.trim_end().as_bytes().to_vec())
        .unwrap_or_default()
}

fn sys_pid(pid: i32) -> Option<sysinfo::Pid> {
    u32::try_from(pid).ok().map(sysinfo::Pid::from_u32)
}

fn refreshed(which: ProcessesToUpdate<'_>, kind: ProcessRefreshKind) -> System {
    let mut system = System::new();
    system.refresh_processes_specifics(which, true, kind.without_tasks());
    system
}

/// Whether there is no process of this id any more.
fn is_gone(pid: i32) -> bool {
    Pid::from_raw(pid).is_none_or(|pid| test_kill_process(pid) == Err(rustix::io::Errno::SRCH))
}

/// Where each of these processes works.
#[must_use]
pub fn folders(pids: &[i32]) -> HashMap<i32, Folder> {
    let asked: Vec<sysinfo::Pid> = pids.iter().copied().filter_map(sys_pid).collect();
    let kind = ProcessRefreshKind::nothing().with_cwd(UpdateKind::Always);
    let system = refreshed(ProcessesToUpdate::Some(&asked), kind);
    pids.iter()
        .map(|&pid| {
            let cwd = sys_pid(pid)
                .and_then(|pid| system.process(pid))
                .and_then(|process| process.cwd());
            let folder = match cwd {
                Some(cwd) => Folder::In(cwd.to_owned()),
                None if is_gone(pid) => Folder::Gone,
                None => Folder::Unknown,
            };
            (pid, folder)
        })
        .collect()
}

/// The processes, but this one, whose environment has `line` (`NAME=value`) as
/// one of its entries. One whose environment is not shown is not among them.
#[must_use]
pub fn carrying(line: &str) -> Vec<i32> {
    let kind = ProcessRefreshKind::nothing().with_environ(UpdateKind::Always);
    let system = refreshed(ProcessesToUpdate::All, kind);
    let own = std::process::id();
    let wanted = OsStr::new(line);
    system
        .processes()
        .iter()
        .filter(|(pid, _)| pid.as_u32() != own)
        .filter(|(_, process)| process.environ().iter().any(|entry| entry == wanted))
        .filter_map(|(pid, _)| i32::try_from(pid.as_u32()).ok())
        .collect()
}

/// Whether `path` is `folder` or below it. Also by what the two are on the disk:
/// a Mac's disk takes the letters of a name in either case.
#[must_use]
pub fn is_within(path: &Path, folder: &Path) -> bool {
    if path.starts_with(folder) {
        return true;
    }
    let Ok(folder) = std::fs::metadata(folder) else {
        return false;
    };
    path.ancestors().any(|above| {
        std::fs::metadata(above)
            .is_ok_and(|above| (above.dev(), above.ino()) == (folder.dev(), folder.ino()))
    })
}

#[cfg(test)]
mod tests;
