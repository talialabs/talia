//! The live sessions: who is attached to which process, and how one starts and
//! ends (`ProviderSessionManager.ts`).
//!
//! # Rules
//!
//! - [`State`] is behind one ordinary mutex that is never held across an
//!   `await`. An entry is identified by the [`Live`] it holds, not by its id:
//!   the same id can be opened again while the old process is still closing.
//! - Opens of one id are serial, and so are attaches of one thread to one id.
//! - Opens and releases run in tasks of their own. A caller that goes away
//!   cannot leave one half done: an open is told to stop and undoes itself, a
//!   release always finishes.
//! - A process that no turn uses has a timer ([`crate::idle`]). Whatever uses the
//!   process replaces it, and a timer that was replaced ends nothing.
//! - The adapter's events are read until `close` returned, by the pump or by a
//!   task that throws them away. Its channel is bounded, and a process that
//!   cannot deliver an event may not close.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::FutureExt as _;
use futures_util::future::join_all;
use indexmap::{IndexMap, IndexSet};
use talia_agent_scope::AgentScopes;
use talia_app::{Need, Streaming, Want};
use talia_kernel::*;
use talia_model::*;
use talia_prims::meter;
use talia_provider::failure::UserFacing;
use talia_provider::*;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::{CancellationToken, DropGuard};
use tokio_util::task::TaskTracker;

use crate::exposed::{Exposed, LoadKey};
use crate::holds::Holds;
use crate::idle::{IdleThread, Timer};
use crate::pump;
use crate::released::Released;
use crate::retired::Launch;
use crate::subscribers::{Ending, Subscribers};
use crate::suggestions::{Subscribe, Suggestions};

/// An agent that does not close in time is left closing in the background.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(30);
const RETRY_FIRST: Duration = Duration::from_secs(1);
const RETRY_MOST: Duration = Duration::from_secs(30);
const MCP_TOUCH: Duration = Duration::from_secs(60 * 60);

/// What the manager calls.
#[derive(Clone)]
pub struct SessionDeps {
    pub env: Need<Env>,
    pub catalog: Need<dyn AdapterCatalog>,
    pub sink: Need<dyn EventSink>,
    pub reads: Need<dyn Reads>,
    pub dispatcher: Need<dyn Dispatcher>,
    pub settings: Want<dyn SettingsReader>,
    pub session_events: Want<dyn SessionEventStore>,
    pub mcp: Want<dyn McpCredentials>,
    pub command_output: Want<dyn CommandOutput>,
    pub sign_ins: Want<dyn SignInGate>,
    pub broken: Want<dyn BrokenRuntimes>,
    pub attachment_texts: Want<dyn AttachmentTexts>,
    /// Without it agents run without a limit on their memory.
    pub scopes: Want<AgentScopes>,
    pub agent_servers: Want<dyn AgentServers>,
    pub viewers: Want<dyn ThreadViewers>,
    /// Where what passes between the server and the agents is recorded.
    pub native_log: Want<dyn NativeSink>,
}

/// `busyTurnKey`: provider thread and run ordinal.
pub(crate) type TurnKey = (ProviderThreadId, i64);

/// One opened process.
pub(crate) struct Live {
    pub id: ProviderSessionId,
    /// Rises with every open, over all ids.
    generation: u64,
    pub runtime: Arc<dyn SessionRuntime>,
    /// Several threads may use the process at once.
    pub shared: bool,
    /// Where its timers run. A turn may end on a thread that has no runtime.
    pub tasks: tokio::runtime::Handle,
    pub subscribers: Subscribers,
    /// Held while the pump stores an event of the session itself. A release
    /// takes it before it removes the entry, so such an event is either stored
    /// before the release or not at all.
    pub requests: tokio::sync::Mutex<()>,
    /// See [`Live::caught_up`].
    pub waits: mpsc::UnboundedSender<oneshot::Sender<()>>,
    /// `close` returned.
    pub closed: CancellationToken,
    /// What it was started with.
    pub launch: Launch,
}

pub(crate) struct Entry {
    live: Arc<Live>,
    exposed: Arc<Exposed>,
    /// In the order they came.
    pub attached: IndexSet<ThreadId>,
    pub last_detached: Option<ThreadId>,
    /// What each thread was last loaded with, so that resuming it again with
    /// the same settings does not reach the agent.
    pub loaded: HashMap<ThreadId, LoadKey>,
    /// Running turns, each with what stops keeping its credential valid.
    busy: HashMap<TurnKey, Option<DropGuard>>,
    /// By number, because one turn can be held by a caller and be running.
    holds: HashMap<u64, TurnKey>,
    /// What lets the agent call this server's tools, for each thread. A thread
    /// that detached keeps it while the process lives.
    mcp: HashMap<ThreadId, McpLease>,
    /// Runs while no turn does, and ends the process.
    pub idle: Option<Timer>,
    /// Since when work in the background has kept an idle process alive.
    pub pinned_since: Option<i64>,
    /// The native threads of a shared process that may have to be unloaded.
    pub idle_threads: IndexMap<ProviderThreadId, IdleThread>,
    /// Copies of threads that are being compacted right now.
    pub preparing_compactions: usize,
    /// The native ids of compacted copies that wait to be used or discarded.
    pub ready_compactions: HashSet<String>,
}

impl Entry {
    /// Releasing the session would drop its background copies.
    pub fn holds_compaction(&self) -> bool {
        self.preparing_compactions > 0 || !self.ready_compactions.is_empty()
    }

    fn turns(&self) -> impl Iterator<Item = &TurnKey> {
        self.busy.keys().chain(self.holds.values())
    }

    pub fn is_busy(&self) -> bool {
        self.turns().next().is_some()
    }

    pub fn is_busy_on(&self, thread: &ProviderThreadId) -> bool {
        self.turns().any(|(busy, _)| busy == thread)
    }

