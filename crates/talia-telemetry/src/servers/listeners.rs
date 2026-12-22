//! Who listens on this machine, and whose it is (`preview/PortScanner.ts`): a
//! server a terminal runs, one an agent started, or nobody's.
//!
//! Linux reads `/proc`; elsewhere `lsof` and `ps` are asked, as upstream does.
//! The other path is not tested on such a machine, only its parsers here.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use talia_contracts::{ThreadId, TrimmedNonEmptyString};
use talia_contracts_rpc::{
    DiscoveredLocalServer, DiscoveredLocalServerAgent, DiscoveredLocalServerTerminal,
};
use talia_kernel::RunningShell;

use crate::procfs::{Procfs, Stat};

/// Agents launch with this set to their thread, and every job they start
/// inherits it.
const AGENT_THREAD_ENV: &str = "T3CODE_THREAD_ID";
/// Set beside it on a stdio MCP server an agent CLI starts outside its own
/// process group.
const AGENT_MCP_SERVER_ENV: &str = "T3CODE_MCP_SERVER";
/// A browser an agent's tool drives listens only for DevTools, which is not a
/// page to preview.
const DEVTOOLS_PORT_ARGUMENT: &str = "--remote-debugging-port=";
const PROC_FD_WALK_LIMIT: usize = 50_000;
const SOCKET_OWNER_ATTEMPTS: u32 = 3;

/// Whose a listener is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Owner {
    Terminal {
        thread_id: ThreadId,
        terminal_id: TrimmedNonEmptyString,
    },
    Agent {
        thread_id: ThreadId,
    },
}

pub type Owners = HashMap<u32, Owner>;

/// A listener as the wire has it.
pub fn server(
    port: u16,
    process_name: Option<&str>,
    pid: Option<u32>,
    owner: Option<&Owner>,
) -> Option<DiscoveredLocalServer> {
    let mut server = DiscoveredLocalServer {
        host: TrimmedNonEmptyString::new("localhost").ok()?,
        port: u64::from(port),
        url: TrimmedNonEmptyString::new(format!("http://localhost:{port}")).ok()?,
        process_name: process_name.and_then(|name| TrimmedNonEmptyString::new(name).ok()),
        pid: pid.map(u64::from),
        terminal: None,
        agent: Some(None),
    };
    own(&mut server, owner);
    Some(server)
}

fn own(server: &mut DiscoveredLocalServer, owner: Option<&Owner>) {
    server.terminal = None;
    server.agent = Some(None);
    match owner {
        Some(Owner::Terminal {
            thread_id,
            terminal_id,
        }) => {
            server.terminal = Some(DiscoveredLocalServerTerminal {
                thread_id: thread_id.clone(),
                terminal_id: terminal_id.clone(),
            });
        }
        Some(Owner::Agent { thread_id }) => {
            server.agent = Some(Some(DiscoveredLocalServerAgent {
                thread_id: thread_id.clone(),
            }));
        }
        None => {}
    }
}

pub fn is_owned(server: &DiscoveredLocalServer) -> bool {
    server.terminal.is_some() || server.agent.as_ref().is_some_and(Option::is_some)
}

/// A wildcard or loopback address of `/proc/net/tcp`, where each 32-bit word of
/// the hex is little-endian.
fn proc_local_address(hex: &str) -> bool {
    match hex.len() {
        8 => hex == "00000000" || hex == "0100007F",
        32 => {
            hex.bytes().all(|byte| byte == b'0')
                || hex == "00000000000000000000000001000000"
                || (hex.starts_with("0000000000000000FFFF0000")
                    && hex.get(24..).is_some_and(proc_local_address))
        }
        _ => false,
    }
}

/// The port and socket of each listener in `/proc/net/tcp` or `tcp6`.
fn parse_proc_net_tcp(text: &str) -> Vec<(u16, u64)> {
    let listening = |line: &str| {
        let fields: Vec<&str> = line.split_ascii_whitespace().collect();
        let (address, port) = fields.get(1)?.split_once(':')?;
        if *fields.get(3)? != "0A" || !proc_local_address(&address.to_ascii_uppercase()) {
            return None;
        }
        let port = u16::from_str_radix(port, 16)
            .ok()
            .filter(|port| *port > 0)?;
        Some((port, fields.get(9)?.parse().ok()?))
    };
    text.lines().skip(1).filter_map(listening).collect()
}

