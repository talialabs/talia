//! Opening a session, and the native session of its thread (`openSession`,
//! `registerThread` and `applySelection` of `adapter.ts`).

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, PoisonError};
use std::time::Duration;

use indexmap::IndexMap;
use serde_json::{Value, json};
use talia_model::*;
use talia_provider::{AdapterError, AdapterEvent, NativeLog, OpenAdapterSession, OpenSession};
use tokio::sync::{Mutex, Notify, mpsc, watch};
use tokio_util::sync::CancellationToken;

use super::finalize::{PI_REQUEST_TIMEOUT, count};
use super::{Choices, NativeThread, Shared, State, patched, pump, record, runtime};
use crate::adapter::{Instance, capabilities};
use crate::launch::{self, Env, Launch};
use crate::models;
use crate::rpc::{Command, Connection, Events, RpcError};

/// What may load extensions or run their hooks takes longer than a command.
const SESSION_TIMEOUT: Duration = Duration::from_secs(60);
const SWITCH_WHILE_AWAITED: &str = "Cannot switch Pi threads while native work is awaiting a turn";

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct Refused(String);

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// Pi started as this session starts it.
struct Start<'a> {
    program: &'a str,
    launch_args: &'a [String],
    extension: &'a Path,
    mcp: Option<&'a talia_provider::McpSession>,
    environment: &'a Env,
    cwd: &'a str,
    runtime_mode: &'a str,
    host: &'a crate::host::Host,
    thread: &'a ThreadId,
}

impl Start<'_> {
    async fn spawn(&self, session_path: Option<&str>) -> Result<(Connection, Events), RpcError> {
        let launch = Launch {
            launch_args: self.launch_args,
            extension: Some(self.extension),
            mcp: self.mcp,
            session_path,
            runtime_mode: Some(self.runtime_mode),
            ..Launch::default()
        };
        let (args, env) = launch::build(&launch, self.environment);
        let scopes = &self.host.scopes;
        let launched = scopes.wrap(talia_agent_scope::Launch {
            command: self.program,
            args: &args,
            name: "pi",
            thread: Some(self.thread.as_str()),
            env: &env,
            survives_restart: false,
            shared: false,
        });
        let launched = launched.await;
        let command = Command {
            program: &launched.command,
            args: &launched.args,
            env: &env,
            cwd: Some(Path::new(self.cwd)),
            marker: self.host.env.uuids.v4(),
        };
        let started = Connection::spawn(&command, Arc::clone(&self.host.env.clock))?;
        if let Some(unit) = launched.unit {
            scopes.stop_after(unit, started.0.gone());
        }
        Ok(started)
    }
}

/// Whether Pi may be started on `file` here: a workspace handoff moves the
/// thread, and the file's header still names the old folder.
pub(super) fn header_names(file: &str, cwd: &str) -> bool {
    let Ok(opened) = std::fs::File::open(file) else {
        return true;
    };
    let mut header = String::new();
    if BufReader::new(opened).read_line(&mut header).is_err() || header.is_empty() {
        return true;
    }
    let header: Value = talia_json::parse(header.trim_end()).unwrap_or_default();
    let Some(named) = text(&header, "cwd") else {
        return true;
    };
    named == cwd || std::fs::canonicalize(cwd).is_ok_and(|real| real == Path::new(named))
}

