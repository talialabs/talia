//! Threads: a new one, one that goes on, and their titles.

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::{Map, Value, json};
use talia_agent_names as names;
use talia_model::*;
use talia_provider::{EnsureThread, McpSession, ResumeThread, StartTurn};

use super::{Failed, Shared, built, required_native_id};
use crate::adapter::{DRIVER, driver, protocol};
use crate::events::{Step, time_of};
use crate::params::{self, Config, Own, ThreadParams, load_permissions, thread_params};

const RESUME: &str = "thread/resume";
const IN_USE: &str = "This conversation is open in another Codex client, such as the Codex app, the Codex CLI, or an IDE extension. Codex lets one client write to a conversation at a time. Quit that client, then send your message again.";

impl Load {
    fn of(params: &Map<String, Value>, config: Option<&Config>) -> Self {
        let background = |it: &Value| it.get("features.async_compaction").is_some();
        Self {
            servers: { config.iter() }
                .flat_map(|config| config.servers.iter().cloned())
                .collect(),
            background_compaction: params.get("config").is_some_and(background),
            own: Own::of(params),
            is_config_unread: config.is_none(),
        }
    }
}

/// Whether the agent of this rollout called talia's tools by their old names,
/// and may do so again.
async fn called_old_names(rollout: String) -> bool {
    let read = tokio::task::spawn_blocking(move || {
        regex!(CALLED, r#"mcp__t3_code|"server":\s?"t3-code"#);
        talia_claude::old_names::has_line(rollout.as_ref(), &CALLED)
    });
    matches!(read.await, Ok(Ok(true)))
}

impl Failed {
    /// Codex lets one app-server write to a thread, for as long as the thread
    /// is loaded there.
    pub(super) fn thread_in_use(&self) -> Option<String> {
        let is_it = self.refusal().is_some_and(|error| {
            error.code == talia_codex_client::codes::INVALID_REQUEST
                && error.message.contains("already has an active writer")
        });
        is_it.then(|| IN_USE.to_owned())
    }

    pub(super) fn is_archived(&self) -> bool {
        regex!(
            ARCHIVED,
            r"(?i)(?-u:\b)session \S+ is archived(?-u:\b)|(?-u:\b)codex unarchive(?-u:\b)"
        );
        self.refusal()
            .is_some_and(|error| ARCHIVED.is_match(&error.message))
    }
}

/// What a native thread was loaded with, which Codex keeps until it unloads it.
pub(super) struct Load {
    /// The MCP servers of the config then.
    servers: HashSet<String>,
    background_compaction: bool,
    /// What this server's own MCP servers are called there, if it has them.
    pub own: Option<Own>,
    /// Codex could not say what is configured, and the person does not know it.
    pub is_config_unread: bool,
}

/// The thread the user sees waits for a resume, until this is dropped.
struct Resuming {
    shared: Arc<Shared>,
    thread: ThreadId,
}

impl Drop for Resuming {
    fn drop(&mut self) {
        let Self { shared, thread } = self;
        shared.update(|state, now| state.events.startup.resumed(thread, now));
    }
}

/// Codex is resuming a thread, until this is dropped.
struct Counted<'a>(&'a Shared);

impl Drop for Counted<'_> {
    fn drop(&mut self) {
        self.0.lock().resumes -= 1;
    }
}

impl Shared {
    /// `mcpSessions.read`.
    pub(super) fn mcp(&self, thread: Option<&ThreadId>) -> Option<Arc<McpSession>> {
        self.adapter.host.mcp.read(thread?)
    }

