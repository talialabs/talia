//! One adapter session: `openSession` of `adapter.ts`.
//!
//! [`Shared`] holds the state behind one lock. The agent's reading task, the
//! callers of the session and the timer change it through [`Shared::update`],
//! which sends the events of a change before the next one begins. What waits
//! for the agent does so outside the lock.

mod background;
mod carried;
mod children;
mod client_terminals;
mod emit;
mod history;
mod native;
mod noticed;
mod open;
mod recovery;
mod requests;
mod roster;
mod selection;
mod subagents;
mod terminals;
mod text;
mod transcripts;
mod turn;
mod turns;
mod updates;
mod watch;
mod words;
mod work;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use indexmap::IndexMap;
use serde_json::Value;
use talia_agent_scope::AgentScopes;
use talia_claude_cli::{Command, Spawner};
use talia_model::*;
use talia_prims::Random;
use talia_provider::{
    AdapterError, AdapterEvent, Continuations, McpSessions, NativeLog, OpenAdapterSession,
    OpenSession, ProviderAdapter, SelectionTransition,
};
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

use crate::error::AcpError;
use crate::flavor::{Rewrite, SharedFlavor};
use crate::js::{Object, text as text_of};
use crate::prompt::Instructions;
use crate::runtime::{Listener, Runtime};
use crate::wire::Later;
use background::{Follow, Waker};
use emit::{Emit, Names};
use turn::{PlanState, Turn};

/// What the adapters of all instances share.
#[derive(Clone)]
pub struct Host {
    pub env: talia_kernel::Env,
    pub random: Arc<dyn Random>,
    pub spawner: Arc<dyn Spawner>,
    pub attachments_dir: PathBuf,
    pub mcp: Arc<McpSessions>,
    pub continuations: Arc<Continuations>,
    /// Where the agents run with a limit on their memory, if that is turned on.
    pub scopes: AgentScopes,
}

/// An instance of an agent (`makeAcpAdapter`).
pub struct AcpAdapter {
    id: ProviderInstanceId,
    driver: ProviderDriverKind,
    flavor: SharedFlavor,
    host: Host,
}

impl AcpAdapter {
    #[must_use]
    pub fn new(id: ProviderInstanceId, flavor: SharedFlavor, host: Host) -> Arc<Self> {
        let driver = ProviderDriverKind::try_from(flavor.driver().to_owned());
        host.mcp.recovers_tool_result_images(&id);
        Arc::new(Self {
            id,
            driver: driver.expect("a driver has a name"),
            flavor,
            host,
        })
    }

    fn protocol(&self, detail: impl Into<String>) -> AdapterError {
        AdapterError::Protocol {
            driver: self.driver.clone(),
            detail: detail.into(),
            reason: None,
            payload: None,
            cause: None,
        }
    }
}

/// The adapter as the server's list holds it.
pub struct Instance(pub Arc<AcpAdapter>);

#[async_trait::async_trait]
impl ProviderAdapter for Instance {
    fn instance_id(&self) -> &ProviderInstanceId {
        &self.0.id
    }

    fn driver(&self) -> &ProviderDriverKind {
        &self.0.driver
    }

    fn continuation_key(&self) -> String {
        self.0.flavor.continuation_key(&self.0.id)
    }

    async fn capabilities(&self) -> Result<ProviderCapabilities, AdapterError> {
        Ok(self.0.flavor.capabilities())
    }

    /// `turnScopedSelectionTransition`: a turn starts with its own selection.
    async fn plan_selection_transition(
        &self,
        current: &ModelSelection,
        target: &ModelSelection,
        session: &ProviderCapabilities,
    ) -> Result<SelectionTransition, AdapterError> {
        let switches = session.sessions.supports_model_switch_in_session;
        Ok(if current.model == target.model || switches {
            SelectionTransition::ApplyOnNextTurn
        } else {
            SelectionTransition::RestartSession
        })
    }

    async fn open_session(&self, input: OpenSession) -> Result<OpenAdapterSession, AdapterError> {
        open::open(Arc::clone(&self.0), input).await
    }
}

/// What the agent's session was last set to.
#[derive(Clone, PartialEq)]
struct Configured {
    selection: ModelSelection,
    interaction: ProviderInteractionMode,
    runtime_mode: RuntimeMode,
}

