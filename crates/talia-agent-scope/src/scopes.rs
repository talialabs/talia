//! The agents that run in scopes (`process/agentScope.ts`).

use std::ffi::OsStr;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use indexmap::IndexMap;
use talia_prims::{Clock, UuidSource, timeout};
use tokio::sync::OnceCell;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::command::{self, Scoped};
use crate::end::Ender;
use crate::limits::{Memory, PARENT_PROPERTIES, SCOPE_OPTIONS};
use crate::names;
use crate::owner::{self, Owners};
use crate::systemd::{self, ControlGroups, Env, Programs, ScopeState, Status};

/// How long the server's start waits for all that is asked at the start. After
/// that there are no scopes.
const CONNECT_LIMIT: Duration = Duration::from_secs(15);
/// How long the start of an agent waits for systemd. After that it starts
/// without a scope.
const WRAP_LIMIT: Duration = Duration::from_secs(5);
/// For all looks together at a scope whose agent has ended.
const LOOK_LIMIT: Duration = Duration::from_secs(5);
const STOPPING_INTERVAL: Duration = Duration::from_millis(100);
const STOPPING_ATTEMPTS: usize = 20;
const MAX_THREADS: usize = 500;
/// How long the end of the server waits for scopes whose agents have ended.
const LAST_STOPS: Duration = Duration::from_secs(3);

/// What scopes need of the machine. Nothing is read from anywhere else, so a
/// test decides which programs there are.
#[derive(Clone)]
pub struct Host {
    /// Where `PATH` and `XDG_RUNTIME_DIR` are, and what the two programs get.
    pub env: Env,
    pub state_dir: PathBuf,
    /// `/sys/fs/cgroup`
    pub cgroups: PathBuf,
    /// `/proc`
    pub proc: PathBuf,
    /// The id of this process.
    pub pid: u32,
    pub clock: Arc<dyn Clock>,
    pub uuids: Arc<dyn UuidSource>,
}

/// A program that is about to be started.
#[derive(Clone, Copy, Debug)]
pub struct Launch<'a> {
    pub command: &'a str,
    pub args: &'a [String],
    /// What it is, for the name of the scope: lower-case letters, digits, dashes.
    pub name: &'a str,
    /// The thread it works for. The thread's failure is then explained with what
    /// happened to the scope, and a force stop ends the scope.
    pub thread: Option<&'a str>,
    /// What it gets; its `PATH` is the one that is searched.
    pub env: &'a Env,
    /// Terminals may go on after a restart of the server. Agents may not, so
    /// that the next server can stop what a killed one left.
    pub survives_restart: bool,
    /// A process that serves several threads: it goes on when one of its tools
    /// was killed for lack of memory, and it is nobody's to kill.
    pub shared: bool,
}

/// How to start it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launched {
    pub command: String,
    pub args: Vec<String>,
    /// The scope, for [`AgentScopes::stop`]. None if it starts as without
    /// systemd: then `command` and `args` are the ones that were asked for.
    pub unit: Option<String>,
}

/// Where the memory of agents can be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentGroups {
    /// Below the root of the control groups.
    pub slice: String,
    pub scopes: Vec<AgentGroup>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentGroup {
    pub path: String,
    /// None for a process that several threads share.
    pub thread: Option<String>,
    /// `claude`, `codex`, …
    pub agent: String,
}

#[derive(Clone)]
struct Tracked {
    unit: String,
    oom_killed: bool,
    shared: bool,
}

type MakeHost = Box<dyn Fn() -> Host + Send + Sync>;

/// Starts agents in scopes of the user's systemd, if that was turned on. If
/// not ([`Default`]), every method answers at once and touches nothing.
#[derive(Clone, Default)]
pub struct AgentScopes(Option<Arc<On>>);

struct On {
    make: MakeHost,
    host: OnceLock<Arc<Scopes>>,
}

impl std::fmt::Debug for AgentScopes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let is_on = self.0.is_some();
        f.debug_struct("AgentScopes").field("on", &is_on).finish()
    }
}