    /// Whether this timer is still the one that counts.
    pub fn is_idle(&self, timer: u64) -> bool {
        !self.is_busy() && self.idle.as_ref().is_some_and(|idle| idle.number == timer)
    }

    /// The thread left: its credential stays with the process, the routes
    /// that credential holds do not.
    pub fn end_routes(&self, thread_id: &ThreadId) {
        if let Some(lease) = self.mcp.get(thread_id) {
            lease.end_routes();
        }
    }

    fn stop_idling(&mut self) {
        self.idle = None;
        self.pinned_since = None;
    }
}

#[derive(Default)]
struct State {
    sessions: HashMap<ProviderSessionId, Entry>,
    /// The generation that may write the status of an id. It outlives the
    /// entry until that status is written.
    latest_open: HashMap<ProviderSessionId, u64>,
}

pub(crate) struct Inner {
    pub deps: SessionDeps,
    state: Arc<Mutex<State>>,
    pub numbers: AtomicU64,
    open_locks: KeyedLocks<ProviderSessionId>,
    pub attach_locks: KeyedLocks<(ProviderSessionId, ThreadId)>,
    /// Set by the signal that asks the server to stop, before anything else
    /// happens: the agents get the same signal, and what they report then is
    /// for the next start's recovery.
    deaf: AtomicBool,
    pub stopping: CancellationToken,
    /// Instances that open no session for now.
    holds: Holds,
    /// Opens and releases, which a shutdown waits for.
    work: TaskTracker,
    /// Retries that end with the server.
    finished: CancellationToken,
    pub suggestions: Suggestions,
}

/// Whether the driver's process reads files of its program while it runs, so
/// that an update waits for its turns and ends it when it is idle
/// (`requiresInstallationWhileRunning`: Codex alone). The others keep what they
/// loaded, and whatever they run for the user: their turns go on meanwhile.
fn reads_its_program(driver: &ProviderDriverKind) -> bool {
    driver.as_str() == "codex"
}

/// A process that an update would end, and whose work it has to ask about.
struct Closed {
    live: Arc<Live>,
    attached: Vec<ThreadId>,
    /// The threads it may still have to archive, each with the generation of
    /// its idle entry.
    idle: Vec<(ProviderThreadId, ThreadId, u64)>,
}

fn includes(own: &OwnTurns, (thread, ordinal): &TurnKey) -> bool {
    own.provider_thread_ids.contains(thread) && *ordinal <= own.through_run_ordinal
}

pub(crate) struct Release {
    pub reason: ReleaseReason,
    pub detail: Option<String>,
    pub detached: Option<ThreadId>,
    /// The agent said it stopped, so its runs read their events to the end.
    pub graceful: bool,
    /// The agent no longer answers.
    pub force: bool,
    /// What the runs get instead of "released".
    pub error: Option<AdapterError>,
    /// Release only this process, not a replacement under the same id.
    pub only: Option<u64>,
    pub unless_busy: Option<OwnTurns>,
    pub keep_if: Option<KeepIf>,
    /// Not when a thread attached since the caller looked.
    pub unless_attached: bool,
    /// Only while this timer counts.
    pub if_idle: Option<u64>,
}

impl Release {
    pub fn new(reason: ReleaseReason, detail: Option<String>) -> Self {
        Self {
            reason,
            detail,
            detached: None,
            graceful: false,
            force: false,
            error: None,
            only: None,
            unless_busy: None,
            keep_if: None,
            unless_attached: false,
            if_idle: None,
        }
    }

    pub fn only(mut self, live: &Live) -> Self {
        self.only = Some(live.generation);
        self
    }
}

/// `talia-sessions`' implementation of [`Sessions`].
#[derive(Clone)]
pub struct SessionManager(pub(crate) Arc<Inner>);

fn failed(action: &'static str, id: &ProviderSessionId, why: Cause) -> SessionError {
    SessionError::Failed {
        action,
        id: id.clone(),
        cause: Some(why),
    }
}