struct State {
    /// `None` once the session is closed.
    out: Option<mpsc::UnboundedSender<Result<AdapterEvent, AdapterError>>>,
    names: Names,
    session: ProviderSession,
    /// Whether the session is open: from then on its startup steps are shown.
    open: bool,
    runtime: Option<Arc<Runtime>>,
    /// The next turn starts the agent anew.
    restart: bool,
    /// When the agent's process was started.
    launched: i64,
    /// The native session the agent has open.
    active: Option<String>,
    /// The one being reopened: what the agent repeats of it is its history.
    loading: Option<String>,
    /// A session that was reopened and has had no prompt since.
    unprompted: Option<String>,
    /// The session the adapter was opened for and could not reopen, with why:
    /// the thread's next resume of it fails with that, once.
    lost: Option<(String, AcpError)>,
    configured: Option<Configured>,
    /// What the modes stood at when the session was last set, or last reported.
    configured_modes: HashMap<String, String>,
    policy: crate::policy::Policy,
    /// Whether the agent last said of the open session that it works
    /// (`rootForegroundWork`).
    foreground: Option<bool>,
    /// What an agent that says its own work has said of it.
    work: work::Work,
    turn: Option<Turn>,
    /// What the agent does beside and between the turns.
    background: background::Background,
    /// What is followed of the records of the subagents.
    transcripts: transcripts::Followers,
    /// Subagents that work on after their turn.
    carried: Vec<subagents::Subagent>,
    /// The turn that left them was cut short: nothing reads them until the
    /// next one begins (`projectsLateUpdates`).
    carried_quiet: bool,
    /// Cancelled when the running turn is over.
    turn_over: CancellationToken,
    usage: HashMap<String, Value>,
    metadata: HashMap<String, Object>,
    threads: HashMap<String, ProviderThread>,
    plans: HashMap<String, HashMap<String, PlanState>>,
    /// What the agent repeated of the active native session.
    history: history::History,
    /// What each native session was told beside the user's messages.
    told: HashMap<String, Told>,
    /// The MCP servers each native session was last said to do without.
    skipped_servers: HashMap<String, String>,
    requests: IndexMap<RuntimeRequestId, requests::Request>,
    /// What a steer or a Stop that waits on the agent hears from it.
    waited: native::Waited,
    grants: requests::Grants,
    /// The agent that runs was told that its commands are run for it.
    offered_terminals: bool,
    /// The threads of the native sessions that were opened for one.
    owners: HashMap<String, ThreadId>,
    elicitations: u64,
    /// The command lines of the terminals that calls showed
    /// (`embeddedTerminalCommands`), also those of subagents.
    terminal_commands: IndexMap<String, Vec<String>>,
}

/// What a native session keeps in its history and need not hear again.
#[derive(Debug, Clone, Default)]
struct Told {
    /// How often the session has been compacted: what a prompt sent before the
    /// last time said, is no longer known to it.
    compactions: u64,
    wrap: Option<Instructions>,
    runtime: Option<String>,
    /// The app's notes, by key.
    notes: HashMap<String, String>,
}

struct Shared {
    adapter: Arc<AcpAdapter>,
    input: OpenSession,
    /// The session as it was opened, for callers that keep a reference.
    opened: ProviderSession,
    cwd: String,
    state: Mutex<State>,
    /// Serialises what starts, stops or reconfigures the agent.
    transitions: tokio::sync::Mutex<()>,
    /// Serialises the looks at the agent's records of its subagents.
    looking: tokio::sync::Mutex<()>,
    /// One reading of the subagents' records at a time: an older one never
    /// overwrites what a newer one wrote.
    draining: tokio::sync::Mutex<()>,
    /// The commands the agent has run for it, if it can have that. Of the
    /// session: they outlive a process of the agent only to be ended.
    terminals: std::sync::OnceLock<Arc<crate::terminals::Terminals>>,
    /// Never locked while `state` is.
    rewrite: Mutex<Option<Box<dyn Rewrite>>>,
    /// The timer has to look again.
    changed: Arc<Notify>,
    ended: CancellationToken,
    /// Where what passes to and from the agent is recorded.
    native: NativeLog,
}

/// Runs its closure when dropped, unless that was called off: for what has to
/// be done also when the caller gives the work up (`Effect.ensuring`).
struct Undo<F: FnOnce()>(Option<F>);

impl<F: FnOnce()> Undo<F> {
    fn new(undo: F) -> Self {
        Self(Some(undo))
    }

    fn off(mut self) {
        self.0 = None;
    }
}

impl<F: FnOnce()> Drop for Undo<F> {
    fn drop(&mut self) {
        if let Some(undo) = self.0.take() {
            undo();
        }
    }
}

/// The session as its agent sees it, and the agent's own command: the runtime
/// is started with one that may have a scope around it.
struct Ear(Weak<Shared>, Command);

