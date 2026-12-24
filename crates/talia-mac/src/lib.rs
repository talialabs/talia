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
//!
//! What a mark ends is upstream's choice too ([`to_end`]): an app that was
//! opened stays.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::io::{ErrorKind, Read as _};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, SystemTime};

use rustix::process::{Pid, Signal, kill_process, test_kill_process};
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
    /// Ended, or on its way out.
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

/// `ps` is ended when it has not answered by then, as upstream does.
const PS_LIMIT: Duration = Duration::from_secs(5);

/// What a program printed and whether it ended well; `None` when it cannot be
/// run or has not said it all within `limit`.
fn said(command: &mut Command, limit: Duration) -> Option<(bool, String)> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut pipe = child.stdout.take()?;
    let (send, heard) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = send.send(pipe.read_to_end(&mut bytes).map(|_| bytes));
    });
    let Ok(Ok(bytes)) = heard.recv_timeout(limit) else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    let ended = child.wait().ok()?;
    Some((
        ended.success(),
        String::from_utf8_lossy(&bytes).into_owned(),
    ))
}

fn ps(args: &[&str]) -> Option<(bool, String)> {
    let mut command = Command::new("/bin/ps");
    command.args(args).env("LC_ALL", "C").env("TZ", "UTC0");
    said(&mut command, PS_LIMIT)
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
    let state = words.next()?;
    // `E`, which only a BSD says: it is trying to exit.
    let zombie = state.starts_with('Z') || state.contains('E');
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

/// The processes in what `ps` said, or `None` when that is not the whole list:
/// a line that does not read, or a list without `own`.
fn table(said: &str, own: i32) -> Option<Vec<Process>> {
    let all: Vec<Process> = said.lines().filter_map(line).collect();
    let whole = all.len() == said.lines().filter(|line| !line.trim().is_empty()).count();
    (whole && all.iter().any(|process| process.pid == own)).then_some(all)
}

/// Every process there is, or `None` when that cannot be told: `ps` cannot be
/// run, fails or does not end, or what it says does not have this one.
#[must_use]
pub fn processes() -> Option<Vec<Process>> {
    let columns = "pid=,ppid=,uid=,pgid=,stat=,lstart=,ucomm=";
    let (ended_well, said) = ps(&["-A", "-ww", "-o", columns])?;
    let own = i32::try_from(std::process::id()).ok()?;
    ended_well.then(|| table(&said, own)).flatten()
}

/// The programs of these processes by their whole paths (`ps -o comm=`). One
/// that cannot be told is not in it.
fn executables(pids: &BTreeSet<i32>) -> HashMap<i32, String> {
    let list: Vec<String> = pids.iter().map(i32::to_string).collect();
    // `ps -p` ends with 1 when one of them has ended, and lists the rest.
    let said = ps(&["-ww", "-o", "pid=,comm=", "-p", &list.join(",")]);
    let said = said.map(|(_, said)| said).unwrap_or_default();
    said.lines()
        .filter_map(|line| {
            let (pid, path) = line.trim().split_once(' ')?;
            Some((pid.parse().ok()?, path.trim_start().to_owned()))
        })
        .collect()
}

/// `MACOS_APP_BUNDLE_EXECUTABLE`:
/// `^/(?:.+/)?[^/]+\.app/Contents/MacOS/.+`, in either case.
fn is_app(executable: &str) -> bool {
    let executable = executable.to_ascii_lowercase();
    let bundle = ".app/contents/macos/";
    executable.starts_with('/')
        && executable
            .match_indices(bundle)
            .any(|(at, _)| !executable[..at].ends_with('/') && at + bundle.len() < executable.len())
}

/// Of the `marked` processes those that may be ended
/// (`selectMarkedMacOsDescendants`). An app that was opened (`open -a`) is the
/// person's: launchd started it, from an app's bundle. Neither it nor what it
/// started is ended, and nor is what launchd holds whose program is not known.
/// `own` is this server, below which everything is its agents'.
fn to_end(
    marked: &[i32],
    all: &[Process],
    own: i32,
    executables: impl FnOnce(&BTreeSet<i32>) -> HashMap<i32, String>,
) -> Vec<i32> {
    let by_pid: HashMap<i32, i32> = all.iter().map(|it| (it.pid, it.parent)).collect();
    // What started it, as far up as launchd, and that one's parent.
    let root = |mut at: i32, mut parent: i32| {
        let mut seen = HashSet::from([at]);
        while parent != 1 && parent != own {
            match by_pid.get(&parent) {
                Some(&above) if seen.insert(parent) => (at, parent) = (parent, above),
                _ => break,
            }
        }
        (at, parent)
    };
    let rooted: Vec<(i32, (i32, i32))> = marked
        .iter()
        .filter_map(|&pid| by_pid.get(&pid).map(|&parent| (pid, root(pid, parent))))
        .collect();
    let held: BTreeSet<i32> = rooted
        .iter()
        .filter(|(_, (_, parent))| *parent == 1)
        .map(|(_, (root, _))| *root)
        .collect();
    let programs = match held.is_empty() {
        true => HashMap::new(),
        false => executables(&held),
    };
    rooted
        .into_iter()
        .filter(|(_, (root, parent))| {
            *parent != 1 || programs.get(root).is_some_and(|program| !is_app(program))
        })
        .map(|(pid, _)| pid)
        .collect()
}

/// What carries `line` (`NAME=value`) in its environment, but an app that was
/// opened ([`to_end`]). Without the list of processes there is none.
#[must_use]
pub fn marked(line: &str) -> Vec<i32> {
    let marked = carrying(line);
    if marked.is_empty() {
        return marked;
    }
    let (Some(all), Ok(own)) = (processes(), i32::try_from(std::process::id())) else {
        return Vec::new();
    };
    to_end(&marked, &all, own, executables)
}

/// Ends what is [`marked`] with `line`.
pub fn end_marked(line: &str) {
    let chosen = marked(line);
    if chosen.is_empty() {
        return;
    }
    // Asked again just before the kill: a number can be another's by then.
    let still = carrying(line);
    for pid in chosen.into_iter().filter(|pid| still.contains(pid)) {
        if let Some(pid) = Pid::from_raw(pid) {
            let _ = kill_process(pid, Signal::KILL);
        }
    }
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

/// Only a path from the root is a folder: a Mac that knows a folder but has no
/// path for it gives an empty one.
fn folder_of(cwd: Option<&Path>, is_gone: impl FnOnce() -> bool) -> Folder {
    match cwd {
        Some(cwd) if cwd.is_absolute() => Folder::In(cwd.to_owned()),
        _ if is_gone() => Folder::Gone,
        _ => Folder::Unknown,
    }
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
            (pid, folder_of(cwd, || is_gone(pid)))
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

/// The arguments of these processes, the first of which is the program. One that
/// has ended is not in it. The system shows them for its own programs too, whose
/// environment it hides.
#[must_use]
pub fn arguments(pids: &[i32]) -> HashMap<i32, Vec<OsString>> {
    let asked: Vec<sysinfo::Pid> = pids.iter().copied().filter_map(sys_pid).collect();
    let kind = ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always);
    let system = refreshed(ProcessesToUpdate::Some(&asked), kind);
    pids.iter()
        .filter_map(|&pid| Some((pid, system.process(sys_pid(pid)?)?.cmd().to_vec())))
        .collect()
}

/// Whether `path` is `folder` or below it. Also by what the two are on the disk:
/// a Mac's disk takes the letters of a name in either case. `None` when a folder
/// on the way cannot be looked at, so that it cannot be told.
#[must_use]
pub fn is_within(path: &Path, folder: &Path) -> Option<bool> {
    if path.starts_with(folder) {
        return Some(true);
    }
    let folder = match std::fs::metadata(folder) {
        Ok(folder) => folder,
        Err(error) if error.kind() == ErrorKind::NotFound => return Some(false),
        Err(_) => return None,
    };
    let mut told = Some(false);
    for above in path.ancestors() {
        match std::fs::metadata(above) {
            Ok(above) if (above.dev(), above.ino()) == (folder.dev(), folder.ino()) => {
                return Some(true);
            }
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => told = None,
        }
    }
    told
}

#[cfg(test)]
mod tests;