fn has_proc_net_header(text: &str) -> bool {
    let header: Vec<&str> = text
        .lines()
        .next()
        .unwrap_or_default()
        .split_ascii_whitespace()
        .collect();
    matches!(
        header.as_slice(),
        [
            "sl",
            "local_address",
            "rem_address" | "remote_address",
            "st",
            ..
        ]
    )
}

#[derive(Clone, Debug)]
struct SocketOwner {
    pid: u32,
    name: Option<String>,
}

/// A listener with an agent thread in its environment. An agent CLI has that
/// environment too, but its own ports are not servers it started.
#[derive(Clone, Debug, PartialEq, Eq)]
struct AgentListener {
    thread_id: ThreadId,
    is_agent_cli: bool,
}

/// What earlier scans found out and need not ask again.
#[derive(Debug, Default)]
pub struct Caches {
    sockets: HashMap<u64, SocketOwner>,
    misses: HashMap<u64, u32>,
    /// By pid: a process keeps its launch environment, so it is read once while
    /// it listens.
    agents: HashMap<u32, Option<AgentListener>>,
}

impl Caches {
    /// Forgets everything about who owns what: unscanned pids can be reused.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Asks again about one process, before it is signaled.
    pub fn forget(&mut self, pid: u32) {
        self.sockets.retain(|_, owner| owner.pid != pid);
        self.agents.remove(&pid);
    }
}

/// Every process of each running terminal (`registerTerminalProcesses`): its
/// shell and all below it.
pub fn terminal_owners(shells: &[RunningShell], parents: &[(u32, u32)]) -> Owners {
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for &(pid, parent) in parents {
        children.entry(parent).or_default().push(pid);
    }
    let mut owners = Owners::new();
    for shell in shells {
        let Ok(terminal_id) = TrimmedNonEmptyString::new(shell.terminal_id.as_str()) else {
            continue;
        };
        let owner = Owner::Terminal {
            thread_id: shell.thread_id.clone(),
            terminal_id,
        };
        let mut pending = vec![shell.pid];
        let mut seen = HashSet::new();
        while let Some(pid) = pending.pop() {
            if seen.insert(pid) {
                owners.insert(pid, owner.clone());
                pending.extend(children.get(&pid).into_iter().flatten());
            }
        }
    }
    owners
}

fn thread_of<'a>(entries: impl Iterator<Item = &'a str>) -> Option<ThreadId> {
    let value = entries
        .filter_map(|entry| entry.strip_prefix(AGENT_THREAD_ENV)?.strip_prefix('='))
        .next()?;
    ThreadId::new(value.trim()).ok()
}

/// Whether `--remote-debugging-port=` starts an argument.
fn drives_devtools(command_line: &str) -> bool {
    command_line
        .match_indices(DEVTOOLS_PORT_ARGUMENT)
        .any(|(at, _)| {
            command_line
                .get(..at)
                .and_then(|before| before.chars().next_back())
                .is_none_or(|before| before.is_whitespace() || before == '\0')
        })
}

/// `readProcListener`.
fn agent_of(proc: &Procfs, pid: u32, server_pid: u32) -> Option<AgentListener> {
    let environ = proc.text(pid, "environ")?;
    let thread_id = thread_of(environ.split('\0'))?;
    if drives_devtools(&proc.text(pid, "cmdline").unwrap_or_default()) {
        return None;
    }
    // Whether `cli` or the leader of its group is a child of this server.
    let agent_cli = |cli: u32| {
        let stat = proc.stat(cli);
        let from_server =
            |stat: &Option<Stat>| stat.as_ref().is_some_and(|s| s.parent == server_pid);
        let leader = match &stat {
            Some(own) if own.group != cli => proc.stat(own.group),
            _ => stat.clone(),
        };
        let is = from_server(&stat) || from_server(&leader);
        (stat, is)
    };
    let (stat, mut is_agent_cli) = agent_cli(pid);
    let marked = || {
        environ.split('\0').any(|entry| {
            entry
                .strip_prefix(AGENT_MCP_SERVER_ENV)
                .is_some_and(|rest| rest.starts_with('='))
        })
    };
    if !is_agent_cli
        && let Some(stat) = stat.filter(|stat| stat.group == pid)
        && marked()
    {
        is_agent_cli = agent_cli(stat.parent).1;
    }
    Some(AgentListener {
        thread_id,
        is_agent_cli,
    })
}