impl Inner {
    /// Every process there is.
    pub(crate) fn all(&self) -> Vec<Arc<Live>> {
        let state = self.state();
        state
            .sessions
            .values()
            .map(|entry| Arc::clone(&entry.live))
            .collect()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn env(&self) -> &Env {
        self.deps.env.get()
    }

    pub(crate) fn find(&self, id: &ProviderSessionId) -> Option<(Arc<Live>, Arc<Exposed>)> {
        let state = self.state();
        let entry = state.sessions.get(id)?;
        Some((Arc::clone(&entry.live), Arc::clone(&entry.exposed)))
    }

    /// Works on the entry of this process, unless it was released.
    pub fn entry<T>(&self, live: &Live, change: impl FnOnce(&mut Entry) -> T) -> Option<T> {
        let mut state = self.state();
        let entry = state.sessions.get_mut(&live.id)?;
        (entry.live.generation == live.generation).then(|| change(entry))
    }

    pub fn is_current(&self, live: &Live) -> bool {
        self.entry(live, |_| ()).is_some()
    }

    pub fn is_attached(&self, live: &Live, thread_id: &ThreadId) -> bool {
        self.entry(live, |entry| entry.attached.contains(thread_id)) == Some(true)
    }

    pub fn attached(&self, live: &Live) -> Option<IndexSet<ThreadId>> {
        self.entry(live, |entry| entry.attached.clone())
    }

    /// False when the process was released: its turn must not start.
    pub fn mark_busy(&self, live: &Live, turn: TurnKey) -> bool {
        let marked = self.entry(live, |entry| {
            entry.busy.entry(turn).or_default();
            entry.stop_idling();
        });
        marked.is_some()
    }

    pub fn mark_idle(self: &Arc<Self>, live: &Arc<Live>, turn: &TurnKey) {
        self.entry(live, |entry| entry.busy.remove(turn));
        self.touch(live);
        self.unload_when_idle(live, &turn.0);
    }

    pub fn is_loaded(&self, live: &Live, thread_id: &ThreadId, key: &LoadKey) -> bool {
        self.entry(live, |entry| entry.loaded.get(thread_id) == Some(key)) == Some(true)
    }

    pub fn mark_loaded(&self, live: &Live, thread_id: &ThreadId, key: LoadKey) {
        self.entry(live, |entry| {
            if entry.attached.contains(thread_id) {
                entry.loaded.insert(thread_id.clone(), key);
            }
        });
    }

    pub fn forget_loaded(&self, live: &Live, thread_id: &ThreadId) {
        self.entry(live, |entry| entry.loaded.remove(thread_id));
    }

    /// Whether events of the agents are no longer wanted.
    pub fn is_deaf(&self) -> bool {
        self.deaf.load(Ordering::Relaxed)
    }

    pub fn go_deaf(&self) {
        self.deaf.store(true, Ordering::Relaxed);
    }

    /// For [`Guard::OnlyIf`].
    pub fn is_latest_open(&self, live: &Live) -> Box<dyn FnOnce() -> bool + Send> {
        let (state, id, generation) = (Arc::clone(&self.state), live.id.clone(), live.generation);
        Box::new(move || {
            let state = state.lock().unwrap_or_else(PoisonError::into_inner);
            state.latest_open.get(&id) == Some(&generation)
        })
    }

    pub fn forget_open(&self, live: &Live) {
        let mut state = self.state();
        if state.latest_open.get(&live.id) == Some(&live.generation) {
            state.latest_open.remove(&live.id);
        }
    }

    /// An event about a session, for one of its threads.
    pub fn session_event(&self, live: &Live, thread_id: &ThreadId, body: EventBody) -> Event {
        let mut draft = EventDraft::new(thread_id.clone(), self.env().now(), body);
        draft.driver = Some(live.runtime.driver().clone());
        draft
            .instance(live.runtime.instance_id().clone())
            .with_id(self.env().event_id())
    }

    async fn write_attached(&self, live: &Live, thread_id: &ThreadId) -> Result<(), Cause> {
        let session = Box::new(live.runtime.shown_session());
        let body = EventBody::ProviderSessionAttached(session);
        let write = Write {
            events: vec![self.session_event(live, thread_id, body)],
            ..Default::default()
        };
        self.write(write).await.map(drop)
    }

    async fn mcp_lease(
        &self,
        thread_id: &ThreadId,
        instance: &ProviderInstanceId,
    ) -> Option<McpLease> {
        let credentials = self.deps.mcp.get()?;
        Some(credentials.prepare(thread_id, instance).await)
    }

    /// Keeps the thread's credential valid while the turn runs, however long
    /// the agent calls no tool (`touchMcpCredential`).
    pub fn keep_mcp_alive(
        self: &Arc<Self>,
        live: &Arc<Live>,
        thread_id: &ThreadId,
        turn: &TurnKey,
    ) {
        let Some(credentials) = self.deps.mcp.get().cloned() else {
            return;
        };
        credentials.touch(thread_id);
        let ended = CancellationToken::new();
        let guard = ended.clone().drop_guard();
        self.entry(live, |entry| {
            if let Some(kept) = entry.busy.get_mut(turn) {
                *kept = Some(guard);
            }
        });
        let (inner, thread_id) = (Arc::clone(self), thread_id.clone());
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    () = ended.cancelled() => return,
                    () = inner.finished.cancelled() => return,
                    () = inner.env().clock.sleep(MCP_TOUCH) => {}
                }
                credentials.touch(&thread_id);
            }
        });
    }

    /// Lets a thread use the process. Nothing happens when it already does, or
    /// when the process is gone.
    pub async fn attach(
        self: &Arc<Self>,
        live: &Arc<Live>,
        thread_id: &ThreadId,
    ) -> Result<(), Cause> {
        let key = (live.id.clone(), thread_id.clone());
        // Until the write is done or undone, so that nobody relies on an
        // attachment that is about to go away.
        let _attaching = self.attach_locks.lock(key).await;
        // Nor may the process end as idle until then.
        let added = self.entry(live, |entry| {
            let added = entry.attached.insert(thread_id.clone());
            added.then(|| entry.idle.take().is_some())
        });
        let Some(was_idle) = added.flatten() else {
            return Ok(());
        };
        let _idle = Undo(was_idle.then_some(|| self.touch(live)));
        // Also when the caller stops waiting.
        let mut undo = Undo(Some(|| {
            self.entry(live, |entry| {
                entry.attached.shift_remove(thread_id);
                entry.loaded.remove(thread_id);
                let lease = entry.mcp.remove(thread_id);
                // A credential that was kept goes on; what was routed for this
                // attempt does not.
                if let Some(lease) = &lease {
                    lease.end_routes();
                }
                lease
            });
        }));
        if let Some(lease) = self.mcp_lease(thread_id, live.runtime.instance_id()).await {
            self.entry(live, |entry| {
                // The one it replaces goes first, not to count as another holder.
                drop(entry.mcp.remove(thread_id));
                // Detached while this was prepared, when it had no lease to end.
                if !entry.attached.contains(thread_id) {
                    lease.end_routes();
                }
                entry.mcp.insert(thread_id.clone(), lease);
            });
        }
        self.write_attached(live, thread_id).await?;
        undo.0 = None;
        Ok(())
    }

    /// The scope of the agent that the thread had says nothing about the next
    /// one, which may have none.
    async fn forget_scope(&self, thread_id: &ThreadId) {
        if let Some(scopes) = self.deps.scopes.get() {
            scopes.clear(thread_id.as_str()).await;
        }
    }

    async fn open(
        self: Arc<Self>,
        input: OpenSession,
        given_up: CancellationToken,
    ) -> Result<Arc<dyn SessionRuntime>, SessionError> {
        let id = input.provider_session_id.clone();
        let fail = |why: String| failed("open", &id, cause(why));
        // Before the hold: who waits for another's opening is no start itself.
        let _opening = tokio::select! {
            biased;
            () = given_up.cancelled() => return Err(fail(INTERRUPTED.into())),
            () = self.stopping.cancelled() => return Err(fail(STOPPING.into())),
            opening = self.open_locks.lock(id.clone()) => opening,
        };
        // Not while the instance's program is replaced. A process that is there
        // is used meanwhile, unless the update is about to end it.
        let enter = async || {
            tokio::select! {
                biased;
                () = given_up.cancelled() => Err(fail(INTERRUPTED.into())),
                () = self.stopping.cancelled() => Err(fail(STOPPING.into())),
                entered = self.holds.enter(&input.model_selection.instance_id) => Ok(entered),
            }
        };
        let stays = {
            let state = self.state();
            let entry = state.sessions.get(&id);
            entry.is_some_and(|entry| !reads_its_program(entry.live.runtime.driver()))
        };
        let entered = if stays { None } else { Some(enter().await?) };
        if let Some(cwd) = &input.runtime_policy.cwd
            && !is_folder(cwd).await
        {
            return Err(SessionError::WorkspaceMissing(format!(
                "This thread's workspace folder no longer exists or is not a directory: {cwd}"
            )));
        }
        // Not one that was started with other settings.
        self.retire_before_use(&id).await;
        // The instance can be another agent's by now, which must not get this
        // conversation (`checkDriver`). Upstream asks the provider thread; the
        // record of its session says the same.
        let earlier = input.resume_from.as_ref();
        let earlier = earlier.map(|session| session.driver.clone());
        let belongs = |driver: &ProviderDriverKind| match &earlier {
            Some(earlier) if earlier != driver => Err(fail(OTHER_DRIVER.into())),
            _ => Ok(()),
        };
        let existing = self.state().sessions.get(&id).map(|entry| {
            let attached = entry.attached.contains(&input.thread_id);
            (
                Arc::clone(&entry.live),
                Arc::clone(&entry.exposed),
                attached,
            )
        });
        if let Some((live, exposed, attached)) = existing {
            belongs(live.runtime.driver())?;
            if !attached && !live.shared {
                let driver = live.runtime.driver();
                return Err(fail(format!(
                    "Provider {driver} does not support attaching multiple app threads to one session."
                )));
            }
            if !attached {
                self.forget_scope(&input.thread_id).await;
            }
            let attached = self.attach(&live, &input.thread_id).await;
            attached.map_err(|error| failed("open", &id, error))?;
            self.touch(&live);
            if self.is_current(&live) {
                return Ok(exposed);
            }
            // Released before the attach could hold it: open a new one.
        }
        // The one that was there is gone, so a new process starts after all.
        let _entered = match entered {
            Some(entered) => entered,
            None => enter().await?,
        };

        let instance = input.model_selection.instance_id.clone();
        // Read before the adapter: a change in between only ends the new
        // process once more than needed.
        let launched = self.instance_settings(&instance).await;
        let Some(adapter) = self.deps.catalog.get().get(&instance).await else {
            return Err(fail(format!(
                "No orchestration provider adapter is registered for {instance}."
            )));
        };
        belongs(adapter.driver())?;
        let refused = |cause| AdapterError::OpenSession {
            driver: adapter.driver().clone(),
            session: id.clone(),
            requires_sign_in: false,
            cause: Some(cause),
        };
        if let Some(broken) = self.deps.broken.get()
            && let Some(why) = broken.refusal(&instance).await
        {
            return Err(refused(cause(UserFacing(why))).into());
        }
        let pass = match self.deps.sign_ins.get() {
            Some(sign_ins) => sign_ins.admit(&instance).map_err(refused)?,
            None => SignInPass::default(),
        };
        // The Labs switch, read here as upstream's session manager reads it, so
        // that every way of opening a session has it. Only Codex acts on it here:
        // it compacts beside its turn by itself. Claude's adapter reads the
        // switch itself and prepares a copy of the session.
        let mut input = input;
        if adapter.driver().as_str() == "codex" {
            let settings = self.deps.settings.get();
            input.background_compaction =
                settings.is_some_and(|settings| settings.current().background_compaction_enabled);
        }
        let thread_id = input.thread_id.clone();
        let native = self.deps.native_log.get().map(|sink| {
            if let Some(settings) = &launched {
                sink.hide(settings);
            }
            // The secrets of the project, which the agent's commands get.
            let policy = input.runtime_policy.environment.values();
            let policy = policy
                .map(|value| serde_json::json!({ "value": value.reveal(), "sensitive": true }));
            sink.hide(&serde_json::Value::Array(policy.collect()));
            let driver = adapter.driver().as_str();
            NativeLog::new(sink.session(driver, id.as_str(), thread_id.as_str()))
        });
        self.forget_scope(&thread_id).await;
        // The adapter may read the credential as soon as it opens.
        let opening = async {
            let lease = self.mcp_lease(&thread_id, &instance).await;
            let labels = vec![
                ("provider", adapter.driver().as_str().to_owned()),
                ("operation", "open".to_owned()),
            ];
            let opened = native
                .unwrap_or_default()
                .during(adapter.open_session(input));
            let opened = meter::measured(&meter::PROVIDER_SESSIONS, None, labels, opened);
            Ok::<_, AdapterError>((lease, opened.await?))
        };
        let (lease, opened) = tokio::select! {
            biased;
            () = given_up.cancelled() => return Err(fail(INTERRUPTED.into())),
            () = self.stopping.cancelled() => return Err(fail(STOPPING.into())),
            () = pass.withdrawn() => return Err(refused(cause(UserFacing(SIGNING_IN.into()))).into()),
            opened = opening => opened?,
        };
        let OpenAdapterSession { runtime, events } = opened;
        let sessions = &runtime.provider_session().capabilities.sessions;
        let (waits, asked) = mpsc::unbounded_channel();
        let live = Arc::new(Live {
            id: id.clone(),
            generation: self.numbers.fetch_add(1, Ordering::Relaxed) + 1,
            shared: sessions.supports_multiple_provider_threads_per_session,
            tasks: tokio::runtime::Handle::current(),
            subscribers: Subscribers::new(Arc::clone(&self.env().clock)),
            requests: tokio::sync::Mutex::default(),
            waits,
            closed: CancellationToken::new(),
            launch: Launch::new(launched),
            runtime,
        });
        let exposed = Arc::new(Exposed::new(Arc::clone(&self), Arc::clone(&live)));
        let published = {
            let mut state = self.state();
            // Checked here, so that a shutdown either sees this entry or keeps
            // it out.
            let publish = !self.stopping.is_cancelled();
            if publish {
                state.latest_open.insert(id.clone(), live.generation);
                state.sessions.insert(
                    id.clone(),
                    Entry {
                        live: Arc::clone(&live),
                        exposed: Arc::clone(&exposed),
                        attached: IndexSet::from([thread_id.clone()]),
                        last_detached: None,
                        loaded: HashMap::new(),
                        busy: HashMap::new(),
                        holds: HashMap::new(),
                        mcp: lease
                            .map(|lease| (thread_id.clone(), lease))
                            .into_iter()
                            .collect(),
                        idle: None,
                        pinned_since: None,
                        idle_threads: IndexMap::new(),
                        preparing_compactions: 0,
                        ready_compactions: HashSet::new(),
                    },
                );
            }
            publish
        };
        if !published {
            pump::discard(events, &live);
            self.close(&live, false).await;
            return Err(fail(STOPPING.into()));
        }

        let stored = tokio::select! {
            biased;
            () = given_up.cancelled() => Err(None),
            () = self.stopping.cancelled() => Err(None),
            // Whoever changes the sign-in ends the sessions that are stored.
            () = pass.withdrawn() => Err(None),
            stored = self.store_opened(&live, &thread_id) => stored.map_err(Some),
        };
        let Err(error) = stored else {
            pump::start(Arc::clone(&self), Arc::clone(&live), events, asked);
            self.touch(&live);
            self.retire_opened(&live).await;
            return Ok(exposed);
        };
        // Nothing else would end this process.
        pump::discard(events, &live);
        let release = match &error {
            Some(_) => Release::new(
                ReleaseReason::RuntimeError,
                Some("Failed to persist the provider-session attachment.".into()),
            ),
            None if self.stopping.is_cancelled() => {
                Release::new(ReleaseReason::ServerShutdown, None)
            }
            None => Release::new(ReleaseReason::ManualShutdown, Some(INTERRUPTED.into())),
        };
        if let Err(error) = self.release(&id, release.only(&live)).await {
            tracing::warn!(session = %id, %error, "could not record the end of a session that did not start");
        }
        Err(failed(
            "open",
            &id,
            error.unwrap_or_else(|| cause(INTERRUPTED)),
        ))
    }

    /// A deletion decides under the same lock. It either sees this attachment
    /// and detaches it, or it came first and the session must not outlive it.
    async fn store_opened(&self, live: &Live, thread_id: &ThreadId) -> Result<(), Cause> {
        let _lock = self.deps.dispatcher.get().lock_thread(thread_id).await;
        let thread = self.deps.reads.get().find_thread(thread_id).await;
        let thread = thread.map_err(cause)?;
        if thread.is_some_and(|thread| thread.deleted_at.is_some()) {
            return Err(cause(format!(
                "Thread {thread_id} was deleted while its session opened."
            )));
        }
        self.write_attached(live, thread_id).await
    }

    /// Closes the process. Returns after [`CLOSE_TIMEOUT`] even if it did not.
    async fn close(&self, live: &Arc<Live>, force: bool) {
        let closing = Arc::clone(live);
        tokio::spawn(async move {
            let _closed = closing.closed.clone().drop_guard();
            if force {
                closing.runtime.force_close().await;
            } else {
                closing.runtime.close().await;
            }
        });
        let clock = &*self.env().clock;
        if talia_prims::timeout(clock, CLOSE_TIMEOUT, live.closed.cancelled())
            .await
            .is_none()
        {
            tracing::warn!(session = %live.id, "an agent process does not close");
        }
    }

    /// Ends a session. True when this call did; false when there was nothing to
    /// end or it is kept. The work goes on when the caller stops waiting.
    pub async fn release(
        self: &Arc<Self>,
        id: &ProviderSessionId,
        release: Release,
    ) -> Result<bool, SessionError> {
        let (inner, session) = (Arc::clone(self), id.clone());
        let released = self
            .work
            .spawn(async move { inner.end(&session, release).await });
        match released.await {
            Ok(Ok(released)) => Ok(released),
            Ok(Err(error)) => Err(failed("release", id, error)),
            Err(panicked) => Err(failed("release", id, cause(panicked))),
        }
    }

    /// The processes of these instances that an update ends when they are
    /// idle.
    fn closed_by_an_update(&self, instances: &[ProviderInstanceId]) -> Vec<Closed> {
        let state = self.state();
        let closed = state.sessions.values().filter(|entry| {
            !entry.is_busy()
                && instances.contains(entry.live.runtime.instance_id())
                && reads_its_program(entry.live.runtime.driver())
        });
        closed
            .map(|entry| Closed {
                live: Arc::clone(&entry.live),
                attached: entry.attached.iter().cloned().collect(),
                idle: entry
                    .idle_threads
                    .iter()
                    .map(|(native, idle)| (native.clone(), idle.thread_id.clone(), idle.generation))
                    .collect(),
            })
            .collect()
    }

    /// Takes the entry out of the live sessions.
    async fn remove(
        &self,
        id: &ProviderSessionId,
        release: &Release,
    ) -> Option<(Entry, Timestamp)> {
        loop {
            let live = Arc::clone(&self.state().sessions.get(id)?.live);
            if release.only.is_some_and(|only| only != live.generation) {
                return None;
            }
            // What the pump is storing now lands before the cutoff.
            let _permit = live.requests.lock().await;
            let keep = match &release.keep_if {
                Some(keep_if) => keep_if().await,
                None => false,
            };
            let mut state = self.state();
            let entry = state.sessions.get_mut(id)?;
            if entry.live.generation != live.generation {
                // Replaced while waiting.
                continue;
            }
            if release.unless_attached && !entry.attached.is_empty() {
                return None;
            }
            if release.if_idle.is_some_and(|timer| !entry.is_idle(timer)) {
                return None;
            }
            if let Some(own) = &release.unless_busy {
                let others = |turn: &TurnKey| !includes(own, turn);
                if entry.turns().any(others) {
                    // The end of the caller's own turns may never arrive.
                    entry.busy.retain(|turn, _| others(turn));
                    return None;
                }
            }
            if keep {
                return None;
            }
            let entry = state.sessions.remove(id)?;
            return Some((entry, self.env().now()));
        }
    }

    async fn end(self: Arc<Self>, id: &ProviderSessionId, release: Release) -> Result<bool, Cause> {
        let Some((entry, at)) = self.remove(id, &release).await else {
            return Ok(false);
        };
        let Entry {
            live,
            attached,
            last_detached,
            // Revoked at the end, when the process is gone.
            mcp: _mcp,
            ..
        } = entry;
        let mut threads = attached.clone();
        threads.extend(release.detached.clone());
        // Before the runs hear of it, and before a replacement reports its own.
        let provider_threads = self.released_threads(&live, &threads, release.reason).await;

        let ending = if release.graceful {
            Ending::Graceful
        } else if release.reason == ReleaseReason::ServerShutdown {
            Ending::Silence
        } else {
            let reason = release.reason.as_str();
            let detail = release.detail.clone();
            let detail = detail.unwrap_or_else(|| format!("Provider session released: {reason}."));
            Ending::Fail(release.error.unwrap_or_else(|| AdapterError::EventStream {
                driver: live.runtime.driver().clone(),
                session: live.id.clone(),
                detached_thread: release.detached.clone(),
                raised_by_server: true,
                cause: Some(cause(detail)),
            }))
        };
        if let Some(drained) = live.subscribers.end(ending)
            && !provider_threads.is_empty()
        {
            // The runs may still store tool calls that were queued for them.
            let (inner, threads) = (Arc::clone(&self), provider_threads.clone());
            tokio::spawn(async move {
                drained.wait().await;
                for thread in threads {
                    if let Err(error) = inner.write_open_work(&thread, at).await {
                        tracing::warn!(%error, "could not end the work of a released session");
                    }
                }
            });
        }

        self.close(&live, release.force).await;
        let driver = live.runtime.driver().as_str().to_owned();
        let reason = release.reason.as_str();
        let released = Released {
            live,
            attached,
            last_detached,
            detached: release.detached,
            reason: release.reason,
            detail: release.detail,
            at,
            provider_threads,
        };
        let written = self.write_release(&released).await;
        let labels = [
            ("provider", driver.as_str()),
            ("operation", "release"),
            ("reason", reason),
            (
                "outcome",
                if written.is_ok() {
                    "success"
                } else {
                    "failure"
                },
            ),
        ];
        meter::count(&meter::PROVIDER_SESSIONS, &labels);
        if let Err(error) = written {
            // The entry is gone, so no later release would write them.
            tokio::spawn(self.retry_records(released));
            return Err(error);
        }
        Ok(true)
    }

    async fn retry_records(self: Arc<Self>, released: Released) {
        let id = released.live.id.clone();
        let mut delay = RETRY_FIRST;
        // The first retry waits as long as the one after it.
        self.env().clock.sleep(RETRY_FIRST).await;
        loop {
            let written = {
                let _opening = self.open_locks.lock(id.clone()).await;
                self.write_release(&released).await
            };
            let Err(error) = written else {
                return;
            };
            tracing::warn!(session = %id, %error, "could not record the end of a session");
            tokio::select! {
                () = self.finished.cancelled() => return,
                () = self.env().clock.sleep(delay) => {}
            }
            delay = (delay * 2).min(RETRY_MOST);
        }
    }

    async fn shutdown(self: &Arc<Self>) {
        self.go_deaf();
        self.stopping.cancel();
        let ids: Vec<_> = self.state().sessions.keys().cloned().collect();
        let releases = ids.iter().map(|id| async move {
            let release = Release::new(ReleaseReason::ServerShutdown, None);
            if let Err(error) = self.release(id, release).await {
                tracing::warn!(session = %id, %error, "could not record the end of a session");
            }
        });
        join_all(releases).await;
        // Opens that were stopped, and releases somebody else asked for.
        self.work.close();
        self.work.wait().await;
        self.finished.cancel();
    }
}

