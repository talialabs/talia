//! `preview.stopLocalServer`: ends the processes behind one listed server
//! (`PortScanner.signalUntilStopped`). Everything that decides what may be
//! signaled is in this file.
//!
//! The pid comes from a client. It is signaled only when a scan made now lists
//! it on that port as a server of a thread (one of its terminals or its agent),
//! and then as its whole process group, unless that group also holds this
//! server, one of its ancestors or a direct child of it (agent CLIs and
//! terminal shells).

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::Arc;
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process_group};

use super::{LocalServers, PS_MAX_OUTPUT, listeners, lock, run, web};

const STOP_GRACE: Duration = Duration::from_millis(3_000);
const STOP_POLL_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GroupSignal {
    Terminate,
    Kill,
}

/// Signals every process of a group.
pub type SignalGroup = Arc<dyn Fn(u32, GroupSignal) -> io::Result<()> + Send + Sync>;

/// `signalProcessGroup`. Group 0 is this server's own and group 1 stands for
/// every process of the user, so neither is ever signaled.
pub fn signal_group() -> SignalGroup {
    Arc::new(|group, signal| {
        let group = i32::try_from(group)
            .ok()
            .filter(|group| *group > 1)
            .and_then(Pid::from_raw)
            .ok_or_else(|| io::Error::from(rustix::io::Errno::SRCH))?;
        let signal = match signal {
            GroupSignal::Terminate => Signal::TERM,
            GroupSignal::Kill => Signal::KILL,
        };
        kill_process_group(group, signal).map_err(io::Error::from)
    })
}

/// Why nothing was stopped (`PreviewStopLocalServerError.reason`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StopRefusal {
    NotFound,
    SharedGroup,
    SignalFailed,
}

impl StopRefusal {
    pub fn reason(self) -> &'static str {
        match self {
            Self::NotFound => "not-found",
            Self::SharedGroup => "shared-group",
            Self::SignalFailed => "signal-failed",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Row {
    pub parent: u32,
    pub group: u32,
}

/// The process group stopping `pid` signals. Shells with job control and agent
/// tool shells give every job its own group, so the group is the job. `None`
/// when the group also holds this server, a direct child of it or one of its
/// ancestors.
pub fn stoppable_process_group(
    table: &BTreeMap<u32, Row>,
    pid: u32,
    server_pid: u32,
) -> Option<u32> {
    let group = table.get(&pid)?.group;
    if group <= 1 {
        return None;
    }
    let mut guarded = BTreeSet::from([server_pid]);
    let mut parent = table.get(&server_pid).map(|row| row.parent);
    while let Some(next) = parent {
        if next <= 1 || !guarded.insert(next) {
            break;
        }
        parent = table.get(&next).map(|row| row.parent);
    }
    let shared = table
        .iter()
        .any(|(id, row)| row.group == group && (guarded.contains(id) || row.parent == server_pid));
    (!shared).then_some(group)
}

/// The first value of `name` among `name=value` entries.
fn value_of<'a>(mut entries: impl Iterator<Item = &'a str>, name: &str) -> Option<String> {
    let value = entries.find_map(|entry| entry.strip_prefix(name)?.strip_prefix('='));
    value.map(str::to_owned)
}

/// What the leader names that its parent does not. `values` holds the
/// processes that could be read.
fn own_command(
    mut values: BTreeMap<u32, Option<String>>,
    leader: u32,
    parent: u32,
) -> Option<String> {
    // An unreadable parent cannot rule out an inherited name.
    let inherited = values.remove(&parent)?;
    let command = values.remove(&leader)??;
    (!command.is_empty() && inherited.as_ref() != Some(&command)).then_some(command)
}

impl LocalServers {
    /// Every process with its parent and group. Fails when it cannot be read,
    /// so an empty table never reads as every process having exited.
    async fn process_table(&self) -> Option<BTreeMap<u32, Row>> {
        let table: BTreeMap<u32, Row> = if self.machine.linux {
            let proc = self.machine.proc.clone();
            let stats = tokio::task::spawn_blocking(move || proc.table())
                .await
                .ok()?;
            let row = |stat: crate::procfs::Stat| {
                let row = Row {
                    parent: stat.parent,
                    group: stat.group,
                };
                (stat.pid, row)
            };
            stats.ok()?.into_iter().map(row).collect()
        } else {
            let args = ["-A", "-o", "pid=,ppid=,pgid="];
            let ran = run(self.env.get(), "ps", &args, PS_MAX_OUTPUT).await?;
            if ran.code != Some(0) {
                return None;
            }
            let rows = listeners::parse_ps_table(&ran.stdout).into_iter();
            rows.map(|(pid, (parent, group))| (pid, Row { parent, group }))
                .collect()
        };
        (!table.is_empty()).then_some(table)
    }