impl AgentScopes {
    /// Turned on. `host` is asked when the first agent or the server starts.
    pub fn on(host: impl Fn() -> Host + Send + Sync + 'static) -> Self {
        Self(Some(Arc::new(On {
            make: Box::new(host),
            host: OnceLock::new(),
        })))
    }

    /// What a feature that wants scopes gets: turned off if nobody has them.
    pub fn of(wanted: &talia_app::Want<Self>) -> Self {
        wanted.get().map(|it| (**it).clone()).unwrap_or_default()
    }

    fn scopes(&self) -> Option<&Arc<Scopes>> {
        let on = self.0.as_ref()?;
        Some(on.host.get_or_init(|| Arc::new(Scopes::new((on.make)()))))
    }

    /// Finds out whether scopes can be made and stops what an earlier server
    /// left. Whatever goes on with old threads waits for this.
    pub async fn start(&self) {
        if let Some(scopes) = self.scopes() {
            scopes.systemd().await;
        }
    }

    /// How to start the program: in a scope, or just as it was asked.
    pub async fn wrap(&self, launch: Launch<'_>) -> Launched {
        let scoped = match self.scopes() {
            Some(scopes) => match scopes.wrap(&launch).await {
                Some(scoped) => Some(scoped),
                None => scopes.raised(&launch),
            },
            None => None,
        };
        scoped.unwrap_or_else(|| Launched {
            command: launch.command.to_owned(),
            args: launch.args.to_vec(),
            unit: None,
        })
    }

    /// Whether the thread's agent was killed because memory ran out. Looks for
    /// about two seconds, because the agent is gone before systemd knows why.
    pub async fn oom_killed(&self, thread: &str) -> bool {
        match self.scopes() {
            Some(scopes) => scopes.oom_killed(thread).await,
            None => false,
        }
    }

    /// Ends what an agent that has ended left running, also what moved to a
    /// session of its own.
    pub async fn stop(&self, unit: &str) {
        if let Some(scopes) = self.scopes()
            && names::agent_of(unit).is_some()
            && let Some(systemd) = scopes.systemd().await
        {
            systemd.ender.stop(unit, systemd.has_oom_policy).await;
        }
    }

    /// [`Self::stop`] once `ended` completes. The end of the server waits for it.
    pub fn stop_after(&self, unit: String, ended: impl Future<Output = ()> + Send + 'static) {
        let Some(scopes) = self.scopes() else {
            return;
        };
        let (all, stopping) = (self.clone(), scopes.stopping.clone());
        scopes.tasks.spawn(async move {
            tokio::select! {
                () = async { ended.await; all.stop(&unit).await } => {}
                () = stopping.cancelled() => {}
            }
        });
    }

    /// SIGKILL to everything in the thread's own scope, which works also while
    /// the kernel holds it back for its memory. Never to a shared one. Whether
    /// a scope was killed.
    pub async fn kill(&self, thread: &str) -> bool {
        let Some(scopes) = self.scopes() else {
            return false;
        };
        let tracked = scopes.threads().get(thread).cloned();
        let Some(tracked) = tracked.filter(|tracked| !tracked.shared) else {
            return false;
        };
        match scopes.systemd().await {
            Some(systemd) => systemd.ender.kill(&tracked.unit).await,
            None => false,
        }
    }

    /// Forgets the thread's scope. Called before the thread gets a new session,
    /// so that a scope only answers for the session that it was made for.
    pub async fn clear(&self, thread: &str) {
        if let Some(scopes) = self.scopes()
            && scopes.threads().contains_key(thread)
        {
            scopes.track(thread, None).await;
        }
    }

    /// The control groups of the agents. None without scopes, before the first
    /// agent and once the user's manager is gone. An agent that got no scope is
    /// not among them.
    pub async fn groups(&self) -> Option<AgentGroups> {
        self.scopes()?.groups().await
    }