    /// `ensureThread`.
    pub(super) async fn new_thread(
        self: &Arc<Self>,
        input: &EnsureThread,
    ) -> Result<ProviderThread, Failed> {
        self.check_retired()?;
        let mcp = self.mcp(Some(&input.thread_id));
        let policy = &input.runtime_policy;
        let config = self.config(policy.cwd.as_deref(), false).await?;
        let selection = &input.model_selection;
        let effort = params::effort(&self.adapter.models(), selection);
        let mut params = thread_params(&ThreadParams {
            thread: Some(&input.thread_id),
            mcp: mcp.as_deref(),
            config: config.as_ref(),
            model: Some(selection.model.as_str()),
            policy: Some(policy),
            effort: effort.as_deref(),
            compaction: self.compaction(),
        });
        let source = if derive::is_delegated_task_thread(&input.thread_id) {
            "subagent"
        } else {
            "user"
        };
        params.insert("threadSource".into(), json!(source));
        let load = Load::of(&params, config.as_ref());
        let answer = self.request("thread/start", Value::Object(params)).await?;
        let native = &answer["thread"];
        let Some(id) = native["id"].as_str() else {
            return Err(protocol("Codex started a thread without an id").into());
        };
        self.update(|state, now| state.events.startup.belongs(id, &input.thread_id, now));
        self.loaded(id, load);
        let thread = json!(input.thread_id);
        Ok(self.record_of(thread, native, Value::Null, Value::Null)?)
    }

    /// `providerThreadFromCodexThread`.
    pub(super) fn record_of(
        &self,
        app_thread: Value,
        native: &Value,
        owner_node: Value,
        forked_from: Value,
    ) -> Result<ProviderThread, talia_provider::AdapterError> {
        let now = self.adapter.host.env.now();
        let id = native["id"].as_str().unwrap_or_default();
        built(json!({
            "id": derive::provider_thread(&driver(), None, id),
            "driver": DRIVER,
            "providerInstanceId": self.adapter.id,
            "providerSessionId": self.session_id,
            "appThreadId": app_thread,
            "ownerNodeId": owner_node,
            "nativeThreadRef": { "driver": DRIVER, "nativeId": id, "strength": "strong" },
            "nativeConversationHeadRef": null,
            "status": "idle",
            "firstRunOrdinal": null,
            "lastRunOrdinal": null,
            "handoffIds": [],
            "forkedFrom": forked_from,
            "createdAt": time_of(&native["createdAt"], now),
            "updatedAt": time_of(&native["updatedAt"], now),
        }))
    }

    /// `resumeThread`.
    pub(super) async fn resume(
        self: &Arc<Self>,
        input: &ResumeThread,
    ) -> Result<ProviderThread, Failed> {
        self.check_retired()?;
        let native = required_native_id(&input.provider_thread)?;
        let app_thread = input
            .thread_id
            .as_ref()
            .or(input.provider_thread.app_thread_id.as_ref());
        if let Some(thread) = app_thread {
            self.update(|state, now| state.events.startup.belongs(native, thread, now));
        }
        let policy = input.runtime_policy.as_ref();
        let cwd = policy.and_then(|policy| policy.cwd.as_deref());
        let config: Option<Config> = self.config(cwd, false).await?;
        let mcp = self.mcp(app_thread);
        let selection = input.model_selection.as_ref();
        let effort = selection.and_then(|it| params::effort(&self.adapter.models(), it));
        let mut params: Map<String, Value> = thread_params(&ThreadParams {
            thread: app_thread,
            mcp: mcp.as_deref(),
            config: config.as_ref(),
            model: selection.map(|selection| selection.model.as_str()),
            policy,
            effort: effort.as_deref(),
            compaction: self.compaction(),
        });
        params.insert("threadId".into(), json!(native));
        params.insert("excludeTurns".into(), json!(true));
        if let (Some(_), Some(policy)) = (&input.restart_continuation_run, policy) {
            params.extend(load_permissions(policy));
        }
        let resuming = app_thread.map(|thread| {
            self.update(|state, now| state.events.startup.resuming(thread, now));
            Resuming {
                shared: Arc::clone(self),
                thread: thread.clone(),
            }
        });
        // What another server goes on with is only copied. The copy is then the
        // thread's own.
        let shared = self.adapter.host.is_shared(native);
        let method = if shared { "thread/fork" } else { RESUME };
        // Codex goes on with an active goal right after its answer, so the
        // thread has to be known before.
        let run = input.restart_continuation_run.as_ref();
        let loading = (!shared).then(|| self.loads_goal(native, &input.provider_thread, run));
        let resumed = self.load(method, native, &params, config.as_ref()).await;
        drop(resuming);
        let answer = resumed?;
        let loaded = answer["thread"]["id"].as_str().unwrap_or_default();
        if shared && loaded == native {
            return Err(Failed::Refused(format!(
                "Codex did not copy its thread {native}."
            )));
        }
        if shared || loaded == native {
            self.update(|state, now| state.events.resumed_with(loaded, &answer, now));
        }
        if let Some(thread) = app_thread.filter(|_| shared) {
            self.update(|state, now| state.events.startup.belongs(loaded, thread, now));
        }
        let native = &answer["thread"];
        let mut thread = input.provider_thread.clone();
        thread.provider_session_id = Some(self.session_id.clone());
        thread.provider_instance_id = self.adapter.id.clone();
        thread.status = built(json!("idle"))?;
        thread.native_thread_ref = built(json!({
            "driver": DRIVER,
            "nativeId": native["id"],
            "strength": "strong",
        }))?;
        thread.updated_at = time_of(&native["updatedAt"], self.adapter.host.env.now());
        Ok(match loading {
            Some(loading) => loading.done(thread),
            None => {
                self.lock().events.startup.knows(loaded, &thread);
                thread
            }
        })
    }

