//! Whether another server may still be alive that has the same state directory,
//! and so the same slice (the owner records of `providerProcesses.ts`).
//!
//! The lock of the database already keeps a second server out. This is for the
//! case that the lock was deleted, and for a server that is slow to end: every
//! server leaves a record of itself, which only a later server removes, once it
//! has seen that the process is gone. A record that cannot be judged counts as
//! a server that is alive.
//!
//! Each record is also in the runtime directory of the user, in a folder named
//! after the slice. That one stays when the state directory is moved away with
//! its server running, so a server at the same path finds it.
//!
//! A record names its slice. One of another slice, for example in a copy of a
//! state directory, says nothing about this one. Nor does one of another process
//! namespace that is only in the state directory: a container or a WSL
//! distribution that was started again has the same boot and another namespace,
//! and its runtime directory is new.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::command;
use crate::systemd::ControlGroups;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    version: u32,
    pid: u32,
    /// The boot and the time in it: a process id is used again.
    start_time: String,
    boot: String,
    /// In another namespace the id means another process.
    pid_namespace: String,
    /// The slice of its agents. An earlier version named none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    slice: Option<String>,
}

/// In the folder of the records: the process id and the start of the last server
/// with scopes for its agents, its terminals and the browser of the preview.
/// `talia service protect` wants it: an agent without a scope would be protected
/// with the server. An earlier version whose terminals had none wrote `part`
/// behind them, and `protect` refuses then.
const ON: &str = "on";
/// What upstream's server has without `service protect`.
const USUAL_SCORE: i32 = 100;

pub(crate) fn score(proc: &Path, pid: u32) -> Option<i32> {
    let file = proc.join(pid.to_string()).join("oom_score_adj");
    std::fs::read_to_string(file).ok()?.trim().parse().ok()
}

/// A server that `service protect` protects hands its score to what it starts.
/// Without scopes the kernel would then spare the agents too.
pub(crate) fn take_usual_score(proc: &Path, pid: u32) {
    if score(proc, pid).is_some_and(|score| score < 0) {
        tracing::warn!("This server is not spared when memory runs out: its agents would be too");
        let file = proc.join(pid.to_string()).join("oom_score_adj");
        if let Err(error) = std::fs::write(file, USUAL_SCORE.to_string()) {
            tracing::warn!(%error, "could not change the server's OOM score");
        }
    }
}

/// The name of the service that `talia service` makes. Only its group is the
/// server's alone: any other may have somebody else's server in it.
const SERVICE: &str = "talia.service";
/// How often [`give_others_their_score`] is wanted.
pub(crate) const OTHERS_INTERVAL: Duration = Duration::from_secs(2);

/// What a protected server starts without a scope has its score: `git` and its
/// hooks, a workflow, an emulator. All that is in the group of the service and
/// younger than the server gets the score of an agent, and so has what it starts
/// then. Older is the server itself, for a second talia that a workflow starts.
pub(crate) fn give_others_their_score(proc: &Path, groups: &ControlGroups, pid: u32) {
    let own = std::fs::read_to_string(proc.join("self/cgroup")).unwrap_or_default();
    let own = own.lines().find_map(|line| line.strip_prefix("0::"));
    let Some(folder) = own.and_then(|group| groups.folder(group)) else {
        return;
    };
    if !folder.ends_with(SERVICE) {
        return;
    }
    let Some(since) = ticks(proc, pid) else {
        return;
    };
    let all = std::fs::read_to_string(folder.join("cgroup.procs")).unwrap_or_default();
    for other in all.lines().filter_map(|line| line.parse().ok()) {
        let younger = other != pid && ticks(proc, other).is_some_and(|ticks| ticks >= since);
        if younger && score(proc, other).is_some_and(|score| score < 0) {
            raise(proc, other);
        }
    }
}

/// For a program that was just started without a scope and may leave the group of
/// the server before [`give_others_their_score`] sees it: Chrome and what comes
/// from a snap ask systemd for a scope of their own. It has the score of an agent
/// from here on if the server is one that `talia service protect` spares.
pub fn not_spared(child: u32) {
    not_spared_by(Path::new("/proc"), std::process::id(), child);
}

fn not_spared_by(proc: &Path, server: u32, child: u32) {
    if score(proc, server).is_some_and(|score| score < 0) {
        raise(proc, child);
    }
}

fn raise(proc: &Path, pid: u32) {
    let file = proc.join(pid.to_string()).join("oom_score_adj");
    // Most likely it has ended.
    if let Err(error) = std::fs::write(file, command::OOM_SCORE.to_string()) {
        tracing::debug!(%error, pid, "could not raise an OOM score");
    }
}

fn ticks(proc: &Path, pid: u32) -> Option<u64> {
    started(proc, pid).ok()??.parse().ok()
}

pub(crate) struct Owners {
    pub proc: PathBuf,
    pub pid: u32,
    /// The records in the state directory.
    pub folder: PathBuf,
    /// The same records in the runtime directory, if there is one.
    pub runtime: Option<PathBuf>,
    /// The slice of this server's agents.
    pub slice: String,
}

/// The records of servers that are gone.
#[derive(Debug, Default)]
pub(crate) struct Gone(Vec<PathBuf>);

impl Gone {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Once what they left has been dealt with.
    pub fn forget(self) {
        for record in self.0 {
            if let Err(error) = std::fs::remove_file(&record) {
                tracing::debug!(%error, record = %record.display(), "could not remove a record");
            }
        }
    }
}