    /// Each process's launch values for one variable; a process that cannot
    /// be read is left out (`readEnvironmentVariables`).
    async fn variable_of(&self, pids: [u32; 2], name: &str) -> BTreeMap<u32, Option<String>> {
        if self.machine.linux {
            let environ = |pid| {
                let environ = self.machine.proc.text(pid, "environ")?;
                Some((pid, value_of(environ.split('\0'), name)))
            };
            return pids.into_iter().filter_map(environ).collect();
        }
        let listed = format!("{},{}", pids[0], pids[1]);
        let lines = async |environment: &[&str]| {
            let args = [environment, &["-ww", "-o", "pid=,command=", "-p", &listed]].concat();
            let ran = run(self.env.get(), "ps", &args, PS_MAX_OUTPUT).await;
            let out = ran.map(|ran| ran.stdout).unwrap_or_default();
            let line = |line: &str| {
                let (pid, command) = line.trim().split_once(char::is_whitespace)?;
                Some((pid.parse::<u32>().ok()?, command.trim_start().to_owned()))
            };
            out.lines().filter_map(line).collect::<BTreeMap<_, _>>()
        };
        // `ps -E` prints the environment after the arguments, so the arguments
        // alone are read too and only what follows them counts as environment.
        let (with, arguments) = tokio::join!(lines(&["-E"]), lines(&[]));
        let after = |(pid, line): (u32, String)| {
            let environment = line.strip_prefix(arguments.get(&pid)?.as_str())?;
            Some((pid, value_of(environment.split_whitespace(), name)))
        };
        with.into_iter().filter_map(after).collect()
    }

    /// The command of an agent that signaling this group stops
    /// (`agentCommandsInGroup`): a CLI starts a command as a group leader and
    /// names it in the command's environment, which the CLI itself does not
    /// carry. A job the command moved to its own group inherits the name, and
    /// stopping that job does not end the command.
    async fn command_of(
        &self,
        table: &BTreeMap<u32, Row>,
        group: u32,
        variable: &str,
    ) -> Option<String> {
        let parent = table.get(&group)?.parent;
        let values = self.variable_of([group, parent], variable).await;
        own_command(values, group, parent)
    }

    /// Ends the server `pid` listens with on `port`, and returns once it has
    /// left or was killed.
    pub async fn stop(&self, pid: u32, port: u16) -> Result<(), StopRefusal> {
        self.signal_until_stopped(pid, port).await?;
        // Subscribers see the server leave now rather than on the next poll.
        if lock(&self.state).retained > 0 {
            self.poll_once().await;
        }
        Ok(())
    }