const INTERRUPTED: &str = "The provider session start was interrupted.";
const STOPPING: &str = "The server is shutting down.";
const OTHER_DRIVER: &str =
    "This thread belongs to a different provider integration. Choose another provider to continue.";
const SIGNING_IN: &str = "Provider sign-in is changing. Try again after it finishes.";

/// Runs when dropped, unless it was taken out.
struct Undo<F: FnOnce()>(Option<F>);

impl<F: FnOnce()> Drop for Undo<F> {
    fn drop(&mut self) {
        if let Some(undo) = self.0.take() {
            undo();
        }
    }
}

/// Only a folder that is certainly missing counts: one that cannot be read now
/// is the agent's to report.
async fn is_folder(path: &str) -> bool {
    match tokio::fs::metadata(path).await {
        Ok(found) => found.is_dir(),
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    }
}

impl SessionManager {
    pub fn new(deps: SessionDeps) -> Self {
        Self(Arc::new(Inner {
            deps,
            state: Arc::default(),
            numbers: AtomicU64::new(0),
            open_locks: KeyedLocks::default(),
            holds: Holds::default(),
            attach_locks: KeyedLocks::default(),
            deaf: AtomicBool::new(false),
            stopping: CancellationToken::new(),
            work: TaskTracker::new(),
            finished: CancellationToken::new(),
            suggestions: Suggestions::default(),
        }))
    }