    /// Resumes a thread Codex unloaded, for a request that is not a turn: with
    /// its tools, and no word of a model or of permissions.
    pub(super) async fn reload(
        self: &Arc<Self>,
        thread: &ProviderThread,
        native: &str,
    ) -> Result<(), Failed> {
        self.check_retired()?;
        // What another server goes on with is only copied, and only by a turn.
        if self.adapter.host.is_shared(native) {
            return Err(Failed::Refused(format!(
                "Another server goes on with the Codex thread {native}."
            )));
        }
        // Codex resumes in the thread's saved folder, whose project config can
        // add servers.
        let asked = json!({ "threadId": native, "includeTurns": false });
        let read = self.ask("thread/read", Some(asked)).await.ok();
        let cwd = read.and_then(|it| it["thread"]["cwd"].as_str().map(str::to_owned));
        let config: Option<Config> = self.config(cwd.as_deref(), false).await?;
        let app_thread = thread.app_thread_id.as_ref();
        let mcp = self.mcp(app_thread);
        let mut params = thread_params(&ThreadParams {
            thread: app_thread,
            mcp: mcp.as_deref(),
            config: config.as_ref(),
            model: None,
            policy: None,
            effort: None,
            compaction: self.compaction(),
        });
        params.insert("threadId".into(), json!(native));
        params.insert("excludeTurns".into(), json!(true));
        { self.load(RESUME, native, &params, config.as_ref()) }.await?;
        Ok(())
    }

    /// Loads a thread anew before a turn when it was loaded with a server that
    /// is gone from the config, or when the user turned the compaction beside
    /// turns on or off: Codex changes neither of a thread that is loaded.
    pub(super) async fn refresh(
        self: &Arc<Self>,
        native: &str,
        turn: &StartTurn,
        config: &Config,
    ) -> Result<(), Failed> {
        let compaction = self.compaction();
        let is_old = |load: &Load| {
            let mut servers = load.servers.iter();
            load.background_compaction != compaction.background
                || servers.any(|name| !config.servers.contains(name))
        };
        if !self.lock().loads.get(native).is_some_and(is_old) {
            return Ok(());
        }
        self.unsubscribe(native).await?;
        self.lock().loads.remove(native);
        // The thread keeps the model and the folder that Codex saved for it.
        let mcp = self.mcp(Some(&turn.thread_id));
        let effort = params::effort(&self.adapter.models(), &turn.model_selection);
        let mut params = thread_params(&ThreadParams {
            thread: Some(&turn.thread_id),
            mcp: mcp.as_deref(),
            config: Some(config),
            model: None,
            policy: None,
            effort: effort.as_deref(),
            compaction,
        });
        params.insert("threadId".into(), json!(native));
        params.insert("excludeTurns".into(), json!(true));
        let answer = self.load(RESUME, native, &params, Some(config)).await?;
        if answer["thread"]["id"] == native {
            self.update(|state, now| state.events.resumed_with(native, &answer, now));
        }
        Ok(())
    }