    /// Waits a moment for the last scopes to be stopped. Called when all agents
    /// have ended.
    pub async fn close(&self) {
        let Some(scopes) = self.0.as_ref().and_then(|on| on.host.get()) else {
            return;
        };
        scopes.tasks.close();
        timeout(&*scopes.host.clock, LAST_STOPS, scopes.tasks.wait()).await;
        scopes.stopping.cancel();
    }
}

/// A systemd that makes scopes.
struct Systemd {
    ender: Ender,
    runtime_dir: String,
    /// Scopes have it from systemd 253.
    has_oom_policy: bool,
}

struct Scopes {
    host: Host,
    owned: String,
    systemd: OnceCell<Option<Systemd>>,
    /// Of the limits that are set.
    memory: tokio::sync::Mutex<Option<Memory>>,
    slice_group: OnceCell<String>,
    /// The newest scope of each thread, the oldest first.
    threads: Mutex<IndexMap<String, Tracked>>,
    tasks: TaskTracker,
    stopping: CancellationToken,
}

impl Scopes {
    fn new(host: Host) -> Self {
        Self {
            owned: names::owned_slice(&host.state_dir.to_string_lossy()),
            host,
            systemd: OnceCell::new(),
            memory: tokio::sync::Mutex::new(None),
            slice_group: OnceCell::new(),
            threads: Mutex::default(),
            tasks: TaskTracker::new(),
            stopping: CancellationToken::new(),
        }
    }

    fn threads(&self) -> MutexGuard<'_, IndexMap<String, Tracked>> {
        self.threads.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn systemd(&self) -> Option<&Systemd> {
        self.systemd.get_or_init(|| self.connect()).await.as_ref()
    }

    async fn connect(&self) -> Option<Systemd> {
        let connected = timeout(&*self.host.clock, CONNECT_LIMIT, self.try_connect()).await;
        match connected.unwrap_or_else(|| Err("systemd did not answer in time".to_owned())) {
            Ok(systemd) => {
                self.raise_others();
                Some(systemd)
            }
            Err(why) => {
                tracing::warn!("Agent scopes are off: {why}");
                owner::take_usual_score(&self.host.proc, self.host.pid);
                None
            }
        }
    }

    /// While a server that `service protect` spares runs.
    fn raise_others(&self) {
        let host = self.host.clone();
        if owner::score(&host.proc, host.pid).is_none_or(|score| score >= 0) {
            return;
        }
        let (groups, stopping) = (ControlGroups(host.cgroups), self.stopping.clone());
        tokio::spawn(stopping.run_until_cancelled_owned(async move {
            loop {
                owner::give_others_their_score(&host.proc, &groups, host.pid);
                host.clock.sleep(owner::OTHERS_INTERVAL).await;
            }
        }));
    }