    /// `orchestration.subscribePromptSuggestion`.
    pub fn prompt_suggestions(&self) -> impl Streaming + use<> {
        Subscribe {
            suggestions: self.0.suggestions.clone(),
            reads: self.0.deps.reads.clone(),
        }
    }

    /// From now on nothing an agent reports is stored or passed on. For the
    /// signal that stops the server: agents in its process group get it too.
    pub fn ignore_events(&self) {
        self.0.go_deaf();
    }

    /// With `handoff` the agent first lets go of that native thread.
    async fn detach_thread(
        &self,
        id: &ProviderSessionId,
        thread_id: &ThreadId,
        detail: Option<String>,
        handoff: Option<&ProviderThread>,
    ) -> Result<(), SessionError> {
        let inner = &self.0;
        let release_failed = |error: Cause| failed("release", id, error);
        let Some((live, exposed)) = inner.find(id) else {
            return Ok(());
        };
        let mut native_threads = Vec::new();
        if live.shared {
            native_threads = self.stop_thread(&live, &exposed, thread_id).await;
        }
        if let Some(handoff) = handoff.filter(|thread| thread.native_thread_ref.is_some())
            && live.shared
            && live.runtime.features().unload_thread
        {
            // Still attached until the agent confirms, so a retry finds it.
            let key = (id.clone(), thread_id.clone());
            let _attaching = inner.attach_locks.lock(key).await;
            if inner.is_current(&live) {
                let unload = live.runtime.unload_thread(handoff, true);
                if let Err(error) = inner.in_time(unload).await {
                    // The agent may have dropped it all the same, so the next
                    // turn here loads it again. Upstream would not.
                    inner.forget_loaded(&live, thread_id);
                    return Err(release_failed(error));
                }
            }
        }
        let left = inner.entry(&live, |entry| {
            let was_attached = entry.attached.shift_remove(thread_id);
            if was_attached {
                entry.loaded.remove(thread_id);
                entry.last_detached = Some(thread_id.clone());
                entry.end_routes(thread_id);
                entry
                    .idle_threads
                    .retain(|_, idle| idle.thread_id != *thread_id);
            }
            was_attached
        });
        if left != Some(true) {
            return Ok(());
        }
        if !live.shared {
            let mut release = Release::new(ReleaseReason::ManualShutdown, detail).only(&live);
            release.detached = Some(thread_id.clone());
            release.unless_attached = true;
            inner.release(id, release).await?;
            return Ok(());
        }
        native_threads.retain(|thread| handoff.is_none_or(|handoff| handoff.id != thread.id));
        // Unloading ends commands that run in the background, which a thread
        // that only moves still wants.
        inner
            .unload_unattached(&live, thread_id, native_threads, handoff.is_some())
            .await;
        inner.touch(&live);
        Ok(())
    }