    /// `recordLoad`. A thread that is loaded already keeps what it was loaded
    /// with.
    fn loaded(&self, native: &str, load: Load) {
        let mut state = self.lock();
        match state.loads.get_mut(native) {
            Some(known) => known.servers.extend(load.servers),
            None => {
                state.loads.insert(native.to_owned(), load);
            }
        }
    }

    /// `thread/resume` or `thread/fork`, which an archived conversation refuses
    /// and one that is being unloaded refuses for a moment. Titles wait for the
    /// end of a resume.
    pub(super) async fn load(
        &self,
        method: &'static str,
        native: &str,
        params: &Map<String, Value>,
        config: Option<&Config>,
    ) -> Result<Value, Failed> {
        let load = Load::of(params, config);
        let loading = async {
            let _counted = (method == RESUME).then(|| {
                self.lock().resumes += 1;
                Counted(self)
            });
            self.load_at_last(method, native, params).await
        };
        let loaded = loading.await;
        self.send_waiting_titles().await;
        let answer = loaded?;
        if method == RESUME {
            self.lock().archived.remove(native);
        }
        if let Some(id) = answer["thread"]["id"].as_str() {
            // Under the old names of the servers the old calls are right.
            let has_new_names = load.own.is_some_and(|own| own.has(names::SERVER));
            if has_new_names
                && let Some(path) = answer["thread"]["path"].as_str()
                && called_old_names(path.to_owned()).await
            {
                self.lock().old_names.insert(id.to_owned());
            }
            self.loaded(id, load);
        }
        Ok(answer)
    }

    async fn load_at_last(
        &self,
        method: &'static str,
        native: &str,
        params: &Map<String, Value>,
    ) -> Result<Value, Failed> {
        let params = Value::Object(params.clone());
        match self.request(method, params.clone()).await {
            Err(error) if error.is_archived() => {
                let thread = json!({ "threadId": native });
                self.request("thread/unarchive", thread).await?;
                self.lock().archived.remove(native);
                self.request(method, params).await
            }
            Err(error) if error.is_closing() => {
                self.until_closed(native).await;
                self.request(method, params).await
            }
            loaded => loaded,
        }
    }

    /// `applyThreadName`. Codex ignores a title it is sent during a resume.
    pub(super) async fn retitle(&self, native: &str, title: &str) {
        {
            let mut state = self.lock();
            state.waiting_titles.remove(native);
            if state.titles.get(native).is_some_and(|known| known == title) {
                return;
            }
            state.titles.remove(native);
            if state.resumes > 0 {
                state
                    .waiting_titles
                    .insert(native.to_owned(), title.to_owned());
                return;
            }
        }
        let params = json!({ "threadId": native, "name": title });
        if self.ask("thread/name/set", Some(params)).await.is_ok() {
            let mut state = self.lock();
            state.titles.insert(native.to_owned(), title.to_owned());
        }
    }

    async fn send_waiting_titles(&self) {
        let waiting = {
            let mut state = self.lock();
            if state.resumes > 0 {
                return;
            }
            std::mem::take(&mut state.waiting_titles)
        };
        for (native, title) in waiting {
            self.retitle(&native, &title).await;
        }
    }

    /// A thread that reaches its first turn without `ensureThread`.
    pub(super) fn adopt(self: &Arc<Self>, native: &str, thread: &ThreadId) {
        self.update(|state, now| {
            if state.events.startup.is_known(native) {
                return Step::default();
            }
            state.events.startup.belongs(native, thread, now)
        });
    }
}