/// When a process started, in ticks since the boot. None if there is none, or
/// only what is left of one until its parent asks.
fn started(proc: &Path, pid: u32) -> io::Result<Option<String>> {
    let stat = match std::fs::read_to_string(proc.join(pid.to_string()).join("stat")) {
        Ok(stat) => stat,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        // ESRCH: it ended while the file was open.
        Err(error) if error.raw_os_error() == Some(3) => return Ok(None),
        Err(error) => return Err(error),
    };
    let unreadable = || io::Error::other("the state of the process cannot be read");
    // The name before the bracket can hold anything.
    let (_, rest) = stat.rsplit_once(')').ok_or_else(unreadable)?;
    let mut fields = rest.split_whitespace();
    if matches!(fields.next().ok_or_else(unreadable)?, "Z" | "X" | "x") {
        return Ok(None);
    }
    Ok(Some(fields.nth(18).ok_or_else(unreadable)?.to_owned()))
}

impl Owners {
    fn folders(&self) -> impl Iterator<Item = &PathBuf> {
        std::iter::once(&self.folder).chain(&self.runtime)
    }

    fn me(&self) -> io::Result<Record> {
        let boot = std::fs::read_to_string(self.proc.join("sys/kernel/random/boot_id"))?;
        let own = started(&self.proc, self.pid)?;
        Ok(Record {
            version: 1,
            pid: self.pid,
            start_time: own.ok_or_else(|| io::Error::other("this process has no start time"))?,
            boot: boot.trim().to_owned(),
            pid_namespace: std::fs::read_link(self.proc.join("self/ns/pid"))?
                .display()
                .to_string(),
            slice: Some(self.slice.clone()),
        })
    }

    /// Says that this server has the state directory. `id` names the record.
    pub fn claim(&self, id: &str) -> io::Result<()> {
        let record = talia_json::to_string(&self.me()?).map_err(io::Error::other)?;
        for folder in self.folders() {
            std::fs::create_dir_all(folder)?;
            let path = folder.join(format!("{id}.json"));
            let pending = path.with_extension("pending");
            // On the disk before it has its name: an empty record after a crash
            // of the machine would count as a living server for ever.
            let mut file = std::fs::File::create(&pending)?;
            file.write_all(record.as_bytes())?;
            file.sync_all()?;
            std::fs::rename(pending, path)?;
        }
        Ok(())
    }

    /// Says that the agents of this server are in groups of their own, for
    /// `talia service protect`, which must not protect them with the server.
    pub fn say_on(&self) -> io::Result<()> {
        let me = self.me()?;
        let text = format!("{} {}", me.pid, me.start_time);
        std::fs::write(self.folder.join(ON), text)
    }

    /// The servers that had the state directory before and are gone, or why one
    /// may still be there. `own` names the record that this server just wrote,
    /// which says nothing about an earlier one. One under another name that says
    /// the same is of an earlier run of this process.
    pub fn earlier(&self, own: &str) -> Result<Gone, String> {
        let own = format!("{own}.json");
        let me = self.me().map_err(|error| error.to_string())?;
        let mut gone = Gone::default();
        let mut files = Vec::new();
        for folder in self.folders() {
            for file in std::fs::read_dir(folder).map_err(|error| error.to_string())? {
                files.push(file.map_err(|error| error.to_string())?.path());
            }
        }
        for path in files {
            let is_own = path.file_name().is_some_and(|name| name == own.as_str());
            if path.extension().is_none_or(|it| it != "json") || is_own {
                continue;
            }
            let doubt = |why: String| format!("{}: {why}", path.display());
            let text = std::fs::read_to_string(&path).map_err(|it| doubt(it.to_string()))?;
            let mut record: Record =
                serde_json::from_str(&text).map_err(|it| doubt(it.to_string()))?;
            if record.slice.as_ref().is_some_and(|it| *it != self.slice) {
                continue;
            }
            record.slice.clone_from(&me.slice);
            if record != me && record.boot == me.boot {
                if record.pid_namespace != me.pid_namespace {
                    // Its process id means nothing here. A server that shares
                    // the runtime directory has its record there too, which is
                    // looked at in its turn. Without one nothing can be told.
                    let runtime = self.runtime.as_deref();
                    if runtime.is_none_or(|runtime| path.parent() == Some(runtime)) {
                        return Err(doubt("a server in another container".to_owned()));
                    }
                    // Nor is it a server that is gone.
                    continue;
                }
                let now = started(&self.proc, record.pid).map_err(|it| doubt(it.to_string()))?;
                if now.as_ref() == Some(&record.start_time) {
                    return Err(doubt(format!("process {} is still there", record.pid)));
                }
            }
            gone.0.push(path);
        }
        Ok(gone)
    }

    /// Whether this server itself runs in the slice, for example started by an
    /// agent of the server before it. True when it cannot be told.
    pub fn is_inside(&self, slice: &str) -> bool {
        let groups = std::fs::read_to_string(self.proc.join("self/cgroup"));
        groups.map_or(true, |groups| {
            groups
                .lines()
                .any(|line| line.split('/').any(|it| it == slice))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_gets_the_score_of_an_agent_only_from_a_spared_server() {
        for (server, child) in [("-900\n", "300"), ("100\n", "100\n")] {
            let proc = tempfile::tempdir().expect("a folder");
            for pid in ["1", "2"] {
                std::fs::create_dir(proc.path().join(pid)).expect("a folder");
                let file = proc.path().join(pid).join("oom_score_adj");
                std::fs::write(file, server).expect("a score");
            }
            not_spared_by(proc.path(), 1, 2);
            let read =
                |pid: &str| std::fs::read_to_string(proc.path().join(pid).join("oom_score_adj"));
            assert_eq!(read("1").expect("a score"), server);
            assert_eq!(read("2").expect("a score"), child);
        }
    }
}