pub(crate) async fn open(
    instance: Arc<Instance>,
    input: OpenSession,
) -> Result<OpenAdapterSession, AdapterError> {
    let refused = |detail: String| AdapterError::OpenSession {
        driver: instance.driver.clone(),
        session: input.provider_session_id.clone(),
        requires_sign_in: false,
        cause: Some(Arc::new(Refused(detail))),
    };
    if json!(input.runtime_policy.interaction_mode) == "plan" {
        return Err(refused(
            "Pi does not support dedicated Plan mode".to_owned(),
        ));
    }
    let cwd = match &input.runtime_policy.cwd {
        Some(cwd) => cwd.clone(),
        None => instance.host.cwd.display().to_string(),
    };
    let launch_args =
        launch::resolve_launch_args(&instance.settings.launch_args).map_err(&refused)?;
    let mcp = instance.host.mcp.read(&input.thread_id);
    let dir = instance.host.state_dir.join("pi");
    let unique = instance.host.env.uuids.v4();
    let initial = input.initial_native_thread_id.clone();
    let checked_cwd = cwd.clone();
    let prepared = tokio::task::spawn_blocking(move || {
        let extension = launch::materialize_extension(&dir, &unique)?;
        let session = initial.filter(|file| header_names(file, &checked_cwd));
        Ok::<_, std::io::Error>((extension, session))
    });
    let (extension, session_path) = match prepared.await {
        Ok(Ok(prepared)) => prepared,
        Ok(Err(error)) => return Err(refused(format!("Could not write Pi's extension: {error}"))),
        Err(error) => return Err(refused(error.to_string())),
    };
    let mut environment = instance.env.clone();
    for (name, value) in &input.runtime_policy.environment {
        environment.insert(name.into(), value.reveal().into());
    }
    environment.insert(
        "T3CODE_THREAD_ID".into(),
        input.thread_id.to_string().into(),
    );
    let runtime_mode = json!(input.runtime_policy.runtime_mode);
    let runtime_mode = runtime_mode.as_str().unwrap_or_default().to_owned();
    let start = Start {
        program: &instance.settings.binary_path,
        launch_args: &launch_args,
        extension: &extension,
        mcp: mcp.as_deref(),
        environment: &environment,
        cwd: &cwd,
        runtime_mode: &runtime_mode,
        host: &instance.host,
        thread: &input.thread_id,
    };
    let (connection, events) = start
        .spawn(session_path.as_deref())
        .await
        .map_err(|error| AdapterError::OpenSession {
            driver: instance.driver.clone(),
            session: input.provider_session_id.clone(),
            requires_sign_in: false,
            cause: Some(Arc::new(error)),
        })?;
    let now = instance.host.env.now();
    let session: ProviderSession = record(
        &instance.driver,
        json!({
            "id": input.provider_session_id,
            "driver": instance.driver,
            "providerInstanceId": instance.id,
            "status": "ready",
            "cwd": cwd,
            "model": input.model_selection.model,
            "capabilities": capabilities(),
            "extensionStatuses": [],
            "createdAt": now,
            "updatedAt": now,
            "lastError": null,
        }),
    )?;
    let (out, mut waiting) = mpsc::unbounded_channel();
    // Upstream's queue has no limit; the forwarder gives the consumer its
    // bounded stream without making the reader wait.
    let (sender, receiver) = mpsc::channel(256);
    tokio::spawn(async move {
        while let Some(event) = waiting.recv().await {
            if sender.send(event).await.is_err() {
                break;
            }
        }
    });
    let shown = Arc::new(StdMutex::new(session.clone()));
    let state = State {
        driver: instance.driver.clone(),
        env: instance.host.env.clone(),
        out: Some(out),
        session,
        shown: Arc::clone(&shown),
        thread: None,
        prompts: IndexMap::new(),
        approvals: HashSet::new(),
        follow_ups: HashMap::new(),
        subagents: Default::default(),
        choices: Choices::default(),
        leaf: None,
        leaf_stale: false,
        next_prompt: 0,
        awaiting: Vec::new(),
        compactions_awaiting: Vec::new(),
        compacting: false,
        held: Vec::new(),
        rejected_held: 0,
        released: None,
        stop_requested: false,
        unsolicited: false,
        closed: false,
        barrier: None,
        registration_attempted: false,
        last_file: None,
        out_of_turn_errors: Vec::new(),
        wake: None,
        next_wake: 0,
        open_tools: HashMap::new(),
        past: Vec::new(),
        generation: 0,
    };
    let opened = state.session.clone();
    let shared = Arc::new(Shared {
        thread_id: input.thread_id,
        session_id: input.provider_session_id,
        cwd,
        runtime_mode,
        launch_args,
        extension,
        mcp,
        environment,
        connection: StdMutex::new(Arc::new(connection)),
        state: Mutex::new(state),
        activating: watch::Sender::new(session_path.is_some()),
        lifecycle: Mutex::new(()),
        shown,
        rolling_back: AtomicBool::new(false),
        drained: Notify::new(),
        asked: Arc::default(),
        samplers: StdMutex::default(),
        ended: CancellationToken::new(),
        native: NativeLog::current(),
        instance: Arc::clone(&instance),
    });
    pump::spawn(Arc::clone(&shared), 0, events);
    Ok(OpenAdapterSession {
        runtime: Arc::new(runtime::Session::new(shared, opened)),
        events: receiver,
    })
}