    async fn try_connect(&self) -> Result<Systemd, String> {
        let host = &self.host;
        let runtime_dir = host.env.get(OsStr::new("XDG_RUNTIME_DIR"));
        let runtime_dir = runtime_dir.and_then(|it| it.to_str());
        let runtime_dir = runtime_dir.filter(|it| !it.is_empty());
        let runtime_dir = runtime_dir.ok_or("XDG_RUNTIME_DIR is not set")?.to_owned();
        // The limits, the counters and `cgroup.kill` are of the unified tree.
        // Upstream makes scopes without them on the old one.
        if !host.cgroups.join("cgroup.controllers").exists() {
            return Err("this machine has the old control groups (cgroups v1)".to_owned());
        }
        let programs = Programs::find(&host.env, Arc::clone(&host.clock))
            .ok_or("systemd-run or systemctl not found")?;
        let memory = self.read_memory().await;
        let memory = memory.ok_or("the memory of the machine is not known")?;
        let owners = Owners {
            proc: host.proc.clone(),
            pid: host.pid,
            folder: host.state_dir.join("agent-scopes"),
            runtime: Some(Path::new(&runtime_dir))
                .filter(|folder| folder.is_dir())
                .map(|folder| folder.join("talia/agent-scopes").join(&self.owned)),
            slice: self.owned.clone(),
        };
        // Before anything runs in the slice that another server might stop.
        let own = host.uuids.v4();
        let claimed = owners.claim(&own);
        claimed.map_err(|error| format!("this server could not leave its record: {error}"))?;
        let ender = Ender {
            programs,
            groups: ControlGroups(host.cgroups.clone()),
            clock: Arc::clone(&host.clock),
        };
        ender.leftovers(&owners, &own, &self.owned).await;

        let has_oom_policy = self
            .makes_scopes(&ender, names::AGENTS_SLICE, &options(Some("stop")))
            .await;
        if !has_oom_policy
            && !self
                .makes_scopes(&ender, names::AGENTS_SLICE, &options(None))
                .await
        {
            return Err("no systemd user manager".to_owned());
        }
        self.limit_memory(&ender.programs).await;
        ender
            .programs
            .set_properties(names::PARENT_SLICE, &PARENT_PROPERTIES)
            .await;
        let limits = memory.limits();
        tracing::info!(
            slice = names::AGENTS_SLICE,
            high = limits.high,
            max = limits.max,
            has_oom_policy,
            "Agent scopes are on"
        );
        if let Err(error) = owners.say_on() {
            tracing::warn!(%error, "`talia service protect` cannot see that agent scopes are on");
        }
        Ok(Systemd {
            ender,
            runtime_dir,
            has_oom_policy,
        })
    }

    async fn makes_scopes(&self, ender: &Ender, slice: &str, options: &[String]) -> bool {
        let unit = names::scope(names::CHECK, &self.host.uuids.v4());
        ender.programs.makes_scopes(slice, &unit, options).await
    }

    async fn read_memory(&self) -> Option<Memory> {
        let text = tokio::fs::read_to_string(self.host.proc.join("meminfo")).await;
        Memory::parse(&text.ok()?)
    }

    /// `applyMemoryLimits`: a virtual machine can get more memory while the
    /// server runs, so every launch looks. What failed is tried again then.
    async fn limit_memory(&self, programs: &Programs) {
        let mut set = self.memory.lock().await;
        let Some(memory) = self.read_memory().await else {
            return;
        };
        if *set == Some(memory) {
            return;
        }
        let limits = memory.limits();
        let high = format!("MemoryHigh={}", limits.high);
        let max = format!("MemoryMax={}", limits.max);
        let slice = names::AGENTS_SLICE;
        if !programs.set_properties(slice, &[&high, &max]).await {
            return;
        }
        if let Some(before) = *set {
            tracing::info!(
                slice,
                previous_total = before.total,
                total = memory.total,
                "The limits of agents follow the memory of the machine"
            );
        }
        *set = Some(memory);
    }

    /// When systemd made no scope, which is likely while memory is short, and
    /// the agent would have the score of a server that `service protect` spares.
    fn raised(&self, launch: &Launch<'_>) -> Option<Launched> {
        if owner::score(&self.host.proc, self.host.pid)? >= 0 {
            return None;
        }
        let found = systemd::find(launch.command, launch.env)?;
        Some(Launched {
            command: command::SHELL.to_owned(),
            args: command::raised(&systemd::anchored(&found)?, launch.args),
            unit: None,
        })
    }

