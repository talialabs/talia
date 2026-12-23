//! The agents of this server and what each uses. Upstream puts every agent in a
//! systemd scope and reads the scope's cgroup, and so does talia where scopes
//! are on. Otherwise, and for one that systemd gave no scope, it follows the processes below the server, each agent with
//! all it has started. They are told apart by what talia itself put in the environment
//! they were started with. No command line is read.

use std::fs;
use std::path::PathBuf;

use async_trait::async_trait;
use talia_agent_scope::{AgentGroups, AgentScopes};
use talia_app::Want;
use talia_claude_cli::process::PROCESS_MARKER as CLAUDE_MARKER;
use talia_codex_client::PROCESS_MARKER as CODEX_MARKER;

use super::sampler::{self, Agent, Agents};

const THREAD: &str = "T3CODE_THREAD_ID";
/// What a terminal's environment says about itself (`talia-terminal`).
const TERMINAL: (&str, &str) = ("TERM_PROGRAM", "t3code");

pub(crate) struct Processes {
    /// `/proc`.
    proc: PathBuf,
    server: u32,
    ticks_per_second: u64,
    page_bytes: u64,
}

/// What one process has used.
#[derive(Default)]
struct Used {
    ticks: u64,
    rss_pages: u64,
    started: u64,
}

/// The CPU time of a `/proc/<pid>/stat` line, with that of the children it has
/// waited for, its memory and its start.
fn used(stat: &str) -> Option<Used> {
    let (_, rest) = stat.rsplit_once(") ")?;
    let fields: Vec<&str> = rest.split_ascii_whitespace().collect();
    let number = |index: usize| fields.get(index)?.parse::<u64>().ok();
    Some(Used {
        // utime, stime, cutime, cstime
        ticks: number(11)? + number(12)? + number(13)? + number(14)?,
        started: number(19)?,
        rss_pages: number(21)?,
    })
}

fn variable<'a>(environment: &'a [u8], name: &str) -> Option<&'a [u8]> {
    environment
        .split(|byte| *byte == 0)
        .find_map(|one| one.strip_prefix(name.as_bytes())?.strip_prefix(b"="))
        .filter(|value| !value.is_empty())
}

impl Processes {
    pub(crate) fn below(server: u32) -> Self {
        Self::at(
            PathBuf::from("/proc"),
            server,
            rustix::param::clock_ticks_per_second(),
            rustix::param::page_size() as u64,
        )
    }

    fn at(proc: PathBuf, server: u32, ticks_per_second: u64, page_bytes: u64) -> Self {
        Self {
            proc,
            server,
            ticks_per_second: ticks_per_second.max(1),
            page_bytes,
        }
    }

    fn file(&self, pid: u32, name: &str) -> Vec<u8> {
        fs::read(self.proc.join(format!("{pid}/{name}"))).unwrap_or_default()
    }

    /// The processes each thread of `pid` has started.
    fn children(&self, pid: u32) -> Vec<u32> {
        let Ok(threads) = fs::read_dir(self.proc.join(format!("{pid}/task"))) else {
            return Vec::new();
        };
        let mut children = Vec::new();
        for thread in threads.flatten() {
            let list = fs::read_to_string(thread.path().join("children")).unwrap_or_default();
            children.extend(
                list.split_ascii_whitespace()
                    .filter_map(|child| child.parse::<u32>().ok()),
            );
        }
        children.sort_unstable();
        children
    }

    /// What the server's child `pid` is, if it is an agent: its name and thread.
    fn kind(&self, pid: u32, own: &[u8]) -> Option<(&'static str, Option<String>)> {
        let environment = self.file(pid, "environ");
        // What the server was itself started with says nothing about a child.
        let set = |name: &str| {
            variable(&environment, name).filter(|value| variable(own, name) != Some(*value))
        };
        let thread = || set(THREAD).map(|id| String::from_utf8_lossy(id).into_owned());
        if set(CLAUDE_MARKER).is_some() {
            return Some(("claude", thread()));
        }
        // One app-server serves many threads.
        if set(CODEX_MARKER).is_some() {
            return Some(("codex", None));
        }
        if variable(&environment, TERMINAL.0) == Some(TERMINAL.1.as_bytes())
            && set(THREAD).is_some()
        {
            return Some((sampler::TERMINAL, thread()));
        }
        let name = self.file(pid, "comm");
        let name = String::from_utf8_lossy(&name);
        let browser = ["chrom", "headless_shell"]
            .iter()
            .any(|one| name.contains(one));
        browser.then_some(("preview-browser", None))
    }
}

/// The agents of this server.
pub(crate) struct Here {
    pub processes: Processes,
    pub scopes: Want<AgentScopes>,
}