    async fn signal_until_stopped(&self, pid: u32, port: u16) -> Result<(), StopRefusal> {
        // A socket can outlive its cached owner. Wait for any scan under way
        // before forgetting that owner, so this scan reads who holds it now.
        {
            let _scan = self.prober.lock().await;
            lock(&self.caches).forget(pid);
        }
        let listed = web::project(&self.scan(&[]).await, &[]);
        let ours = listed.iter().any(|server| {
            server.pid == Some(u64::from(pid))
                && server.port == u64::from(port)
                && listeners::is_owned(server)
        });
        if !ours {
            return Err(StopRefusal::NotFound);
        }
        let failed = StopRefusal::SignalFailed;
        let table = self.process_table().await.ok_or(failed)?;
        // It exited after the scan, so there is nothing left to stop.
        if !table.contains_key(&pid) {
            return Ok(());
        }
        let group = stoppable_process_group(&table, pid, self.machine.server_pid)
            .ok_or(StopRefusal::SharedGroup)?;
        // False when the whole group already exited.
        let signal = |signal| match (self.machine.signal_group)(group, signal) {
            Ok(()) => Ok(true),
            Err(error) if error.raw_os_error() == Some(rustix::io::Errno::SRCH.raw_os_error()) => {
                Ok(false)
            }
            Err(_) => Err(failed),
        };
        // Told before the signal, since the CLI can report the exit at once.
        let stops = self.stops.get();
        let command = match stops {
            Some(stops) => self.command_of(&table, group, stops.variable()).await,
            None => None,
        };
        let told = stops.zip(command);
        if let Some((stops, command)) = &told {
            stops.stopping(command);
        }
        let terminated = signal(GroupSignal::Terminate);
        if terminated != Ok(true) {
            if let Some((stops, command)) = &told {
                stops.abandoned(command);
            }
            return terminated.map(drop);
        }
        // While one of the group's original members is still in it, the group
        // has not been reused, so the kill goes only to the job that ignored
        // the first signal.
        let members: Vec<u32> = table
            .iter()
            .filter(|(_, row)| row.group == group)
            .map(|(pid, _)| *pid)
            .collect();
        let clock = Arc::clone(&self.env.get().clock);
        let deadline = clock.monotonic() + STOP_GRACE;
        while clock.monotonic() < deadline {
            clock.sleep(STOP_POLL_INTERVAL).await;
            let current = self.process_table().await.unwrap_or_default();
            let running = members
                .iter()
                .any(|pid| current.get(pid).is_some_and(|row| row.group == group));
            if !running {
                return Ok(());
            }
        }
        signal(GroupSignal::Kill)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(rows: &[(u32, u32, u32)]) -> BTreeMap<u32, Row> {
        rows.iter()
            .map(|&(pid, parent, group)| (pid, Row { parent, group }))
            .collect()
    }

    #[test]
    fn no_group_that_holds_part_of_this_server_is_stopped() {
        // 10 started the server (20), which runs an agent (30) and a shell (40).
        let rows = table(&[
            (1, 0, 1),
            (10, 1, 10),
            (20, 10, 20),
            (30, 20, 30),
            (31, 30, 31),
            (32, 31, 31),
            (40, 20, 40),
            (41, 40, 41),
            (50, 1, 20),
            (60, 1, 10),
            (70, 1, 1),
            (80, 30, 30),
        ]);
        let stoppable = |pid| stoppable_process_group(&rows, pid, 20);
        // A job of a tool shell or of a terminal shell is its own group.
        assert_eq!(stoppable(32), Some(31));
        assert_eq!(stoppable(41), Some(41));
        // The server, its group and its ancestors.
        assert_eq!(stoppable(20), None);
        assert_eq!(stoppable(50), None);
        assert_eq!(stoppable(10), None);
        assert_eq!(stoppable(60), None);
        // A direct child of the server, and whatever shares its group.
        assert_eq!(stoppable(30), None);
        assert_eq!(stoppable(80), None);
        assert_eq!(stoppable(40), None);
        // Group 1, and a process that is not there.
        assert_eq!(stoppable(70), None);
        assert_eq!(stoppable(99), None);
    }

    #[test]
    fn the_group_to_signal_is_upstreams_for_four_hundred_tables() {
        let recorded: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/fixtures/calls.json")).expect("JSON");
        let groups = recorded["groups"].as_array().expect("the recorded tables");
        assert_eq!(groups.len(), 400);
        let number = |value: &serde_json::Value| value.as_u64().map(|value| value as u32);
        for case in groups {
            let rows = case["rows"].as_array().expect("rows");
            let rows: Vec<(u32, u32, u32)> = rows
                .iter()
                .filter_map(|row| Some((number(&row[0])?, number(&row[1])?, number(&row[2])?)))
                .collect();
            let server = number(&case["serverPid"]).expect("a server");
            let answers: Vec<Option<u32>> = case["answers"]
                .as_array()
                .expect("answers")
                .iter()
                .map(number)
                .collect();
            let table = table(&rows);
            let ours: Vec<Option<u32>> = rows
                .iter()
                .map(|&(pid, ..)| stoppable_process_group(&table, pid, server))
                .collect();
            assert_eq!(ours, answers, "server {server} of {rows:?}");
        }
    }

    #[test]
    fn neither_this_servers_group_nor_every_process_is_ever_signaled() {
        for group in [0, 1, u32::MAX] {
            let signal = signal_group();
            let refused =
                signal(group, GroupSignal::Terminate).map_err(|error| error.raw_os_error());
            assert_eq!(refused, Err(Some(rustix::io::Errno::SRCH.raw_os_error())));
        }
    }

    /// `agentCommandsInGroup`.
    #[test]
    fn a_group_stops_the_command_its_leader_names_and_did_not_inherit() {
        let call = |text: &str| Some(text.to_owned());
        let read = |values: &[(u32, Option<String>)]| {
            own_command(values.iter().cloned().collect(), 20, 10)
        };
        assert_eq!(read(&[(10, None), (20, call("a"))]), call("a"));
        assert_eq!(read(&[(10, call("b")), (20, call("a"))]), call("a"));
        // A job the command moved to its own group.
        assert_eq!(read(&[(10, call("a")), (20, call("a"))]), None);
        assert_eq!(read(&[(20, call("a"))]), None);
        assert_eq!(read(&[(10, None), (20, call(""))]), None);
        assert_eq!(read(&[(10, None), (20, None)]), None);
        assert_eq!(
            value_of("A=1\0CALL=x=y\0CALL=z".split('\0'), "CALL"),
            call("x=y")
        );
    }
}