impl Listener for Ear {
    fn sign_in_method(&self, configured: &str, initialized: &Value) -> String {
        match self.0.upgrade() {
            Some(shared) => shared
                .adapter
                .flavor
                .sign_in_method(configured, initialized),
            None => configured.to_owned(),
        }
    }

    fn refusal(&self, initialized: &Value, _started: &Command) -> Option<String> {
        let shared = self.0.upgrade()?;
        shared.adapter.flavor.refusal(initialized, &self.1)
    }

    fn update(&self, runtime: &Arc<Runtime>, mut params: Object) -> Option<Later> {
        let shared = self.0.upgrade()?;
        shared.resolve_terminals(&mut params);
        let kept = shared
            .rewritten(|rewrite| rewrite.update(&mut params))
            .unwrap_or(true);
        if !kept {
            return None;
        }
        if let Some(update) = params.get("update")
            && matches!(
                update["sessionUpdate"].as_str(),
                Some("config_option_update" | "current_mode_update" | "available_commands_update")
            )
        {
            shared.adapter.flavor.reconfigured(runtime, update);
        }
        shared.receive(runtime, &params)
    }

    fn request(&self, runtime: &Arc<Runtime>, id: Value, method: &str, params: Object) {
        if let Some(shared) = self.0.upgrade() {
            shared.asked(runtime, id, method, params);
        }
    }

    fn notification(&self, _runtime: &Arc<Runtime>, method: &str, params: &Value) {
        let Some(shared) = self.0.upgrade() else {
            return;
        };
        if let Some((session, failure)) = shared.adapter.flavor.retry_notice(method, params) {
            shared.update(|state, out, now| state.retrying(&session, failure, out, now));
        }
        if let Some((session, notice)) = shared.adapter.flavor.session_notice(method, params) {
            shared.update(|state, out, now| {
                state.noticed(&shared, &session, notice, out, now);
            });
        }
        let end = shared.rewritten(|rewrite| rewrite.notified(method, params));
        if let Some(end) = end.flatten() {
            shared.update(|state, out, now| state.subagent_over(end, out, now));
        }
    }

    fn closed(&self, runtime: &Arc<Runtime>, error: &AcpError) {
        let Some(shared) = self.0.upgrade() else {
            return;
        };
        tracing::warn!(%error, "an ACP agent's process ended");
        // A turn that this fails has its subagents' records read first.
        let followed = shared.adapter.flavor.follows_subagents();
        let failing = {
            let mut state = shared.lock();
            let fails = followed && Shared::fails_held(&mut state, &shared.adapter.flavor);
            let turn = state.turn.as_ref().filter(|_| fails);
            turn.filter(|turn| turn.has_working_subagents())
                .map(|turn| turn.id.clone())
        };
        let runtime = Arc::clone(runtime);
        match failing {
            Some(turn) => {
                tokio::spawn(async move {
                    shared.close_transcripts(&turn).await;
                    shared.gone(&runtime);
                });
            }
            None => shared.gone(&runtime),
        }
    }
}

impl Shared {
    /// The process of `runtime` is no more.
    fn gone(self: &Arc<Self>, runtime: &Arc<Runtime>) {
        let live = self.runtime();
        if live.is_some_and(|live| Arc::ptr_eq(&live, runtime)) {
            tokio::spawn(self.end_terminals(false));
        }
        self.update(|state, out, now| {
            if state
                .runtime
                .as_ref()
                .is_some_and(|live| Arc::ptr_eq(live, runtime))
            {
                state.runtime = None;
                state.active = None;
                state.configured = None;
                state.restart = true;
                let fails = Shared::fails_held(state, &self.adapter.flavor);
                state.cancel_requests(out, now);
                // Children that worked did not survive it either.
                state.end_children(crate::flavor::SubagentStatus::Failed, out, now);
                if fails {
                    state.fail_held(self, out, now);
                }
                // What still worked beside the turns did not survive it.
                state.close_carried_by_exit(out, now);
                // After the turn, which keeps what it left idle.
                state.end_released(out, now, "failed");
                state.forget_background(out, now);
                if state.turn.is_none() && state.session.startup_phase.is_none() {
                    state.report_phase(None, out, now);
                }
            }
        });
    }
}

