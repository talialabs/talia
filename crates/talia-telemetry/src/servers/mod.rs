//! The local servers a client can open (`preview/PortScanner.ts`,
//! `subscribeDiscoveredLocalServers`): looked for every three seconds while
//! somebody is subscribed and looking.

mod listeners;
mod stop;
mod web;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Need, RpcError, RpcRequest, RpcSink, Streaming, Want};
use talia_contracts::ThreadId;
use talia_contracts_rpc::DiscoveredLocalServer;
use talia_kernel::{AgentServers, CommandStops, Env, RunningShell, TerminalActivity};
use talia_prims::timeout;
use tokio::sync::mpsc;

use crate::activity::Policy;
use crate::procfs::Procfs;
use crate::signal::SignalProcess;
use listeners::{Caches, Owner};
pub use stop::{GroupSignal, SignalGroup, StopRefusal};
use web::{Prober, Snapshot};

const POLL_INTERVAL: Duration = Duration::from_secs(3);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);
const LSOF_MAX_OUTPUT: usize = 1024 * 1024;
const PS_MAX_OUTPUT: usize = 8 * 1024 * 1024;
const SHELL_COMMAND_NOT_FOUND: i32 = 127;

/// Which machine is looked at.
#[derive(Clone)]
pub struct Machine {
    pub proc: Procfs,
    /// The server's own process.
    pub server_pid: u32,
    /// Whether `/proc` answers. Elsewhere `lsof` and `ps` are asked.
    pub linux: bool,
    /// `T3CODE_PORT_DISCOVERY` is not `0`: listeners are looked for, not only
    /// configured addresses.
    pub listeners: bool,
    /// Signals a process group.
    pub signal_group: SignalGroup,
    /// Signals one process.
    pub signal_process: SignalProcess,
    /// The `PATH` that other programs are found on.
    pub programs: OsString,
    /// Where npm's public registry is.
    pub registry: String,
}

impl Machine {
    pub fn current() -> Self {
        Self {
            proc: Procfs::default(),
            server_pid: std::process::id(),
            linux: cfg!(target_os = "linux"),
            listeners: std::env::var_os("T3CODE_PORT_DISCOVERY").is_none_or(|set| set != "0"),
            signal_group: stop::signal_group(),
            signal_process: crate::signal::signal_process(),
            programs: std::env::var_os("PATH").unwrap_or_default(),
            registry: "https://registry.npmjs.org".to_owned(),
        }
    }
}

struct Subscriber {
    urls: Vec<String>,
    last: Vec<DiscoveredLocalServer>,
    changes: mpsc::UnboundedSender<Vec<DiscoveredLocalServer>>,
}

#[derive(Default)]
struct State {
    subscribers: BTreeMap<u64, Subscriber>,
    next: u64,
    retained: usize,
    polling: bool,
}

pub struct LocalServers {
    env: Need<Env>,
    terminals: Want<dyn TerminalActivity>,
    /// Told of an agent's command that a person stops.
    stops: Want<dyn CommandStops>,
    policy: Policy,
    machine: Machine,
    /// Held for a whole scan: scans do not overlap.
    prober: tokio::sync::Mutex<Prober>,
    caches: Arc<Mutex<Caches>>,
    state: Mutex<State>,
    lsof_missing: std::sync::atomic::AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What of a server a client is told again when it changes (`serversEqual`).
fn differs(left: &[DiscoveredLocalServer], right: &[DiscoveredLocalServer]) -> bool {
    let agent = |server: &DiscoveredLocalServer| {
        let agent = server.agent.as_ref().and_then(Option::as_ref);
        agent.map(|agent| agent.thread_id.clone())
    };
    left.len() != right.len()
        || left.iter().zip(right).any(|(a, b)| {
            (
                &a.host,
                a.port,
                &a.url,
                &a.process_name,
                a.pid,
                &a.terminal,
                agent(a),
            ) != (
                &b.host,
                b.port,
                &b.url,
                &b.process_name,
                b.pid,
                &b.terminal,
                agent(b),
            )
        })
}

/// What a command wrote, and how it ended.
struct Ran {
    code: Option<i32>,
    stdout: String,
}

/// Runs a command that only reads, for at most five seconds. `None` when it
/// cannot be run, takes too long or writes more than `limit`: part of an answer
/// could hide somebody's listener.
async fn run(env: &Env, program: &str, args: &[&str], limit: usize) -> Option<Ran> {
    let child = tokio::process::Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = timeout(&*env.clock, COMMAND_TIMEOUT, child).await?.ok()?;
    (output.stdout.len() <= limit).then(|| Ran {
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
    })
}

impl LocalServers {
    pub fn new(
        env: Need<Env>,
        terminals: Want<dyn TerminalActivity>,
        stops: Want<dyn CommandStops>,
        policy: Policy,
        machine: Machine,
    ) -> Arc<Self> {
        Arc::new(Self {
            env,
            terminals,
            stops,
            policy,
            machine,
            prober: tokio::sync::Mutex::default(),
            caches: Arc::default(),
            state: Mutex::default(),
            lsof_missing: std::sync::atomic::AtomicBool::new(false),
        })
    }