#[async_trait]
impl Agents for Here {
    async fn groups(&self) -> Option<AgentGroups> {
        self.scopes.get()?.groups().await
    }

    fn read(&self, slice: Option<&str>) -> Vec<Agent> {
        self.processes.read(slice)
    }
}

impl Processes {
    /// Whether `pid` is known to be in a control group outside `slice`. One that
    /// cannot be told is left out: it could be there twice.
    fn is_outside(&self, pid: u32, slice: &str) -> bool {
        let groups = self.file(pid, "cgroup");
        let groups = String::from_utf8_lossy(&groups);
        let group = groups.lines().find_map(|line| line.strip_prefix("0::"));
        group.is_some_and(|group| {
            let below = group.strip_prefix(slice);
            !below.is_some_and(|below| below.is_empty() || below.starts_with('/'))
        })
    }

    fn read(&self, slice: Option<&str>) -> Vec<Agent> {
        let own = self.file(self.server, "environ");
        let mut agents = Vec::new();
        for root in self.children(self.server) {
            let Some((agent, thread_id)) = self.kind(root, &own) else {
                continue;
            };
            if slice.is_some_and(|slice| !self.is_outside(root, slice)) {
                continue;
            }
            let (mut ticks, mut pages, mut started) = (0, 0, None);
            let mut waiting = vec![root];
            let mut seen = 0;
            while let Some(pid) = waiting.pop() {
                let stat = String::from_utf8_lossy(&self.file(pid, "stat")).into_owned();
                // Gone by now.
                let Some(one) = used(&stat) else { continue };
                ticks += one.ticks;
                pages += one.rss_pages;
                started.get_or_insert(one.started);
                seen += 1;
                // A pid taken again could close a circle.
                if seen > 4096 {
                    break;
                }
                waiting.extend(self.children(pid));
            }
            let Some(started) = started else { continue };
            agents.push(Agent {
                key: format!("{root}:{started}"),
                agent: agent.to_owned(),
                thread_id,
                memory_bytes: pages * self.page_bytes,
                cpu_micros: Some(ticks * 1_000_000 / self.ticks_per_second),
            });
        }
        agents
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use talia_agent_scope::scripted::{Scripted, Unit};
    use talia_agent_scope::{AgentGroup, Launch, names};
    use talia_prims::{SystemClock, SystemRandom, Uuids};

    use super::*;

    fn process(proc: &Path, pid: u32, environment: &[&str], ticks: u64, pages: u64, kids: &str) {
        let folder = proc.join(format!("{pid}/task/{pid}"));
        fs::create_dir_all(&folder).expect("a folder");
        fs::write(folder.join("children"), kids).expect("the children");
        let environment: String = environment.iter().map(|one| format!("{one}\0")).collect();
        fs::write(proc.join(format!("{pid}/environ")), environment).expect("the environment");
        fs::write(proc.join(format!("{pid}/comm")), "sh\n").expect("the name");
        let stat =
            format!("{pid} (sh) S 1 1 1 0 -1 0 0 0 0 0 {ticks} 1 2 3 20 0 1 0 500 1000 {pages} 0");
        fs::write(proc.join(format!("{pid}/stat")), stat).expect("the stat");
    }

    #[test]
    fn agents_are_told_apart_and_counted_with_what_they_started() {
        let folder = tempfile::tempdir().expect("a folder");
        let proc = folder.path();
        // The server itself was started by a terminal of another thread.
        let own = ["TERM_PROGRAM=t3code", "T3CODE_THREAD_ID=outer"];
        process(proc, 10, &own, 0, 1, "11 12 13 14");
        let claude = [
            "T3CODE_CLAUDE_CLI=one",
            "T3CODE_THREAD_ID=thread:a",
            "SECRET=no",
        ];
        process(proc, 11, &claude, 100, 10, "21");
        process(proc, 21, &claude, 200, 30, "");
        process(proc, 12, &["TALIA_CODEX_APP_SERVER=two"], 0, 5, "");
        let terminal = ["TERM_PROGRAM=t3code", "T3CODE_THREAD_ID=thread:b"];
        process(proc, 13, &terminal, 0, 2, "");
        // The server's own git, with nothing but what the server has.
        process(proc, 14, &own, 900, 900, "");

        let found = Processes::at(proc.to_owned(), 10, 100, 4096).read(None);
        let seen: Vec<_> = found
            .iter()
            .map(|one| {
                (
                    one.agent.as_str(),
                    one.thread_id.as_deref(),
                    one.memory_bytes,
                    one.cpu_micros,
                )
            })
            .collect();
        assert_eq!(
            seen,
            [
                ("claude", Some("thread:a"), 40 * 4096, Some(3_120_000)),
                ("codex", None, 5 * 4096, Some(60_000)),
                ("terminal", Some("thread:b"), 2 * 4096, Some(60_000)),
            ]
        );
    }

    /// A server with one Claude below it, seen by its processes.
    fn here(proc: &Path, scopes: Want<AgentScopes>) -> Here {
        process(proc, 10, &[], 0, 1, "11");
        let claude = ["T3CODE_CLAUDE_CLI=one", "T3CODE_THREAD_ID=thread:a"];
        process(proc, 11, &claude, 100, 10, "");
        Here {
            processes: Processes::at(proc.to_owned(), 10, 100, 4096),
            scopes,
        }
    }

    #[tokio::test]
    async fn without_scopes_agents_are_their_processes() {
        let folder = tempfile::tempdir().expect("a folder");
        let off = Want::ready(Arc::new(AgentScopes::default()));
        for scopes in [off, Want::absent()] {
            let here = here(folder.path(), scopes);
            assert_eq!(here.groups().await, None);
            let found = here.read(None);
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].thread_id.as_deref(), Some("thread:a"));
        }
    }

    #[tokio::test]
    async fn with_scopes_agents_are_the_groups_in_the_servers_slice() {
        let folder = tempfile::tempdir().expect("a folder");
        let systemd = Scripted::new(&folder.path().join("systemd")).expect("the scripts");
        systemd.program("agent", "").expect("a program");
        let clock = Arc::new(SystemClock::new());
        let uuids = Arc::new(Uuids::new(Arc::new(SystemRandom), clock.clone()));
        let host = systemd.host(clock, uuids);
        let scopes = AgentScopes::on(move || host.clone());
        let here = here(
            &folder.path().join("proc"),
            Want::ready(Arc::new(scopes.clone())),
        );
        // Before the first agent the slice is not there: then the processes.
        assert_eq!(here.groups().await, None);

        let env = systemd.env();
        let mut units = Vec::new();
        for (name, survives_restart) in [("claude", false), ("terminal", true)] {
            let launch = Launch {
                command: "agent",
                args: &[],
                name,
                thread: (name == "claude").then_some("thread:a"),
                env: &env,
                survives_restart,
                shared: false,
            };
            units.extend(scopes.wrap(launch).await.unit);
        }
        let slice = format!("/user.slice/{}", names::AGENTS_SLICE);
        let owned = names::owned_slice(&systemd.state_dir().display().to_string());
        let group = |path: String| Unit {
            group: Some(path),
            ..Unit::default()
        };
        let agents = format!("{slice}/{owned}/{}", units[0]);
        let made = [
            (names::AGENTS_SLICE, group(slice.clone())),
            (&units[0], group(agents.clone())),
            (&units[1], group(format!("{slice}/{}", units[1]))),
        ];
        for (name, unit) in made {
            systemd.unit(name, &unit).expect("a unit");
        }
        // As upstream: what a person runs in a terminal is no agent.
        let scopes = vec![AgentGroup {
            path: agents,
            thread: Some("thread:a".to_owned()),
            agent: "claude".to_owned(),
        }];
        let groups = Some(AgentGroups {
            slice: slice.clone(),
            scopes,
        });
        assert_eq!(here.groups().await, groups);

        // The Claude in the scope is not listed again by its process, one that
        // systemd gave no scope is.
        let proc = folder.path().join("proc");
        process(&proc, 10, &[], 0, 1, "11 12 13");
        let other = ["T3CODE_CLAUDE_CLI=two", "T3CODE_THREAD_ID=thread:b"];
        process(&proc, 12, &other, 100, 10, "");
        process(&proc, 13, &other, 100, 10, "");
        let in_group = |pid: u32, group: &str| {
            fs::write(proc.join(format!("{pid}/cgroup")), format!("0::{group}\n"))
        };
        in_group(11, &format!("{}/init", units_path(&groups))).expect("a group");
        in_group(12, "/user.slice/server.service").expect("a group");
        // Its name only starts like the slice's.
        in_group(13, &format!("{slice}x")).expect("a group");
        let keys = |found: Vec<Agent>| found.into_iter().map(|it| it.key).collect::<Vec<_>>();
        assert_eq!(keys(here.read(Some(&slice))), ["12:500", "13:500"]);

        // The user's manager ends and takes the slice along.
        fs::remove_dir_all(systemd.cgroups().join(&slice[1..])).expect("no slice");
        assert_eq!(here.groups().await, None);
        assert_eq!(here.read(None).len(), 3);
    }

    fn units_path(groups: &Option<AgentGroups>) -> &str {
        let groups = groups.as_ref().expect("the groups");
        &groups.scopes[0].path
    }
}