    async fn wrap(self: &Arc<Self>, launch: &Launch<'_>) -> Option<Launched> {
        // What cannot be found fails as it always does.
        let found = systemd::find(launch.command, launch.env)?;
        let command = systemd::anchored(&found)?;
        let systemd = self.systemd().await?;
        // The check below runs with the server's environment. An agent that is
        // given another way to the user's manager could pass it and then not
        // start at all.
        if let Some(variable) = other_manager(launch.env, &self.host.env) {
            tracing::warn!(
                agent = launch.name,
                variable,
                "Not the server's: the agent starts without a scope"
            );
            if let Some(thread) = launch.thread {
                self.track(thread, None).await;
            }
            return None;
        }
        let unit = names::scope(launch.name, &self.host.uuids.v4());
        // A shared scope that goes on cannot say whose tool was killed.
        let goes_on = launch.shared && systemd.has_oom_policy;
        let owner = launch.thread.filter(|_| !goes_on);
        let policy = if goes_on { "continue" } else { "stop" };
        let mut options = options(systemd.has_oom_policy.then_some(policy));
        let slice = if launch.survives_restart {
            names::AGENTS_SLICE
        } else {
            &self.owned
        };
        // The user's manager can end while the server goes on, with the last
        // session of the user. Agents then still have to start.
        let is_named = names::agent_of(&unit).is_some();
        let makes_scopes = async {
            self.limit_memory(&systemd.ender.programs).await;
            self.makes_scopes(&systemd.ender, slice, &options).await
        };
        if !is_named || timeout(&*self.host.clock, WRAP_LIMIT, makes_scopes).await != Some(true) {
            tracing::warn!(
                agent = launch.name,
                "systemd made no scope: the agent starts without one"
            );
            if let Some(thread) = launch.thread {
                self.track(thread, None).await;
            }
            return None;
        }
        if let Some(thread) = launch.thread {
            let tracked = owner.map(|_| Tracked {
                unit: unit.clone(),
                oom_killed: false,
                shared: launch.shared,
            });
            self.track(thread, tracked).await;
        }
        if owner.is_none() {
            // Nobody will ask why it ended, so systemd forgets it at once.
            options.push("--collect".to_owned());
        }
        let scope = Scoped {
            systemd_run: &systemd.ender.programs.systemd_run,
            runtime_dir: &systemd.runtime_dir,
            slice,
            unit: &unit,
            options: &options,
        };
        Some(Launched {
            command: command::SHELL.to_owned(),
            args: command::arguments(&scope, &command, launch.args),
            unit: Some(unit),
        })
    }

    async fn track(self: &Arc<Self>, thread: &str, tracked: Option<Tracked>) {
        let (previous, is_full) = {
            let mut threads = self.threads();
            let previous = threads.shift_remove(thread);
            if let Some(tracked) = tracked {
                threads.insert(thread.to_owned(), tracked);
            }
            (previous, threads.len() > MAX_THREADS)
        };
        if let Some(previous) = previous {
            self.forget(previous.unit);
        }
        if is_full {
            self.evict_oldest().await;
        }
    }

    /// Lets go of a scope: if it failed, systemd still has to be told.
    fn forget(self: &Arc<Self>, unit: String) {
        let this = Arc::clone(self);
        self.tasks.spawn(async move {
            let Some(systemd) = this.systemd().await else {
                return;
            };
            tokio::select! {
                () = systemd.ender.reset(&unit) => {}
                () = this.stopping.cancelled() => {}
            }
        });
    }

    async fn evict_oldest(self: &Arc<Self>) {
        let oldest = {
            let threads = self.threads();
            threads
                .first()
                .map(|(thread, tracked)| (thread.clone(), tracked.unit.clone()))
        };
        let (Some((thread, unit)), Some(systemd)) = (oldest, self.systemd().await) else {
            return;
        };
        let ender = &systemd.ender;
        let state = ScopeState::read(&ender.programs, &ender.groups, &unit).await;
        let status = state.map_or(Status::Running, |state| state.status());
        {
            let mut threads = self.threads();
            if threads.get(&thread).is_none_or(|it| it.unit != unit) {
                return;
            }
            let Some(tracked) = threads.shift_remove(&thread) else {
                return;
            };
            if matches!(status, Status::Running | Status::Stopping) {
                threads.insert(thread, tracked);
                return;
            }
        }
        self.forget(unit);
    }

    async fn oom_killed(self: &Arc<Self>, thread: &str) -> bool {
        let Some(tracked) = self.threads().get(thread).cloned() else {
            return false;
        };
        if tracked.oom_killed {
            return true;
        }
        let Some(systemd) = self.systemd().await else {
            return false;
        };
        let looks = self.look_for_oom(&systemd.ender, thread, tracked);
        let found = timeout(&*self.host.clock, LOOK_LIMIT, looks).await;
        found.unwrap_or(false)
    }