    fn shells(&self) -> Vec<RunningShell> {
        let terminals = self.terminals.get();
        terminals
            .map(|terminals| terminals.running_shells())
            .unwrap_or_default()
    }

    /// Each process and its parent.
    fn parents(machine: &Machine, ps: &dyn Fn(&[String]) -> Option<String>) -> Vec<(u32, u32)> {
        if machine.linux {
            let table = machine.proc.table().unwrap_or_default();
            return table.iter().map(|stat| (stat.pid, stat.parent)).collect();
        }
        let args = ["-A", "-o", "pid=,ppid=,pgid="].map(str::to_owned);
        let table = listeners::parse_ps_table(&ps(&args).unwrap_or_default());
        table
            .into_iter()
            .map(|(pid, (parent, _))| (pid, parent))
            .collect()
    }

    /// What `lsof` lists, for machines without `/proc`. `None` when it cannot
    /// be asked.
    async fn lsof(&self) -> Option<String> {
        use std::sync::atomic::Ordering;
        if self.lsof_missing.load(Ordering::Relaxed) {
            return None;
        }
        // Node raises the open-file limit and `lsof` on macOS closes every file
        // up to it.
        let lsof = "ulimit -n 256 2>/dev/null; exec lsof \"$@\"";
        let args = [
            "-c",
            lsof,
            "lsof",
            "-iTCP",
            "-sTCP:LISTEN",
            "-P",
            "-n",
            "-F",
            "pcn",
        ];
        let ran = run(self.env.get(), "/bin/sh", &args, LSOF_MAX_OUTPUT).await?;
        if ran.code == Some(SHELL_COMMAND_NOT_FOUND) {
            self.lsof_missing.store(true, Ordering::Relaxed);
            return None;
        }
        Some(ran.stdout)
    }

    /// Whose the listeners of this machine are, each holder asked anew.
    async fn agent_owners(&self) -> listeners::Owners {
        let env = Arc::clone(self.env.get());
        let shells = self.shells();
        let machine = self.machine.clone();
        if machine.linux {
            let (shells, machine) = (shells.clone(), machine.clone());
            let read = tokio::task::spawn_blocking(move || {
                let parents = match shells.is_empty() {
                    true => Vec::new(),
                    false => Self::parents(&machine, &|_| None),
                };
                let owners = listeners::terminal_owners(&shells, &parents);
                listeners::proc_agents(&machine.proc, &owners, machine.server_pid)
            });
            if let Ok(Some(found)) = read.await {
                return found;
            }
        }
        let Some(listed) = self.lsof().await else {
            return listeners::Owners::new();
        };
        let handle = tokio::runtime::Handle::current();
        let read = tokio::task::spawn_blocking(move || {
            let ps = Self::ps(&handle, &env);
            let parents = match shells.is_empty() {
                true => Vec::new(),
                false => Self::parents(&machine, &ps),
            };
            let owners = listeners::terminal_owners(&shells, &parents);
            listeners::lsof_agents(&listed, &owners, machine.server_pid, &ps)
        });
        read.await.unwrap_or_default()
    }