impl State {
    fn set_startup_phase(&mut self, phase: Option<&str>) {
        let mut session = json!(self.session);
        let Some(fields) = session.as_object_mut() else {
            return;
        };
        if fields.get("startupPhase").and_then(Value::as_str) == phase {
            return;
        }
        match phase {
            Some(phase) => fields.insert("startupPhase".to_owned(), phase.into()),
            None => fields.remove("startupPhase"),
        };
        fields.insert("updatedAt".to_owned(), json!(self.now()));
        if let Ok(changed) = record::<ProviderSession>(&self.driver, session) {
            self.set_session(changed);
        }
    }

    fn statuses(&self) -> Vec<Value> {
        json!(self.session)["extensionStatuses"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    fn set_statuses(&mut self, statuses: Vec<Value>) {
        if self.statuses() != statuses {
            self.session_changed(json!({ "extensionStatuses": statuses }));
        }
    }

    fn set_model(&mut self, model: &str) {
        self.session_changed(json!({ "model": model }));
    }
}

/// How much the model Pi names holds, when it says.
fn context_window(model: &Value) -> Option<u64> {
    text(model, "provider")?;
    text(model, "id")?;
    count(&model["contextWindow"]).filter(|window| *window > 0)
}

impl Shared {
    pub(super) async fn request_within(
        &self,
        command: Value,
        limit: Duration,
    ) -> Result<Value, RpcError> {
        self.connection().request_within(command, limit).await
    }

    pub(super) async fn request(&self, command: Value) -> Result<Value, RpcError> {
        self.request_within(command, PI_REQUEST_TIMEOUT).await
    }

    pub(super) fn rpc_failed(&self, error: RpcError) -> AdapterError {
        AdapterError::Protocol {
            driver: self.driver().clone(),
            detail: error.to_string(),
            reason: None,
            payload: None,
            cause: Some(Arc::new(error)),
        }
    }

    /// A new Pi in the place of one that failed, on no session file.
    async fn replace_connection(self: &Arc<Self>) -> Result<(), RpcError> {
        let (old, generation) = {
            let mut state = self.state.lock().await;
            // What the old one still says, its end included, is not heard.
            state.generation += 1;
            self.cancel_prompts(&mut state).await;
            (self.connection(), state.generation)
        };
        old.terminate().await;
        let start = Start {
            program: &self.instance.settings.binary_path,
            launch_args: &self.launch_args,
            extension: &self.extension,
            mcp: self.mcp.as_deref(),
            environment: &self.environment,
            cwd: &self.cwd,
            runtime_mode: &self.runtime_mode,
            host: &self.instance.host,
            thread: &self.thread_id,
        };
        let (connection, events) = self.native.clone().during(start.spawn(None)).await?;
        {
            let mut state = self.state.lock().await;
            // It was closed or stopped meanwhile, and nobody would end this Pi.
            if state.closed || state.stop_requested {
                drop(state);
                connection.terminate().await;
                return Err(RpcError::new("spawn", "The Pi session has ended"));
            }
            *self
                .connection
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Arc::new(connection);
            // The replaced Pi's compaction never ends, so what it held would
            // wait for ever.
            state.compacting = false;
            state.rejected_held = 0;
            state.held.clear();
            if let Some(thread) = state.thread.as_mut() {
                thread.settled = None;
            }
            // Its calls and what it started by itself ended with it.
            state.open_tools.clear();
            state.past.clear();
            state.subagents = Default::default();
            self.drop_wake(&mut state);
        }
        pump::spawn(Arc::clone(self), generation, events);
        Ok(())
    }

    /// Switches, starts or forks Pi's native session. True if an extension
    /// cancelled it.
    pub(super) async fn lifecycle_request(
        self: &Arc<Self>,
        command: Value,
    ) -> Result<bool, AdapterError> {
        let before = {
            let mut state = self.state.lock().await;
            let before = state.statuses();
            // Extensions start again with the session.
            state.set_statuses(Vec::new());
            before
        };
        match self.request_within(command, SESSION_TIMEOUT).await {
            Ok(result) if result["cancelled"] == true => {
                let mut state = self.state.lock().await;
                let now = state.statuses();
                let mut kept: Vec<Value> = before
                    .iter()
                    .map(|old| {
                        let newer = now.iter().find(|it| it["key"] == old["key"]);
                        newer.unwrap_or(old).clone()
                    })
                    .collect();
                let added = now
                    .iter()
                    .filter(|it| !before.iter().any(|old| old["key"] == it["key"]));
                kept.extend(added.cloned());
                kept.truncate(32);
                state.set_statuses(kept);
                Ok(true)
            }
            Ok(_) => Ok(false),
            Err(error) => {
                // The failed request can leave Pi's session disposed of.
                self.connection().terminate().await;
                Err(self.rpc_failed(error))
            }
        }
    }

    pub(super) async fn discover_models(&self) {
        let command = json!({ "type": "get_available_models" });
        if let Ok(mut listed) = self.request(command).await
            && let Some(Value::Array(models)) = listed.get_mut("models").map(Value::take)
        {
            self.state.lock().await.choices.models = Some(models);
        }
    }

    /// Makes Pi's native session the thread's, and says which it is.
    pub(super) async fn register_thread(
        self: &Arc<Self>,
        app_thread: ThreadId,
        existing: Option<&ProviderThread>,
        publish: bool,
    ) -> Result<ProviderThread, AdapterError> {
        if self.rolling_back.load(Ordering::SeqCst) {
            return Err(self.protocol("Cannot register a Pi thread during rollback"));
        }
        let Ok(_lifecycle) = self.lifecycle.try_lock() else {
            return Err(self.protocol("Cannot register a Pi thread during registration"));
        };
        let resume = existing
            .and_then(|it| it.native_thread_ref.as_ref())
            .and_then(|it| it.native_id.as_ref())
            .map(|id| id.as_str().to_owned());
        let needs_new = {
            let mut state = self.state.lock().await;
            if state.closed {
                return Err(self.protocol("The Pi session has ended"));
            }
            if state.turn().is_some() {
                return Err(self.protocol("Cannot register a Pi thread while a turn is active"));
            }
            // Work that waits for its turn belongs to the session as it is.
            if state.wake.is_some() {
                let held = state.thread.as_ref().filter(|held| {
                    held.record.app_thread_id.as_ref() == Some(&app_thread)
                        && existing.is_none_or(|_| resume.as_deref() == state.native_file())
                });
                return match held {
                    Some(held) => Ok(held.record.clone()),
                    None => Err(self.protocol(SWITCH_WHILE_AWAITED)),
                };
            }
            let needs_new = resume.is_none() && state.registration_attempted;
            state.registration_attempted = true;
            needs_new
        };

        // Asked first, so that a Pi that could not start on the session file is
        // replaced before anything is sent to it.
        let activating = *self.activating.borrow();
        let mut live = None;
        if resume.is_some() || activating {
            let get = json!({ "type": "get_state" });
            let mut first = self.request_within(get.clone(), SESSION_TIMEOUT).await;
            let stopping = self.state.lock().await.stop_requested;
            if let Err(error) = &first
                && activating
                && matches!(error.operation(), "read" | "write")
                && !stopping
            {
                first = match self.replace_connection().await {
                    Ok(()) => self.request_within(get, SESSION_TIMEOUT).await,
                    Err(error) => Err(error),
                };
            }
            self.activating.send_replace(false);
            live = Some(first.map_err(|error| self.rpc_failed(error))?);
        }

        let resolved = |file: &str| {
            talia_claude::launch::resolve(Some(&self.cwd), file)
                .display()
                .to_string()
        };
        // Switching reloads extensions, so a file already open stays.
        let attached = live
            .as_ref()
            .and_then(|it| text(it, "sessionFile"))
            .map(&resolved);
        let already = resume
            .as_deref()
            .map(&resolved)
            .is_some_and(|file| attached.as_deref() == Some(file.as_str()));
        if !already && (resume.is_some() || needs_new) {
            {
                let mut state = self.state.lock().await;
                if state.wake.is_some() {
                    return Err(self.protocol(SWITCH_WHILE_AWAITED));
                }
                if let Some(resume) = &resume {
                    state.last_file = Some(resume.clone());
                }
                // A switch that fails may have changed Pi all the same.
                state.thread = None;
                state.choices = Choices {
                    tier_may_be_set: state.choices.tier_may_be_set,
                    models: state.choices.models.take(),
                    ..Choices::default()
                };
            }
            let switched = if let Some((resume, existing)) = resume.as_ref().zip(existing) {
                self.state.lock().await.set_startup_phase(Some("resume"));
                // A thread that moved goes on in a copy that names this folder.
                let switched = match self.file_in_cwd(resume, existing.created_at).await {
                    Ok(path) => {
                        let command = json!({ "type": "switch_session", "sessionPath": path });
                        self.lifecycle_request(command).await
                    }
                    Err(error) => Err(error),
                };
                self.state.lock().await.set_startup_phase(None);
                switched
            } else {
                self.lifecycle_request(json!({ "type": "new_session" }))
                    .await
            };
            let cancelled = match switched {
                Ok(cancelled) => cancelled,
                Err(error) => {
                    // A thread can still start on a new session, which takes a
                    // Pi that runs.
                    let over = {
                        let state = self.state.lock().await;
                        state.closed || state.stop_requested || state.unsolicited
                    };
                    if !over && let Err(replaced) = self.replace_connection().await {
                        tracing::warn!(error = %replaced, "could not start Pi again");
                    }
                    return Err(error);
                }
            };
            if cancelled {
                return Err(self.protocol("A Pi extension cancelled the session switch"));
            }
            live = None;
        }
        let live = match live {
            Some(live) => live,
            None => {
                let get = json!({ "type": "get_state" });
                self.request(get)
                    .await
                    .map_err(|error| self.rpc_failed(error))?
            }
        };
        if self.state.lock().await.choices.models.is_none() {
            self.discover_models().await;
        }
        let Some(file) = text(&live, "sessionFile").map(&resolved) else {
            return Err(self.protocol("get_state returned no persisted sessionFile"));
        };

        let thread = {
            let mut state = self.state.lock().await;
            let model = &live["model"];
            state.choices.context_window = context_window(model);
            // Pi's own defaults are read before anything is chosen for it.
            if state.choices.baseline_model.is_none()
                && state.choices.model.is_none()
                && let (Some(provider), Some(id)) = (text(model, "provider"), text(model, "id"))
            {
                state.choices.baseline_model = Some((provider.to_owned(), id.to_owned()));
            }
            if state.choices.baseline_thinking.is_none() && state.choices.thinking.is_none() {
                let level = text(&live, "thinkingLevel").map(str::to_owned);
                state.choices.baseline_thinking.clone_from(&level);
                state.choices.thinking = level;
            }
            if needs_new && state.last_file.as_deref() == Some(file.as_str()) {
                return Err(self.protocol("Pi did not create a distinct session file"));
            }
            state.last_file = Some(file.clone());
            let now = state.now();
            let reference = state.native_ref(&file, "strong");
            let thread = match existing {
                Some(existing) => {
                    let mut patch = json!({
                        "providerSessionId": self.session_id,
                        "nativeThreadRef": reference,
                        "status": "idle",
                        "updatedAt": now,
                    });
                    if needs_new {
                        patch["nativeConversationHeadRef"] = Value::Null;
                        patch["contextUsage"] = Value::Null;
                    }
                    patched(&state.driver, existing, patch)
                        .ok_or_else(|| self.protocol("Failed to build a provider record"))?
                }
                None => record::<ProviderThread>(
                    &state.driver,
                    json!({
                        "id": derive::provider_thread(&state.driver, None, &file),
                        "driver": state.driver,
                        "providerInstanceId": self.instance.id,
                        "providerSessionId": self.session_id,
                        "appThreadId": app_thread,
                        "ownerNodeId": null,
                        "nativeThreadRef": reference,
                        "nativeConversationHeadRef": null,
                        "status": "idle",
                        "firstRunOrdinal": null,
                        "lastRunOrdinal": null,
                        "handoffIds": [],
                        "forkedFrom": null,
                        "pendingBackgroundTasks": [],
                        "createdAt": now,
                        "updatedAt": now,
                    }),
                )?,
            };
            match state.thread.as_mut() {
                Some(held) if held.record.id == thread.id => held.record = thread.clone(),
                _ => {
                    state.thread = Some(NativeThread {
                        record: thread.clone(),
                        turn: None,
                        settled: None,
                        superseded: HashSet::new(),
                    });
                }
            }
            thread
        };

        let entries = self.request(json!({ "type": "get_entries" })).await.ok();
        let mut state = self.state.lock().await;
        state.leaf = entries
            .as_ref()
            .and_then(|it| text(it, "leafId"))
            .map(str::to_owned);
        state.leaf_stale = entries.is_none();
        if publish {
            state.emit(AdapterEvent::ThreadUpdated {
                thread: Box::new(thread.clone()),
                pending_background_work: None,
                session_scoped: false,
                retained_native_turn_ids: None,
            });
        }
        Ok(thread)
    }

    /// Sets Pi to what the turn chose.
    pub(super) async fn apply_selection(
        &self,
        selection: &ModelSelection,
    ) -> Result<(), AdapterError> {
        let option = |name: &str| {
            let mut options = selection.options.iter().flat_map(|it| it.iter());
            let found = options.find(|it| it.id.as_str() == name)?;
            let value = serde_json::to_value(&found.value).ok()?;
            value.as_str().map(str::to_owned)
        };
        let failed = |error| self.rpc_failed(error);
        let wanted = selection.model.as_str();
        let thinking = option("thinking");
        let (applied, level) = {
            let state = self.state.lock().await;
            (state.choices.model.clone(), state.choices.thinking.clone())
        };
        // An extension can change the model without telling, so what is
        // remembered is checked before it is relied on.
        let cached = wanted != models::INHERIT && applied.as_deref() == Some(wanted);
        let mut drifted = false;
        if cached || (thinking.is_some() && thinking == level) {
            let live = self
                .request(json!({ "type": "get_state" }))
                .await
                .map_err(failed)?;
            let model = &live["model"];
            let reported = format!(
                "{}/{}",
                text(model, "provider").unwrap_or("undefined"),
                text(model, "id").unwrap_or("undefined")
            );
            drifted = cached && applied.as_deref() != Some(reported.as_str());
            self.state.lock().await.choices.thinking =
                text(&live, "thinkingLevel").map(str::to_owned);
        }
        if wanted == models::INHERIT {
            let baseline = self.state.lock().await.choices.baseline_model.clone();
            if applied.is_some()
                && let Some((provider, id)) = baseline
            {
                let command = json!({ "type": "set_model", "provider": provider, "modelId": id });
                let restored = self
                    .request_within(command, SESSION_TIMEOUT)
                    .await
                    .map_err(failed)?;
                let mut state = self.state.lock().await;
                state.choices.thinking = None;
                state.choices.context_window = context_window(&restored);
                state.choices.model = None;
                state.set_model(models::INHERIT);
            }
            let (baseline, level) = {
                let state = self.state.lock().await;
                (
                    state.choices.baseline_thinking.clone(),
                    state.choices.thinking.clone(),
                )
            };
            if thinking.is_none()
                && let Some(baseline) = baseline
                && level.as_deref() != Some(baseline.as_str())
            {
                self.set_thinking(&baseline).await?;
            }
        } else if drifted || applied.as_deref() != Some(wanted) {
            let known = {
                let state = self.state.lock().await;
                let models = state.choices.models.as_deref().unwrap_or_default();
                models::reported(wanted, models)
            };
            // Extensions can add providers after the first listing.
            if !known {
                self.discover_models().await;
            }
            let parsed = {
                let state = self.state.lock().await;
                let models = state.choices.models.as_deref().unwrap_or_default();
                models::resolve_slug(wanted, models)
            };
            let Some((provider, id)) = parsed else {
                let detail = format!("Pi model '{wanted}' must use provider/model format");
                return Err(self.protocol(detail));
            };
            let command = json!({ "type": "set_model", "provider": provider, "modelId": id });
            let selected = self
                .request_within(command, SESSION_TIMEOUT)
                .await
                .map_err(failed)?;
            let mut state = self.state.lock().await;
            // Pi takes the model's own thinking level with a new model.
            state.choices.thinking = None;
            state.choices.context_window = context_window(&selected);
            state.choices.model = Some(wanted.to_owned());
            state.set_model(wanted);
        }
        if let Some(thinking) = thinking
            && self.state.lock().await.choices.thinking.as_deref() != Some(thinking.as_str())
            && models::THINKING_LEVELS.contains(&thinking.as_str())
        {
            self.set_thinking(&thinking).await?;
        }
        let tier = option("serviceTier").filter(|tier| tier != models::STANDARD_TIER);
        if tier.is_some() || self.state.lock().await.choices.tier_may_be_set {
            self.state.lock().await.choices.tier_may_be_set = true;
            let message = match &tier {
                Some(tier) => format!("/t3-service-tier {tier}"),
                None => "/t3-service-tier".to_owned(),
            };
            let result = self
                .request(json!({ "type": "prompt", "message": message.trim_end() }))
                .await
                .map_err(failed)?;
            // Older Pi says nothing of how it took an extension command.
            if text(&result, "disposition").is_some_and(|it| it != "handled") {
                return Err(self.protocol("T3 Code's Pi extension did not apply the service tier"));
            }
            self.state.lock().await.choices.tier_may_be_set = tier.is_some();
        }
        Ok(())
    }

    async fn set_thinking(&self, level: &str) -> Result<(), AdapterError> {
        self.request(json!({ "type": "set_thinking_level", "level": level }))
            .await
            .map_err(|error| self.rpc_failed(error))?;
        self.state.lock().await.choices.thinking = Some(level.to_owned());
        Ok(())
    }
}