    /// The process goes on for other threads, so the turns have to be stopped.
    /// Returns the native threads this session holds for the thread.
    async fn stop_thread(
        &self,
        live: &Live,
        exposed: &Exposed,
        thread_id: &ThreadId,
    ) -> Vec<ProviderThread> {
        let fields = [RecordField::ProviderThreads, RecordField::ProviderTurns];
        let records = self
            .0
            .records(thread_id, &fields, RecordFilter::default())
            .await;
        let Ok(mut records) = records else {
            return Vec::new();
        };
        let threads = &mut records.provider_threads;
        threads.retain(|thread| thread.provider_session_id.as_ref() == Some(&live.id));
        let running = talia_contracts::OrchestrationV2ProviderTurnStatus::Running;
        let turns = records.provider_turns.iter();
        for turn in turns.filter(|turn| turn.status == running) {
            let mut threads = records.provider_threads.iter();
            let Some(thread) = threads.find(|thread| thread.id == turn.provider_thread_id) else {
                continue;
            };
            let interrupt = InterruptTurn {
                provider_thread: thread.clone(),
                provider_turn_id: turn.id.clone(),
                request_runtime_restart: false,
            };
            if let Err(error) = exposed.interrupt_turn(interrupt).await {
                tracing::warn!(session = %live.id, turn = %turn.id, %error, "could not stop a turn of a detached thread");
            }
        }
        records.provider_threads
    }
}