    /// Runs `ps` for a scan that is not on an async worker.
    fn ps<'a>(
        handle: &'a tokio::runtime::Handle,
        env: &'a Env,
    ) -> impl Fn(&[String]) -> Option<String> + 'a {
        move |args: &[String]| {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let ran = handle.block_on(run(env, "ps", &args, PS_MAX_OUTPUT));
            ran.map(|ran| ran.stdout)
        }
    }

    /// The listeners of this machine with their owners.
    async fn listeners(&self) -> Vec<DiscoveredLocalServer> {
        if !self.machine.listeners {
            return Vec::new();
        }
        let env = Arc::clone(self.env.get());
        let shells = self.shells();
        let caches = Arc::clone(&self.caches);
        let machine = self.machine.clone();
        if machine.linux {
            let (shells, caches, machine) = (shells.clone(), Arc::clone(&caches), machine.clone());
            let read = tokio::task::spawn_blocking(move || {
                let parents = match shells.is_empty() {
                    true => Vec::new(),
                    false => Self::parents(&machine, &|_| None),
                };
                let owners = listeners::terminal_owners(&shells, &parents);
                let mut caches = lock(&caches);
                listeners::scan_proc(&machine.proc, &mut caches, &owners, machine.server_pid)
            });
            if let Ok(Some(found)) = read.await {
                return found;
            }
        }
        let Some(listed) = self.lsof().await else {
            return Vec::new();
        };
        let handle = tokio::runtime::Handle::current();
        let read = tokio::task::spawn_blocking(move || {
            let ps = Self::ps(&handle, &env);
            let parents = match shells.is_empty() {
                true => Vec::new(),
                false => Self::parents(&machine, &ps),
            };
            let owners = listeners::terminal_owners(&shells, &parents);
            let mut caches = lock(&caches);
            listeners::scan_lsof(&listed, &mut caches, &owners, machine.server_pid, &ps)
        });
        read.await.unwrap_or_default()
    }

    async fn scan(&self, urls: &[String]) -> Snapshot {
        let mut prober = self.prober.lock().await;
        let listeners = self.listeners().await;
        prober
            .snapshot(listeners, urls, &self.env.get().clock)
            .await
    }

    /// Scans once for everybody and tells those whose servers changed.
    async fn poll_once(&self) {
        let mut urls: Vec<String> = Vec::new();
        {
            let state = lock(&self.state);
            if state.subscribers.is_empty() {
                return;
            }
            for subscriber in state.subscribers.values() {
                for url in &subscriber.urls {
                    if !urls.contains(url) {
                        urls.push(url.clone());
                    }
                }
            }
        }
        let snapshot = self.scan(&urls).await;
        for subscriber in lock(&self.state).subscribers.values_mut() {
            let next = web::project(&snapshot, &subscriber.urls);
            if differs(&subscriber.last, &next) {
                subscriber.last.clone_from(&next);
                let _ = subscriber.changes.send(next);
            }
        }
    }

    async fn poll(self: Arc<Self>) {
        loop {
            self.env.get().clock.sleep(POLL_INTERVAL).await;
            {
                let mut state = lock(&self.state);
                if state.retained == 0 {
                    state.polling = false;
                    return;
                }
            }
            if self.policy.somebody_looks() {
                self.poll_once().await;
            }
        }
    }

    /// Keeps the scanner going until the answer is dropped.
    fn retain(self: &Arc<Self>) -> Retention {
        let mut state = lock(&self.state);
        state.retained += 1;
        if !state.polling {
            state.polling = true;
            tokio::spawn(Arc::clone(self).poll());
        }
        Retention(Arc::clone(self))
    }

    fn list(&self, servers: &[DiscoveredLocalServer]) -> Value {
        json!({
            "servers": servers,
            "scannedAt": self.env.get().now(),
            "configuredUrlProbing": true,
        })
    }
}

struct Retention(Arc<LocalServers>);

impl Drop for Retention {
    fn drop(&mut self) {
        let mut state = lock(&self.0.state);
        state.retained = state.retained.saturating_sub(1);
        if state.retained > 0 {
            return;
        }
        drop(state);
        // Unscanned pids can be reused. After the scan under way, if any.
        let servers = Arc::clone(&self.0);
        tokio::spawn(async move {
            let _scan = servers.prober.lock().await;
            if lock(&servers.state).retained == 0 {
                lock(&servers.caches).clear();
            }
        });
    }
}

#[async_trait]
impl AgentServers for LocalServers {
    async fn listening(&self, threads: &[ThreadId]) -> bool {
        if threads.is_empty() || !self.machine.listeners {
            return false;
        }
        let owners = self.agent_owners().await;
        owners.values().any(|owner| match owner {
            Owner::Agent { thread_id } => threads.contains(thread_id),
            Owner::Terminal { .. } => false,
        })
    }
}

/// `subscribeDiscoveredLocalServers`.
pub struct Subscribe(pub Arc<LocalServers>);

/// Takes a subscriber off the list when its stream ends.
struct Listening {
    servers: Arc<LocalServers>,
    id: u64,
}

impl Drop for Listening {
    fn drop(&mut self) {
        lock(&self.servers.state).subscribers.remove(&self.id);
    }
}

#[async_trait]
impl Streaming for Subscribe {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let servers = &self.0;
        let given = request
            .payload
            .get("configuredUrls")
            .and_then(Value::as_array);
        let urls = web::normalize(given.into_iter().flatten().filter_map(Value::as_str));
        let _retention = servers.retain();
        let snapshot = servers.scan(&urls).await;
        let initial = web::project(&snapshot, &urls);
        sink.send(vec![servers.list(&initial)]).await?;
        let (changes, mut changed) = mpsc::unbounded_channel();
        let id = {
            let mut state = lock(&servers.state);
            state.next += 1;
            let id = state.next;
            let subscriber = Subscriber {
                urls,
                last: initial,
                changes,
            };
            state.subscribers.insert(id, subscriber);
            id
        };
        let _listening = Listening {
            servers: Arc::clone(servers),
            id,
        };
        loop {
            tokio::select! {
                () = request.cancelled.cancelled() => return Err(RpcError::Interrupted),
                Some(found) = changed.recv() => sink.send(vec![servers.list(&found)]).await?,
            }
        }
    }
}