/// `withAgentOwners`: the terminals' owners, and an agent's for the other
/// listeners that have one.
fn with_agents(
    caches: &mut Caches,
    terminals: &Owners,
    pids: &BTreeSet<u32>,
    read: impl FnOnce(&[u32]) -> HashMap<u32, Option<AgentListener>>,
) -> Owners {
    let wanted: Vec<u32> = pids
        .iter()
        .copied()
        .filter(|pid| !terminals.contains_key(pid))
        .collect();
    let unread: Vec<u32> = wanted
        .iter()
        .copied()
        .filter(|pid| !caches.agents.contains_key(pid))
        .collect();
    let mut found = match unread.is_empty() {
        true => HashMap::new(),
        false => read(&unread),
    };
    let mut next = HashMap::new();
    for pid in wanted {
        let listener = caches
            .agents
            .get(&pid)
            .cloned()
            .or_else(|| found.remove(&pid));
        if let Some(listener) = listener {
            next.insert(pid, listener);
        }
    }
    caches.agents = next;
    let mut owners = terminals.clone();
    for (&pid, listener) in &caches.agents {
        if let Some(agent) = listener.as_ref().filter(|agent| !agent.is_agent_cli) {
            let thread_id = agent.thread_id.clone();
            owners.insert(pid, Owner::Agent { thread_id });
        }
    }
    owners
}

/// Who holds each of these sockets, by walking the open files of every process.
/// `None` when the walk gave up before it had them all.
fn find_socket_owners(proc: &Procfs, sockets: &HashSet<u64>) -> Option<HashMap<u64, SocketOwner>> {
    let mut owners = HashMap::new();
    let mut budget = PROC_FD_WALK_LIMIT;
    for pid in proc.pids().ok()? {
        if owners.len() == sockets.len() || budget == 0 {
            break;
        }
        let folder = proc.path(format!("{pid}/fd"));
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        let mut matched = Vec::new();
        for entry in entries.flatten().take(budget) {
            budget -= 1;
            let Ok(link) = std::fs::read_link(entry.path()) else {
                continue;
            };
            let socket = link
                .to_str()
                .and_then(|link| link.strip_prefix("socket:[")?.strip_suffix(']'))
                .and_then(|inode| inode.parse::<u64>().ok());
            if let Some(inode) = socket
                && sockets.contains(&inode)
                && !owners.contains_key(&inode)
            {
                matched.push(inode);
            }
        }
        if matched.is_empty() {
            continue;
        }
        let name = proc.text(pid, "comm").map(|name| name.trim().to_owned());
        for inode in matched {
            let name = name.clone().filter(|name| !name.is_empty());
            owners.insert(inode, SocketOwner { pid, name });
        }
    }
    (budget > 0 || owners.len() == sockets.len()).then_some(owners)
}

/// The port and socket of each listener of `/proc`, with whose each holder is.
type ProcListeners = (Vec<(u16, u64)>, Owners);