impl State {
    /// `reportStartupPhase`: what the user waits for while the agent starts.
    fn report_phase(&mut self, asked: Option<&str>, out: &mut Vec<AdapterEvent>, now: Timestamp) {
        let launches = self.restart && self.turn.is_none();
        let phase = asked.or(launches.then_some("launch"));
        let shown = self
            .session
            .startup_phase
            .as_ref()
            .map(|phase| phase.as_str());
        if !self.open || shown == phase {
            return;
        }
        self.session.startup_phase = phase.and_then(|phase| phase.parse().ok());
        self.session.updated_at = now;
        out.push(AdapterEvent::SessionUpdated(Box::new(self.session.clone())));
    }
}

impl State {
    fn send(&self, event: AdapterEvent) {
        if let Some(out) = &self.out {
            // Nobody listens any more: the session is being dropped.
            let _ = out.send(Ok(event));
        }
    }

    /// Runs `change` with the turn and a place for its events.
    fn with_turn<T>(
        &mut self,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
        change: impl FnOnce(&mut Self, &mut Turn, &mut Emit<'_>) -> T,
    ) -> Option<T> {
        let mut turn = self.turn.take()?;
        let names = self.names.clone();
        let mut emit = Emit {
            names: &names,
            now,
            out,
        };
        let result = change(self, &mut turn, &mut emit);
        self.turn = Some(turn);
        Some(result)
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn update<T>(
        &self,
        change: impl FnOnce(&mut State, &mut Vec<AdapterEvent>, Timestamp) -> T,
    ) -> T {
        let result = {
            let mut state = self.lock();
            let mut out = Vec::new();
            let now = self.adapter.host.env.now();
            let result = change(&mut state, &mut out, now);
            if self.adapter.flavor.follows_subagents() {
                state.follow_subagents(now.epoch_millis());
            }
            for event in out {
                state.send(event);
            }
            result
        };
        self.changed.notify_one();
        result
    }

    fn runtime(&self) -> Option<Arc<Runtime>> {
        self.lock().runtime.clone()
    }

    fn rewritten<T>(&self, change: impl FnOnce(&mut dyn Rewrite) -> T) -> Option<T> {
        let mut rewrite = self.rewrite.lock().unwrap_or_else(PoisonError::into_inner);
        let rewrite = rewrite.as_mut()?;
        Some(change(&mut **rewrite))
    }

    /// A `session/update` of the agent, already in the general form. Returns
    /// what has to be done before its next message is read.
    fn receive(self: &Arc<Self>, runtime: &Arc<Runtime>, params: &Object) -> Option<Later> {
        let flavor = &self.adapter.flavor;
        let follow = self.update(|state, out, now| {
            if state
                .runtime
                .as_ref()
                .is_none_or(|live| !Arc::ptr_eq(live, runtime))
            {
                return None;
            }
            let session = text_of(params, "sessionId").map(str::to_owned)?;
            state.update(
                flavor,
                &session,
                params,
                out,
                now,
                &*self.adapter.host.random,
            )
        });
        let shared = Arc::clone(self);
        match follow? {
            Follow::Settle => Some(Box::pin(shared.settle_on_idle())),
            Follow::Look => Some(Box::pin(async move { shared.reconcile(true).await })),
            Follow::ReplyEnded { session, updates } => {
                Some(Box::pin(shared.reply_ended(session, updates)))
            }
            Follow::Wake => {
                self.offer(Waker::Provider);
                None
            }
        }
    }
}

/// Lets time pass for text that is held back and for what a turn waits for.
async fn timer(shared: Weak<Shared>, changed: Arc<Notify>, ended: CancellationToken) {
    loop {
        let sleep = {
            let Some(shared) = shared.upgrade() else {
                return;
            };
            let due = {
                let state = shared.lock();
                let text = state.turn.as_ref().and_then(Turn::text_due);
                let text = text.map(|due| due.epoch_millis());
                let other = state.next_background_due(&shared.adapter.flavor);
                let records = state.transcripts.due();
                [text, other, records].into_iter().flatten().min()
            };
            let clock = &shared.adapter.host.env.clock;
            due.map(|due| {
                let wait = due - clock.now_millis();
                clock.sleep(Duration::from_millis(u64::try_from(wait).unwrap_or(0)))
            })
        };
        let due = async {
            match sleep {
                Some(sleep) => sleep.await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = ended.cancelled() => return,
            () = changed.notified() => {}
            () = due => {
                let Some(shared) = shared.upgrade() else { return };
                shared.tick().await;
            }
        }
    }
}

/// The native session of a thread.
fn native_id(thread: &ProviderThread) -> Option<&str> {
    let native = thread.native_thread_ref.as_ref()?;
    native.native_id.as_ref().map(|id| id.as_str())
}