    async fn look_for_oom(self: &Arc<Self>, ender: &Ender, thread: &str, tracked: Tracked) -> bool {
        for _ in 0..STOPPING_ATTEMPTS {
            let state = ScopeState::read(&ender.programs, &ender.groups, &tracked.unit).await;
            match state.map_or(Status::Running, |state| state.status()) {
                Status::Running => return false,
                Status::Stopping => self.host.clock.sleep(STOPPING_INTERVAL).await,
                Status::Gone => {
                    self.forget(tracked.unit);
                    return false;
                }
                Status::OomKilled => {
                    let unit = &tracked.unit;
                    tracing::warn!(thread, unit, "Agent scope was killed: out of memory");
                    if let Some(now) = self.threads().get_mut(thread)
                        && now.unit == *unit
                    {
                        now.oom_killed = true;
                    }
                    self.forget(tracked.unit);
                    return true;
                }
            }
        }
        false
    }

    async fn groups(&self) -> Option<AgentGroups> {
        let systemd = self.systemd().await?;
        let found = self.slice_group.get_or_try_init(|| async {
            let shown = &systemd.ender.programs;
            let shown = shown.show(names::AGENTS_SLICE, "ControlGroup").await;
            let group = shown.and_then(|mut shown| shown.remove("ControlGroup"));
            // Empty until the first agent starts the slice.
            group.filter(|group| !group.is_empty()).ok_or(())
        });
        let slice = found.await.ok()?.clone();
        // Gone with the user's manager, which can end before the server. Agents
        // then start without scopes, and their slice says nothing.
        let folder = systemd.ender.groups.folder(&slice)?;
        tokio::fs::metadata(folder).await.ok()?;
        let owned = format!("{slice}/{}", self.owned);
        let mut units = Vec::new();
        if let Some(folder) = systemd.ender.groups.folder(&owned)
            && let Ok(mut entries) = tokio::fs::read_dir(folder).await
        {
            while let Ok(Some(entry)) = entries.next_entry().await {
                units.extend(entry.file_name().into_string());
            }
        }
        let threads = self.threads();
        let thread_of = |unit: &str| {
            let mut all = threads.iter();
            let (thread, _) = all.find(|(_, it)| !it.shared && it.unit == unit)?;
            Some(thread.clone())
        };
        let scopes = units.iter().filter_map(|unit| {
            let agent = names::agent_of(unit).filter(|agent| *agent != names::CHECK)?;
            Some(AgentGroup {
                path: format!("{owned}/{unit}"),
                thread: thread_of(unit),
                agent: agent.to_owned(),
            })
        });
        Some(AgentGroups {
            scopes: scopes.collect(),
            slice,
        })
    }
}

fn options(oom_policy: Option<&str>) -> Vec<String> {
    let mut options: Vec<String> = SCOPE_OPTIONS.map(str::to_owned).into();
    options.extend(oom_policy.map(|policy| format!("--property=OOMPolicy={policy}")));
    options
}

/// The variable by which `systemd-run` would look for the user's manager
/// elsewhere for this agent than for the server. An empty runtime directory is
/// none: the script of the scope puts the server's in.
fn other_manager(agent: &Env, server: &Env) -> Option<&'static str> {
    let differs = |name: &&str| {
        let name = OsStr::new(*name);
        let own = agent.get(name);
        own.is_some_and(|own| server.get(name) != Some(own))
    };
    let runtime = "XDG_RUNTIME_DIR";
    let is_empty = agent
        .get(OsStr::new(runtime))
        .is_some_and(|it| it.is_empty());
    Some(runtime)
        .filter(|name| !is_empty && differs(name))
        .or_else(|| Some("DBUS_SESSION_BUS_ADDRESS").filter(differs))
}