/// `None` when `/proc` cannot answer.
fn proc_listeners(
    proc: &Procfs,
    caches: &mut Caches,
    terminals: &Owners,
    server_pid: u32,
) -> Option<ProcListeners> {
    let mut tables = Vec::new();
    for name in ["net/tcp", "net/tcp6"] {
        match std::fs::read_to_string(proc.path(name)) {
            Ok(table) => tables.push(table),
            // Kernels without IPv6 have no tcp6; a denied table can hide
            // listeners on a shared port.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
    }
    if tables.is_empty() || !tables.iter().all(|table| has_proc_net_header(table)) {
        return None;
    }
    let listeners: Vec<(u16, u64)> = tables
        .iter()
        .flat_map(|table| parse_proc_net_tcp(table))
        .collect();
    let sockets: HashSet<u64> = listeners.iter().map(|&(_, inode)| inode).collect();
    // Walk open files only for unowned sockets; stop after repeated misses, for
    // inaccessible or exited processes.
    let unseen: HashSet<u64> = sockets
        .iter()
        .copied()
        .filter(|inode| {
            !caches.sockets.contains_key(inode)
                && caches.misses.get(inode).copied().unwrap_or(0) < SOCKET_OWNER_ATTEMPTS
        })
        .collect();
    let found = match unseen.is_empty() {
        true => HashMap::new(),
        false => find_socket_owners(proc, &unseen)?,
    };
    caches.sockets.retain(|inode, _| sockets.contains(inode));
    caches.misses.retain(|inode, _| sockets.contains(inode));
    for inode in &unseen {
        if !found.contains_key(inode) {
            *caches.misses.entry(*inode).or_default() += 1;
        }
    }
    caches.sockets.extend(found);
    let pids: BTreeSet<u32> = caches.sockets.values().map(|owner| owner.pid).collect();
    let owners = with_agents(caches, terminals, &pids, |unread| {
        unread
            .iter()
            .map(|&pid| (pid, agent_of(proc, pid, server_pid)))
            .collect()
    });
    Some((listeners, owners))
}

/// The threads whose agent has a listener, whoever else listens on its port
/// (`hasAgentServerForThreads`). Every owner is asked for anew: a process id
/// used again must not count.
pub fn proc_agents(proc: &Procfs, terminals: &Owners, server_pid: u32) -> Option<Owners> {
    let listeners = proc_listeners(proc, &mut Caches::default(), terminals, server_pid);
    listeners.map(|(_, owners)| owners)
}

/// `scanProcListeners`. `None` when `/proc` cannot answer.
pub fn scan_proc(
    proc: &Procfs,
    caches: &mut Caches,
    terminals: &Owners,
    server_pid: u32,
) -> Option<Vec<DiscoveredLocalServer>> {
    let (listeners, owners) = proc_listeners(proc, caches, terminals, server_pid)?;
    let mut seen: BTreeMap<u16, DiscoveredLocalServer> = BTreeMap::new();
    for (port, inode) in listeners {
        let socket = caches.sockets.get(&inode);
        let owner = socket.and_then(|socket| owners.get(&socket.pid));
        let existing = seen.get_mut(&port);
        if let Some(existing) = existing
            && (existing.pid.is_some() || socket.is_none())
        {
            if owner.is_none() {
                own(existing, None);
            }
            continue;
        }
        // A second listener on the port says it is shared: nobody's.
        let owner = owner.filter(|_| !seen.contains_key(&port));
        let name = socket.and_then(|socket| socket.name.as_deref());
        if let Some(server) = server(port, name, socket.map(|socket| socket.pid), owner) {
            seen.insert(port, server);
        }
    }
    Some(seen.into_values().collect())
}

/// `parsePortFromLsofName`: `*:3000`, `127.0.0.1:3000` or `[::1]:3000`.
fn lsof_port(name: &str) -> Option<u16> {
    let first = name.split(' ').next()?.trim();
    let (host, port) = first.rsplit_once(':')?;
    let local = matches!(
        host,
        "localhost" | "127.0.0.1" | "0.0.0.0" | "::1" | "*" | "[::]" | "[::1]"
    );
    local
        .then(|| port.parse().ok().filter(|port| *port > 0))
        .flatten()
}

/// The processes holding a listener in `lsof -F pcn` output.
pub fn lsof_process_ids(output: &str) -> BTreeSet<u32> {
    let mut pids = BTreeSet::new();
    let mut pid = None;
    for line in output.split('\n') {
        if let Some(value) = line.strip_prefix('p') {
            pid = value.parse::<u32>().ok().filter(|pid| *pid > 0);
        } else if let (Some(value), Some(pid)) = (line.strip_prefix('n'), pid)
            && lsof_port(value).is_some()
        {
            pids.insert(pid);
        }
    }
    pids
}

/// `parseLsofOutput`.
pub fn parse_lsof(output: &str, owners: &Owners) -> Vec<DiscoveredLocalServer> {
    let mut seen: BTreeMap<u16, DiscoveredLocalServer> = BTreeMap::new();
    let mut pid = None;
    let mut name: Option<&str> = None;
    for line in output.split('\n') {
        let Some(tag) = line.chars().next() else {
            continue;
        };
        let value = line.get(tag.len_utf8()..).unwrap_or_default();
        match tag {
            'p' => {
                pid = value.parse::<u32>().ok().filter(|pid| *pid > 0);
                name = None;
            }
            'c' => name = Some(value.trim()),
            'n' => {
                let Some(port) = lsof_port(value) else {
                    continue;
                };
                let owner = pid.and_then(|pid| owners.get(&pid));
                if let Some(existing) = seen.get_mut(&port) {
                    if owner.is_none() {
                        own(existing, None);
                    }
                    continue;
                }
                if let Some(server) = server(port, name, pid, owner) {
                    seen.insert(port, server);
                }
            }
            _ => {}
        }
    }
    seen.into_values().collect()
}

/// `ps -o pid=,ppid=,pgid=`: each process, its parent and its group.
pub fn parse_ps_table(output: &str) -> BTreeMap<u32, (u32, u32)> {
    let row = |line: &str| {
        let mut fields = line.split_ascii_whitespace().map(str::parse::<u32>);
        let pid = fields.next()?.ok()?;
        Some((pid, (fields.next()?.ok()?, fields.next()?.ok()?)))
    };
    output.lines().filter_map(row).collect()
}

/// One line of macOS `ps -E -o pid=,ppid=,pgid=,command=`, which appends each
/// process's launch environment to its arguments.
#[derive(Debug, PartialEq, Eq)]
struct PsRow {
    parent: u32,
    group: u32,
    thread_id: Option<ThreadId>,
    mcp_server: bool,
}

fn parse_ps_environment(output: &str) -> BTreeMap<u32, PsRow> {
    let row = |line: &str| {
        let mut rest = line.trim_start();
        let mut numbers = [0_u32; 3];
        for number in &mut numbers {
            let (field, after) = rest.split_once(char::is_whitespace)?;
            *number = field.parse().ok()?;
            rest = after.trim_start();
        }
        let [pid, parent, group] = numbers;
        let words = || rest.split_whitespace();
        let thread_id = thread_of(words()).filter(|_| !drives_devtools(rest));
        let mcp_server = words().any(|word| {
            word.strip_prefix(AGENT_MCP_SERVER_ENV)
                .is_some_and(|value| value.starts_with('='))
        });
        Some((
            pid,
            PsRow {
                parent,
                group,
                thread_id,
                mcp_server,
            },
        ))
    };
    output.lines().filter_map(row).collect()
}

/// Runs `ps` with these arguments and gives what it wrote.
pub type Ps<'a> = dyn Fn(&[String]) -> Option<String> + 'a;

fn joined(pids: impl IntoIterator<Item = u32>) -> Option<String> {
    let pids: BTreeSet<String> = pids.into_iter().map(|pid| pid.to_string()).collect();
    (!pids.is_empty()).then(|| pids.into_iter().collect::<Vec<_>>().join(","))
}

/// `readPsListeners`.
fn ps_agents(ps: &Ps<'_>, unread: &[u32], server_pid: u32) -> HashMap<u32, Option<AgentListener>> {
    let ask = |args: &[&str], pids: Option<String>| {
        let mut args: Vec<String> = args.iter().map(|&arg| arg.to_owned()).collect();
        args.push("-p".to_owned());
        args.push(pids?);
        ps(&args)
    };
    let environment = ["-E", "-ww", "-o", "pid=,ppid=,pgid=,command="];
    let Some(output) = ask(&environment, joined(unread.iter().copied())) else {
        return HashMap::new();
    };
    let rows = parse_ps_environment(&output);
    let parents = |pids: Option<String>| -> BTreeMap<u32, u32> {
        let output = ask(&["-o", "pid=,ppid="], pids).unwrap_or_default();
        let pair = |line: &str| {
            let mut fields = line.split_ascii_whitespace().map(str::parse::<u32>);
            Some((fields.next()?.ok()?, fields.next()?.ok()?))
        };
        output.lines().filter_map(pair).collect()
    };
    let leaders = parents(joined(rows.values().filter_map(|row| {
        (row.thread_id.is_some() && !rows.contains_key(&row.group)).then_some(row.group)
    })));
    let starters = joined(rows.iter().filter_map(|(&pid, row)| {
        (row.thread_id.is_some() && row.mcp_server && row.group == pid).then_some(row.parent)
    }))
    .and_then(|pids| ask(&["-o", "pid=,ppid=,pgid="], Some(pids)))
    .map(|output| parse_ps_table(&output))
    .unwrap_or_default();
    let starter_leaders =
        parents(joined(starters.iter().filter_map(|(&pid, &(_, group))| {
            (group != pid).then_some(group)
        })));
    let by_server = |parent: Option<u32>| parent == Some(server_pid);
    let started_by_cli = |starter: u32| {
        starters.get(&starter).is_some_and(|&(parent, group)| {
            by_server(Some(parent)) || by_server(starter_leaders.get(&group).copied())
        })
    };
    rows.iter()
        .map(|(&pid, row)| {
            let listener = row.thread_id.clone().map(|thread_id| AgentListener {
                thread_id,
                is_agent_cli: by_server(Some(row.parent))
                    || by_server(
                        rows.get(&row.group)
                            .map(|leader| leader.parent)
                            .or_else(|| leaders.get(&row.group).copied()),
                    )
                    || (row.mcp_server && row.group == pid && started_by_cli(row.parent)),
            });
            (pid, listener)
        })
        .collect()
}

/// [`proc_agents`] over `lsof`'s output.
pub fn lsof_agents(output: &str, terminals: &Owners, server_pid: u32, ps: &Ps<'_>) -> Owners {
    let pids = lsof_process_ids(output);
    with_agents(&mut Caches::default(), terminals, &pids, |unread| {
        ps_agents(ps, unread, server_pid)
    })
}

/// The listeners of `lsof`'s output, for machines without `/proc`.
pub fn scan_lsof(
    output: &str,
    caches: &mut Caches,
    terminals: &Owners,
    server_pid: u32,
    ps: &Ps<'_>,
) -> Vec<DiscoveredLocalServer> {
    let pids = lsof_process_ids(output);
    let owners = with_agents(caches, terminals, &pids, |unread| {
        ps_agents(ps, unread, server_pid)
    });
    parse_lsof(output, &owners)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode";

    fn row(address: &str, state: &str, inode: u64) -> String {
        format!(
            "   0: {address} 00000000:0000 {state} 00000000:00000000 00:00000000 00000000  1000        0 {inode} 1"
        )
    }

    #[test]
    fn only_local_listeners_count() {
        let table = [
            HEADER.to_owned(),
            row("0100007F:1F90", "0A", 1),
            row("00000000:0050", "0A", 2),
            row("00000000000000000000000000000000:0051", "0A", 3),
            row("00000000000000000000000001000000:0052", "0A", 4),
            row("0000000000000000FFFF00000100007F:0053", "0A", 5),
            // Another address of the machine, a connection, and port zero.
            row("0101A8C0:0054", "0A", 6),
            row("0100007F:0055", "01", 7),
            row("0100007F:0000", "0A", 8),
        ]
        .join("\n");
        assert!(has_proc_net_header(&table));
        assert_eq!(
            parse_proc_net_tcp(&table),
            [(8080, 1), (80, 2), (81, 3), (82, 4), (83, 5)]
        );
        assert!(!has_proc_net_header("Active Internet connections"));
    }

    #[test]
    fn devtools_is_an_argument_not_a_word() {
        assert!(drives_devtools("chrome\0--remote-debugging-port=9222\0"));
        assert!(drives_devtools("chrome --remote-debugging-port=0"));
        assert!(!drives_devtools("grep\0x--remote-debugging-port=1\0"));
        assert!(!drives_devtools("node\0server.js"));
    }

    #[test]
    fn ps_output_names_the_thread_and_the_command_line() {
        let rows = parse_ps_environment(
            "  10  1  10 node server.js PATH=/bin T3CODE_THREAD_ID=thread:a\n\
             \x20 11  1  11 chrome --remote-debugging-port=1 T3CODE_THREAD_ID=thread:b\n\
             \x20 12  4  12 mcp T3CODE_THREAD_ID=thread:c T3CODE_MCP_SERVER=1\n",
        );
        let thread = |pid| {
            rows.get(&pid)
                .and_then(|row| row.thread_id.as_ref())
                .map(ThreadId::as_str)
        };
        assert_eq!(thread(10), Some("thread:a"));
        assert_eq!(thread(11), None);
        assert!(
            rows.get(&12)
                .is_some_and(|row| row.mcp_server && row.parent == 4)
        );
    }

    #[test]
    fn a_terminals_processes_are_everything_below_its_shell() {
        let shell = RunningShell {
            thread_id: ThreadId::new("thread:a").expect("an id"),
            terminal_id: "term-1".into(),
            pid: 10,
        };
        let owners = terminal_owners(&[shell], &[(10, 1), (11, 10), (12, 11), (13, 1)]);
        let mut pids: Vec<u32> = owners.keys().copied().collect();
        pids.sort_unstable();
        assert_eq!(pids, [10, 11, 12]);
    }
}