#[async_trait]
impl Sessions for SessionManager {
    async fn open(&self, input: OpenSession) -> Result<Arc<dyn SessionRuntime>, SessionError> {
        let id = input.provider_session_id.clone();
        let given_up = CancellationToken::new();
        let _gives_up = given_up.clone().drop_guard();
        let open = Arc::clone(&self.0).open(input, given_up);
        match self.0.work.spawn(open).await {
            Ok(opened) => opened,
            Err(panicked) => Err(failed("open", &id, cause(panicked))),
        }
    }

    async fn get(&self, id: &ProviderSessionId) -> Option<Arc<dyn SessionRuntime>> {
        let (live, exposed) = self.0.find(id)?;
        self.0.touch(&live);
        Some(exposed)
    }

    async fn release(
        &self,
        id: &ProviderSessionId,
        reason: ReleaseReason,
        detail: Option<String>,
    ) -> Result<(), SessionError> {
        let released = self.0.release(id, Release::new(reason, detail)).await;
        released.map(drop)
    }

    async fn detach(
        &self,
        id: &ProviderSessionId,
        thread_id: &ThreadId,
        detail: Option<String>,
    ) -> Result<(), SessionError> {
        self.detach_thread(id, thread_id, detail, None).await
    }

    async fn is_live(&self, id: &ProviderSessionId) -> bool {
        self.0.find(id).is_some()
    }

    async fn enter_instance(
        &self,
        instance: &ProviderInstanceId,
    ) -> Box<dyn std::any::Any + Send + Sync> {
        Box::new(self.0.holds.enter(instance).await)
    }

    fn hold_instances(
        &self,
        instances: &[ProviderInstanceId],
    ) -> Box<dyn std::any::Any + Send + Sync> {
        Box::new(self.0.holds.hold(instances))
    }

    async fn release_idle(&self, instances: &[ProviderInstanceId]) {
        for Closed {
            live,
            attached,
            idle,
        } in self.0.closed_by_an_update(instances)
        {
            let threads: Vec<ThreadId> = idle.iter().map(|idle| idle.1.clone()).collect();
            if self.0.works_on(&live, &attached, &threads).await {
                continue;
            }
            // As at the idle end: closing skips the threads' own idle unloads,
            // so delivered children are archived first.
            for (native, _, generation) in &idle {
                self.0.unload_idle(&live, native, *generation, true).await;
            }
            let detail = "The provider's program is being updated.".to_owned();
            let mut release = Release::new(ReleaseReason::ManualShutdown, Some(detail));
            let (inner, kept) = (Arc::clone(&self.0), Arc::clone(&live));
            release.only = Some(live.generation);
            release.keep_if = Some(Arc::new(move || {
                let (inner, live) = (Arc::clone(&inner), Arc::clone(&kept));
                let (attached, threads) = (attached.clone(), threads.clone());
                async move { inner.works_on(&live, &attached, &threads).await }.boxed()
            }));
            // Not one that a turn has taken since.
            release.unless_busy = Some(OwnTurns {
                provider_thread_ids: Vec::new(),
                through_run_ordinal: 0,
            });
            if let Err(error) = self.0.release(&live.id, release).await {
                tracing::warn!(%error, "an idle agent was not stopped for its update");
            }
        }
    }

    async fn release_reconfigured(&self) {
        SessionManager::release_reconfigured(self).await;
    }

    async fn at_work(&self, instances: &[ProviderInstanceId]) -> bool {
        let busy = || {
            self.0.state().sessions.values().any(|entry| {
                entry.is_busy()
                    && instances.contains(entry.live.runtime.instance_id())
                    && reads_its_program(entry.live.runtime.driver())
            })
        };
        if self.0.holds.opening(instances) || busy() {
            return true;
        }
        for it in self.0.closed_by_an_update(instances) {
            let threads: Vec<ThreadId> = it.idle.iter().map(|idle| idle.1.clone()).collect();
            if self.0.works_on(&it.live, &it.attached, &threads).await {
                return true;
            }
        }
        false
    }

    async fn threads_sharing(&self, id: &ProviderSessionId, thread_id: &ThreadId) -> Vec<ThreadId> {
        let live = self.0.find(id).map(|(live, _)| live);
        let shared = live.filter(|live| live.shared);
        let attached = shared.and_then(|live| self.0.attached(&live));
        let mut others = attached.unwrap_or_default();
        others.shift_remove(thread_id);
        others.into_iter().collect()
    }

    async fn release_unless_busy(
        &self,
        id: &ProviderSessionId,
        reason: ReleaseReason,
        detail: Option<String>,
        own: OwnTurns,
        keep_if: Option<KeepIf>,
    ) -> Result<bool, SessionError> {
        let mut release = Release::new(reason, detail);
        release.unless_busy = Some(own);
        release.keep_if = keep_if;
        release.force = true;
        let released = self.0.release(id, release).await?;
        // The end of a turn that keeps it may never arrive.
        if !released && let Some((live, _)) = self.0.find(id) {
            self.0.touch(&live);
        }
        Ok(released)
    }

    async fn detach_for_handoff(
        &self,
        id: &ProviderSessionId,
        thread_id: &ThreadId,
        detail: Option<String>,
        provider_thread: &ProviderThread,
    ) -> Result<(), SessionError> {
        self.detach_thread(id, thread_id, detail, Some(provider_thread))
            .await
    }

    async fn forget_loaded_thread(
        &self,
        id: &ProviderSessionId,
        thread_id: &ThreadId,
        provider_thread: &ProviderThread,
    ) {
        let mut state = self.0.state();
        let Some(entry) = state.sessions.get_mut(id) else {
            return;
        };
        let loaded = entry.loaded.get(thread_id);
        if loaded.is_some_and(|key| key.is_of(provider_thread)) {
            entry.loaded.remove(thread_id);
        }
    }

    async fn hold_for_turn(
        &self,
        id: &ProviderSessionId,
        provider_thread_id: &ProviderThreadId,
        run_ordinal: u64,
    ) -> TurnHold {
        let number = self.0.numbers.fetch_add(1, Ordering::Relaxed);
        let turn = (
            provider_thread_id.clone(),
            i64::try_from(run_ordinal).unwrap_or(i64::MAX),
        );
        let held = {
            let mut state = self.0.state();
            state.sessions.get_mut(id).map(|entry| {
                entry.holds.insert(number, turn);
                entry.stop_idling();
                Arc::clone(&entry.live)
            })
        };
        let (inner, thread) = (Arc::clone(&self.0), provider_thread_id.clone());
        TurnHold(held.map(|live| -> Box<dyn FnOnce() + Send + Sync> {
            Box::new(move || {
                inner.entry(&live, |entry| entry.holds.remove(&number));
                inner.touch(&live);
                inner.unload_when_idle(&live, &thread);
            })
        }))
    }

    async fn turn_events(
        &self,
        id: &ProviderSessionId,
        _provider_thread_ids: &[ProviderThreadId],
    ) -> Result<AdapterEvents, SessionError> {
        let live = self.0.find(id);
        let events = live.and_then(|(live, _)| live.subscribers.subscribe());
        events.ok_or_else(|| {
            let why = format!("Provider session {id} is not active.");
            failed("look up", id, cause(why))
        })
    }

    async fn shutdown(&self) {
        self.0.shutdown().await;
    }
}
