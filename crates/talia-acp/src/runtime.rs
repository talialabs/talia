//! One agent process and the native session it works on: the parts of
//! `AcpSessionRuntime.ts` that an agent speaking the first version needs.

use std::collections::{BTreeSet, HashMap};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use talia_claude_cli::{Command, Spawner};
use talia_prims::Clock;
use talia_prims::js::{trim, utf16_len};
use tokio::sync::{oneshot, watch};

use crate::error::{AUTH_REQUIRED, AcpError, INTERNAL_ERROR, INVALID_PARAMS};
use crate::js::{Object, object, text, trimmed};
use crate::opening::Opening;
pub use crate::opening::Startup;
use crate::update::mode_of_config;
use crate::v2;
use crate::wire::{self, Later, Peer, Wire};

/// How long an agent has to start and open its session.
const STARTUP: Duration = Duration::from_secs(90);
/// How long an agent has to end its prompt after it was told to.
const CANCEL: Duration = Duration::from_secs(15);

/// How long an agent has to close its session.
const CLOSE: Duration = Duration::from_secs(10);

/// Who hears what the agent does in its sessions. Called from the reading
/// task, so in order, and none may wait.
pub trait Listener: Send + Sync {
    /// The parameters of a `session/update`. What is returned is done before
    /// the agent's next message is read.
    fn update(&self, runtime: &Arc<Runtime>, params: Object) -> Option<Later>;
    /// A request of the agent, to be answered through [`Runtime::respond`].
    fn request(&self, runtime: &Arc<Runtime>, id: Value, method: &str, params: Object);
    /// A notification the protocol does not name.
    fn notification(&self, _runtime: &Arc<Runtime>, _method: &str, _params: &Value) {}
    /// The process is gone.
    fn closed(&self, runtime: &Arc<Runtime>, error: &AcpError);
    /// The way to sign in that is asked for, where one is configured and the
    /// agent may no longer offer it. `initialized` is its answer to the greeting.
    fn sign_in_method(&self, configured: &str, _initialized: &Value) -> String {
        configured.to_owned()
    }
    /// Why the release that greeted is not to be used, where it is not.
    fn refusal(&self, _initialized: &Value, _command: &Command) -> Option<String> {
        None
    }
}

/// What the agent is told when it starts.
#[derive(Debug, Clone)]
pub struct Launch {
    pub command: Command,
    pub client_info: Value,
    pub client_capabilities: Value,
    pub auth_method: Option<String>,
    /// Signs in before the session is opened, not when the agent asks for it.
    pub authenticate_eagerly: bool,
    /// Prefers `session/resume`, which does not repeat the conversation.
    pub prefer_resume: bool,
    pub cwd: String,
    pub mcp_servers: Vec<Value>,
    pub additional_directories: Vec<String>,
}

#[derive(Debug, Clone, Default)]
struct Settings {
    session: Option<String>,
    initialized: Value,
    config: Vec<Value>,
    mode: Option<String>,
    modes: Vec<Value>,
    /// `models` of the session, for an agent that lists them outside its options.
    models: Option<Value>,
    /// HTTP MCP servers are sent only to an agent that says it takes them.
    drop_unadvertised_http: bool,
    /// Stand in for the MCP servers of the same name.
    bridges: Vec<Value>,
    /// An agent that says it takes HTTP servers gets those instead.
    mcp_over_http: bool,
    /// The agent speaks version 2 of the protocol.
    v2: bool,
    /// Counts updates of the agent, so that an answer does not undo one.
    revision: u64,
}

/// How long a session that was just opened has to list its commands.
const LOADED_COMMANDS_WAIT: Duration = Duration::from_secs(2);

pub struct Runtime {
    wire: Wire,
    /// The commands each session listed, by name in small letters.
    commands: watch::Sender<HashMap<String, BTreeSet<String>>>,
    launch: Launch,
    settings: Mutex<Settings>,
    listener: Arc<dyn Listener>,
    clock: Arc<dyn Clock>,
    /// How many prompts the agent works on.
    prompts: watch::Sender<usize>,
    /// Version 2: the number of the prompt whose turn the agent works on, and
    /// who waits for the turn to go idle.
    ending: Mutex<Option<(i64, oneshot::Sender<Value>)>>,
    /// Set for an agent whose first prompt is held ([`Startup`]).
    opening: std::sync::OnceLock<Arc<Opening>>,
}

struct Ears {
    runtime: std::sync::OnceLock<std::sync::Weak<Runtime>>,
    listener: Arc<dyn Listener>,
}

impl Ears {
    fn runtime(&self) -> Option<Arc<Runtime>> {
        self.runtime.get()?.upgrade()
    }
}

impl Peer for Ears {
    fn notification(&self, method: &str, params: Value) -> Option<Later> {
        let runtime = self.runtime()?;
        if method != "session/update" {
            self.listener.notification(&runtime, method, &params);
            return None;
        }
        let Value::Object(mut params) = params else {
            return None;
        };
        let v2 = runtime.settings().v2;
        if v2 {
            v2::update(&mut params);
        }
        runtime.observe(&params);
        if let Some(opening) = runtime.opening.get() {
            opening.heard(&params);
        }
        let ended = v2.then(|| runtime.idle(&params)).flatten();
        let later = self.listener.update(&runtime, params);
        // Only now: what came before the end is part of the turn.
        let Some((sender, answer)) = ended else {
            return later;
        };
        match later {
            Some(later) => Some(Box::pin(async move {
                later.await;
                let _ = sender.send(answer);
            })),
            None => {
                let _ = sender.send(answer);
                None
            }
        }
    }

    fn request(&self, id: Value, method: &str, params: Value) {
        let Some(runtime) = self.runtime() else {
            return;
        };
        match params {
            Value::Object(mut params) => {
                if method == "session/request_permission" && runtime.settings().v2 {
                    v2::permission(&mut params, &id);
                }
                self.listener.request(&runtime, id, method, params);
            }
            _ => runtime.respond(id, Err(AcpError::request(INVALID_PARAMS, "Invalid params"))),
        }
    }

    fn closed(&self, error: &AcpError) {
        if let Some(runtime) = self.runtime() {
            self.listener.closed(&runtime, error);
        }
    }
}

/// The values a select option offers, groups included.
#[must_use]
pub fn choices(option: &Value) -> Vec<&Value> {
    let entries = option["options"].as_array().into_iter().flatten();
    entries
        .flat_map(|entry| match entry["options"].as_array() {
            Some(group) => group.iter().collect(),
            None => vec![entry],
        })
        .collect()
}

#[must_use]
pub fn offers(option: &Value, value: &str) -> bool {
    choices(option)
        .iter()
        .any(|choice| choice["value"] == value)
}

/// The id a choice of a select option has in the app (`acpChoiceId`): an empty
/// value has an id of its own, and a value that reads as that id another one.
/// `None` when the value cannot be offered.
#[must_use]
pub fn choice_id(value: &str) -> Option<String> {
    const EMPTY: &str = "_t3/empty";
    let opaque = !value.is_empty() && value == trim(value) && utf16_len(value) <= 256;
    match value {
        "" => Some(EMPTY.to_owned()),
        EMPTY => Some(format!("{:_<257}", format!("{EMPTY}/"))),
        value => opaque.then(|| value.to_owned()),
    }
}

/// The first option that picks the model.
#[must_use]
pub fn model_option(options: &[Value]) -> Option<&Value> {
    options.iter().find(|option| {
        option["category"] == "model"
            && option["type"] == "select"
            && trimmed(option.get("id")).is_some()
    })
}

/// What version 2 of the protocol is told: less than version 1, which also
/// hears of files and terminals (`toV2InitializeRequest`).
fn v2_capabilities(capabilities: &Value) -> Value {
    let mut told = serde_json::Map::new();
    if !capabilities["session"]["promptSuggestions"].is_null() {
        told.insert("session".to_owned(), json!({"promptSuggestions": {}}));
    }
    if capabilities["auth"]["terminal"] == true {
        told.insert("auth".to_owned(), json!({"terminal": {}}));
    }
    for name in ["elicitation", "_meta"] {
        if let Some(value) = capabilities.get(name) {
            told.insert(name.to_owned(), value.clone());
        }
    }
    Value::Object(told)
}

impl Runtime {
    fn settings(&self) -> MutexGuard<'_, Settings> {
        self.settings.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the agent speaks version 2 of the protocol, in which a client
    /// has no terminals to offer.
    pub fn is_v2(&self) -> bool {
        self.settings().v2
    }

    /// Starts the agent, greets it and signs in. The session is opened by
    /// [`Self::open`].
    pub async fn start(
        spawner: &dyn Spawner,
        launch: Launch,
        clock: Arc<dyn Clock>,
        listener: Arc<dyn Listener>,
    ) -> Result<Arc<Self>, AcpError> {
        let ears = Arc::new(Ears {
            runtime: std::sync::OnceLock::new(),
            listener: Arc::clone(&listener),
        });
        let peer = Arc::clone(&ears);
        let heard_by = Arc::clone(&clock);
        let wire = wire::start(spawner, &launch.command, heard_by, move |_| peer)?;
        let runtime = Arc::new(Self {
            wire,
            commands: watch::Sender::default(),
            launch,
            settings: Mutex::default(),
            listener,
            clock,
            prompts: watch::Sender::new(0),
            ending: Mutex::default(),
            opening: std::sync::OnceLock::new(),
        });
        let _ = ears.runtime.set(Arc::downgrade(&runtime));
        let greeted = runtime.within_startup("initialize", runtime.greet()).await;
        if greeted.is_err() {
            runtime.kill();
        }
        greeted.map(|()| runtime)
    }

    async fn within_startup<T>(
        &self,
        method: &str,
        work: impl Future<Output = Result<T, AcpError>>,
    ) -> Result<T, AcpError> {
        let done = talia_prims::clock::timeout(&*self.clock, STARTUP, work).await;
        done.unwrap_or_else(|| {
            Err(AcpError::Transport {
                method: method.to_owned(),
                detail: "The agent did not answer within 90 seconds".to_owned(),
            })
        })
    }

    async fn greet(&self) -> Result<(), AcpError> {
        let Launch {
            client_info,
            client_capabilities,
            ..
        } = &self.launch;
        // Both versions' names, so that either agent reads it.
        let params = json!({
            "protocolVersion": 2,
            "info": client_info,
            "capabilities": v2_capabilities(client_capabilities),
            "clientCapabilities": client_capabilities,
            "clientInfo": client_info,
        });
        let answer = self.wire.request("initialize", params).await?;
        let initialized = {
            let mut settings = self.settings();
            settings.v2 = v2::greeted(&answer);
            settings.initialized = match settings.v2 {
                true => v2::initialized(&answer),
                false => answer,
            };
            settings.initialized.clone()
        };
        if let Some(why) = self.listener.refusal(&initialized, &self.launch.command) {
            return Err(AcpError::request(INTERNAL_ERROR, why));
        }
        if self.launch.authenticate_eagerly {
            self.authenticate().await?;
        }
        Ok(())
    }

    /// The configured way to sign in, or else the first one the agent can do
    /// by itself (`selectAcpAgentAuthMethod`).
    fn auth_method(&self) -> Option<String> {
        let settings = self.settings();
        if let Some(configured) = &self.launch.auth_method {
            let initialized = &settings.initialized;
            return Some(self.listener.sign_in_method(configured, initialized));
        }
        let offered = settings.initialized["authMethods"].as_array()?;
        let own = offered
            .iter()
            .find(|method| matches!(method["type"].as_str(), None | Some("agent")))?;
        own["id"].as_str().map(str::to_owned)
    }

    async fn authenticate(&self) -> Result<(), AcpError> {
        if let Some(method) = self.auth_method() {
            let params = json!({"methodId": method});
            self.request("authenticate", params).await?;
        }
        Ok(())
    }

    /// Opens a new session, or the one with the given id. `meta` is what the
    /// request carries beside the parameters of the protocol.
    pub async fn open(&self, id: Option<&str>, meta: Option<Value>) -> Result<String, AcpError> {
        self.within_startup("session/new", async {
            match self.open_once(id, meta.as_ref()).await {
                Err(error)
                    if error.code() == Some(AUTH_REQUIRED) && self.auth_method().is_some() =>
                {
                    self.authenticate().await?;
                    self.open_once(id, meta.as_ref()).await
                }
                opened => opened,
            }
        })
        .await
    }

    async fn open_once(&self, id: Option<&str>, meta: Option<&Value>) -> Result<String, AcpError> {
        let method = match id {
            None => "session/new",
            Some(_) => self.reopen_method().ok_or_else(|| {
                AcpError::request(INVALID_PARAMS, "This agent cannot reopen a session.")
            })?,
        };
        self.activate(method, id, meta).await
    }

    /// Opens a new session and signs in nowhere, for a session nobody sees: a
    /// sign-in the agent asks for could open a browser.
    pub async fn open_unsigned(&self) -> Result<String, AcpError> {
        let opened = self.activate("session/new", None, None);
        self.within_startup("session/new", opened).await
    }

    /// Opens a copy of a session, which stays as it is.
    pub async fn fork(&self, source: &str, meta: Option<Value>) -> Result<String, AcpError> {
        let forked = self.activate("session/fork", Some(source), meta.as_ref());
        self.within_startup("session/fork", forked).await
    }

    /// Whether the agent has this method for its sessions.
    #[must_use]
    pub fn session_can(&self, name: &str) -> bool {
        let settings = self.settings();
        let offered = &settings.initialized["agentCapabilities"]["sessionCapabilities"];
        offered.get(name).is_some_and(|value| !value.is_null())
    }

    /// Tells the agent that its session is not used any more. Whether it said
    /// that it closed it.
    pub async fn close_session(&self) -> bool {
        let closed = self.request("session/close", json!({"sessionId": self.session()}));
        let closed = talia_prims::clock::timeout(&*self.clock, CLOSE, closed).await;
        closed.is_some_and(|answer| answer.is_ok())
    }

    /// The folder the agent was started in.
    #[must_use]
    pub fn cwd(&self) -> &str {
        &self.launch.cwd
    }

    async fn activate(
        &self,
        method: &'static str,
        id: Option<&str>,
        meta: Option<&Value>,
    ) -> Result<String, AcpError> {
        // The name of a reopened session is known before the agent answers.
        let reopened = id.filter(|_| method != "session/fork");
        let mut params = Object::new();
        if let Some(id) = id {
            params.insert("sessionId".to_owned(), json!(id));
        }
        params.insert("cwd".to_owned(), json!(self.launch.cwd));
        let mcp_servers = self.mcp_servers();
        if id.is_none() {
            params.insert("mcpServers".to_owned(), json!(mcp_servers));
        }
        if !self.launch.additional_directories.is_empty() {
            let folders = json!(self.launch.additional_directories);
            params.insert("additionalDirectories".to_owned(), folders);
        }
        if let Some(meta) = meta {
            params.insert("_meta".to_owned(), meta.clone());
        }
        if id.is_some() {
            params.insert("mcpServers".to_owned(), json!(mcp_servers));
        }
        let revision = {
            let mut settings = self.settings();
            settings.session = reopened.map(str::to_owned);
            settings.config.clear();
            settings.modes.clear();
            settings.mode = None;
            settings.models = None;
            settings.revision
        };
        let answer = self.request(method, Value::Object(params)).await?;
        let session = match reopened {
            Some(id) => id.to_owned(),
            None => answer["sessionId"].as_str().unwrap_or_default().to_owned(),
        };
        let mut settings = self.settings();
        settings.session = Some(session.clone());
        settings.models = answer.get("models").filter(|it| it.is_object()).cloned();
        settings.modes = answer["modes"]["availableModes"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if settings.revision == revision {
            settings.mode = trimmed(answer["modes"].get("currentModeId")).map(str::to_owned);
            settings.read_config(&answer["configOptions"]);
        }
        Ok(session)
    }

    /// Keeps HTTP MCP servers from an agent that does not say it takes them
    /// (`acceptsHttpMcpServers`): it would refuse the whole session.
    pub fn require_advertised_http_mcp(&self) {
        self.settings().drop_unadvertised_http = true;
    }

    /// Stands `bridges` in for the servers they are named after; a command is
    /// what every agent takes. With `over_http`, an agent that says it takes
    /// HTTP servers gets them as they are (`sessionMcpServers`).
    pub fn bridge_mcp(&self, bridges: Vec<Value>, over_http: bool) {
        let mut settings = self.settings();
        settings.bridges = bridges;
        settings.mcp_over_http = over_http;
    }

    fn mcp_servers(&self) -> Vec<Value> {
        self.sorted_mcp_servers().0
    }

    /// The servers left out of the sessions because the agent takes none over
    /// HTTP.
    #[must_use]
    pub fn skipped_mcp_servers(&self) -> Vec<String> {
        let skipped = self.sorted_mcp_servers().1;
        skipped
            .iter()
            .filter_map(|server| server["name"].as_str().map(str::to_owned))
            .collect()
    }

    /// The servers a session is given, and those it is not.
    fn sorted_mcp_servers(&self) -> (Vec<Value>, Vec<Value>) {
        let settings = self.settings();
        let says_http =
            settings.initialized["agentCapabilities"]["mcpCapabilities"]["http"] == true;
        let takes_http = !settings.drop_unadvertised_http || says_http;
        let bridged = !(settings.mcp_over_http && says_http);
        let servers = self.launch.mcp_servers.iter();
        servers
            .map(|server| {
                let mut bridges = settings.bridges.iter();
                let bridge = bridges.find(|bridge| bridge["name"] == server["name"]);
                bridge.filter(|_| bridged).unwrap_or(server).clone()
            })
            .partition(|server| takes_http || server["type"] != "http")
    }

    /// The models of the session, as `session/new` listed them beside its options.
    #[must_use]
    pub fn models(&self) -> Option<Value> {
        self.settings().models.clone()
    }

    /// `session/set_model`, unless the model is the current one.
    pub async fn set_model(&self, model: &str) -> Result<(), AcpError> {
        let session = {
            let settings = self.settings();
            let current = settings.models.as_ref().map(|it| &it["currentModelId"]);
            if current.is_some_and(|current| current == model) {
                return Ok(());
            }
            settings.session.clone()
        };
        let params = json!({"sessionId": session, "modelId": model});
        self.request("session/set_model", params).await?;
        if let Some(models) = &mut self.settings().models {
            models["currentModelId"] = json!(model);
        }
        Ok(())
    }

    /// How this agent reopens a session, if it can.
    #[must_use]
    pub fn reopen_method(&self) -> Option<&'static str> {
        let settings = self.settings();
        let capabilities = &settings.initialized["agentCapabilities"];
        let resumes = capabilities["sessionCapabilities"]["resume"].is_object();
        let loads = capabilities["loadSession"] == true;
        match (resumes, loads) {
            (true, false) => Some("session/resume"),
            (true, true) if self.launch.prefer_resume => Some("session/resume"),
            (_, true) => Some("session/load"),
            (false, false) => None,
        }
    }

    fn observe(&self, params: &Object) {
        let Some(update) = object(params.get("update")) else {
            return;
        };
        let session = text(params, "sessionId");
        if let (Some("available_commands_update"), Some(session)) =
            (text(update, "sessionUpdate"), session)
        {
            let listed = update.get("availableCommands").and_then(Value::as_array);
            let names = listed
                .into_iter()
                .flatten()
                .filter_map(|command| command["name"].as_str())
                .map(|name| trim(name).to_lowercase())
                .collect();
            self.commands.send_modify(|all| {
                all.insert(session.to_owned(), names);
            });
        }
        let mut settings = self.settings();
        if settings.session.is_some() && settings.session.as_deref() != session {
            return;
        }
        match text(update, "sessionUpdate") {
            Some("config_option_update") => {
                settings.revision += 1;
                settings.read_config(&update["configOptions"]);
            }
            Some("current_mode_update") => {
                settings.revision += 1;
                settings.mode = trimmed(update.get("currentModeId")).map(str::to_owned);
                if let Some(mode) = text(update, "currentModeId") {
                    settings.mirror_mode(mode);
                }
            }
            _ => {}
        }
    }

    #[must_use]
    pub fn initialized(&self) -> Value {
        self.settings().initialized.clone()
    }

    /// Whether the open session lists the command `name`. One that was just
    /// reopened is waited for.
    pub async fn offers_command(&self, name: &str) -> bool {
        let Some(session) = self.session() else {
            return false;
        };
        let mut heard = self.commands.subscribe();
        let listed = heard.wait_for(|all| all.contains_key(&session));
        match talia_prims::clock::timeout(&*self.clock, LOADED_COMMANDS_WAIT, listed).await {
            Some(Ok(all)) => all.get(&session).is_some_and(|names| names.contains(name)),
            _ => false,
        }
    }

    #[must_use]
    pub fn session(&self) -> Option<String> {
        self.settings().session.clone()
    }

    #[must_use]
    pub fn config_options(&self) -> Vec<Value> {
        self.settings().config.clone()
    }

    #[must_use]
    pub fn mode(&self) -> Option<String> {
        self.settings().mode.clone()
    }

    /// The modes the agent offers, as it listed them when the session opened.
    #[must_use]
    pub fn session_modes(&self) -> Vec<Value> {
        self.settings().modes.clone()
    }

    /// The ids of the modes the agent offers.
    #[must_use]
    pub fn modes(&self) -> Vec<String> {
        let settings = self.settings();
        let ids = settings
            .modes
            .iter()
            .filter_map(|mode| trimmed(mode.get("id")));
        ids.map(str::to_owned).collect()
    }

    /// Sets a config option unless it has the value already.
    pub async fn set_config_option(&self, id: &str, value: &Value) -> Result<(), AcpError> {
        self.set_option(id, value, true, false).await
    }

    /// [`Self::set_config_option`] for an agent whose session does not say
    /// which value it really uses (`resendCurrentValue`).
    pub async fn resend_config_option(&self, id: &str, value: &Value) -> Result<(), AcpError> {
        self.set_option(id, value, true, true).await
    }

    /// [`Self::set_config_option`] for an agent that takes a value it does not
    /// list, or an option it has not offered yet (`allowUnlistedValue`).
    pub async fn set_unlisted_option(&self, id: &str, value: &Value) -> Result<(), AcpError> {
        self.set_option(id, value, false, false).await
    }

    async fn set_option(
        &self,
        id: &str,
        value: &Value,
        listed: bool,
        resend: bool,
    ) -> Result<(), AcpError> {
        let (session, revision) = {
            let settings = self.settings();
            let option = settings
                .config
                .iter()
                .find(|option| trimmed(option.get("id")) == Some(id));
            if let Some(option) = option {
                if !resend && option.get("currentValue") == Some(value) {
                    return Ok(());
                }
                if let (true, Some(wanted), true) =
                    (listed, value.as_str(), option["type"] == "select")
                    && !offers(option, wanted)
                {
                    let listed = choices(option);
                    let listed = listed.iter().filter_map(|choice| choice["value"].as_str());
                    let listed = listed.collect::<Vec<_>>().join(", ");
                    return Err(AcpError::request(
                        INVALID_PARAMS,
                        format!(
                            "Invalid value {} for session config option \"{id}\": expected one of {listed}",
                            talia_json::stringify(value)
                        ),
                    ));
                }
            }
            (settings.session.clone(), settings.revision)
        };
        let mut params = Object::new();
        params.insert("sessionId".to_owned(), json!(session));
        params.insert("configId".to_owned(), json!(id));
        if value.is_boolean() {
            params.insert("type".to_owned(), json!("boolean"));
        }
        params.insert("value".to_owned(), value.clone());
        let answer = self
            .request("session/set_config_option", Value::Object(params))
            .await?;
        let mut settings = self.settings();
        if settings.revision == revision {
            settings.read_config(&answer["configOptions"]);
        }
        Ok(())
    }

    /// Switches the session's mode, by whichever way the agent offers.
    pub async fn set_mode(&self, mode: &str) -> Result<(), AcpError> {
        let (session, option) = {
            let settings = self.settings();
            if settings.mode.as_deref() == Some(mode) {
                return Ok(());
            }
            let option = settings
                .config
                .iter()
                .find(|option| option["category"] == "mode" && option["type"] == "select");
            let option = option.and_then(|option| option["id"].as_str());
            let has_modes = !settings.modes.is_empty();
            let id = option
                .map(str::to_owned)
                .or((!has_modes).then(|| "mode".to_owned()));
            (settings.session.clone(), id)
        };
        if let Some(option) = option {
            return self.set_config_option(&option, &json!(mode)).await;
        }
        let params = json!({"sessionId": session, "modeId": mode});
        self.request("session/set_mode", params).await?;
        self.settings().mode = Some(mode.to_owned());
        Ok(())
    }

    /// Holds the first prompt as `startup` says. Called once, before any.
    pub(crate) fn hold_first_prompt(&self, startup: Arc<dyn Startup>) {
        let _ = self.opening.set(Opening::new(startup));
    }

    /// Sends a prompt; the answer comes when the agent is done with it. The
    /// number is for [`Runtime::waits_for`].
    ///
    /// Version 2 only acknowledges a prompt and takes one at a time: the answer
    /// is then what the agent says when it goes idle.
    pub fn prompt(
        self: &Arc<Self>,
        prompt: Vec<Value>,
    ) -> (
        i64,
        impl Future<Output = Result<Value, AcpError>> + Send + use<>,
    ) {
        self.prompt_with(prompt, None)
    }

    /// [`Self::prompt`] with a `_meta` beside it.
    pub fn prompt_with(
        self: &Arc<Self>,
        prompt: Vec<Value>,
        meta: Option<Value>,
    ) -> (
        i64,
        impl Future<Output = Result<Value, AcpError>> + Send + use<>,
    ) {
        let mut params = json!({"sessionId": self.session(), "prompt": prompt});
        if let Some(meta) = meta {
            params["_meta"] = meta;
        }
        self.prompts.send_modify(|count| *count += 1);
        let v2 = self.settings().v2;
        let (busy, idle) = match v2 {
            true => {
                let (sender, idle) = oneshot::channel();
                let mut ending = self.ending();
                let busy = ending.is_some();
                if !busy {
                    // Before the prompt is sent, so that its end is not missed.
                    *ending = Some((0, sender));
                }
                (busy, Some(idle))
            }
            false => (false, None),
        };
        let opening = self.opening.get().filter(|opening| !opening.is_done());
        let (id, answer) = match busy {
            true => (0, None),
            false => {
                let (id, unsent) = self.wire.reserve("session/prompt", params);
                let answer: Pin<Box<dyn Future<Output = Result<Value, AcpError>> + Send>> =
                    match opening {
                        Some(opening) => Box::pin(opening.send(Arc::clone(&self.clock), unsent)),
                        None => Box::pin(unsent.send()),
                    };
                (id, Some(answer))
            }
        };
        if let Some((number, _)) = self.ending().as_mut().filter(|(number, _)| *number == 0) {
            *number = id;
        }
        let runtime = Arc::clone(self);
        let answer = async move {
            let answer = match (answer, idle) {
                (None, _) => Err(AcpError::request(
                    INTERNAL_ERROR,
                    "The ACP session already has an active prompt.",
                )),
                (Some(answer), None) => answer.await,
                (Some(answer), Some(idle)) => match answer.await {
                    Ok(_) => tokio::select! {
                        biased;
                        ended = idle => ended.map_err(|_| AcpError::Ended),
                        () = runtime.gone() => Err(AcpError::Ended),
                    },
                    Err(error) => {
                        runtime.ending().take();
                        Err(error)
                    }
                },
            };
            runtime
                .prompts
                .send_modify(|count| *count = count.saturating_sub(1));
            answer
        };
        (id, answer)
    }

    /// A request that stands where a prompt would: it counts as one, so that
    /// a Stop cancels it and waits for its answer.
    pub fn prompt_by_request(
        self: &Arc<Self>,
        method: &str,
        params: Value,
    ) -> (
        i64,
        impl Future<Output = Result<Value, AcpError>> + Send + use<>,
    ) {
        self.prompts.send_modify(|count| *count += 1);
        let answer = self.request(method, params);
        let runtime = Arc::clone(self);
        let answer = async move {
            let answer = answer.await;
            runtime
                .prompts
                .send_modify(|count| *count = count.saturating_sub(1));
            answer
        };
        // No prompt of the wire has this number.
        (0, answer)
    }

    fn ending(&self) -> MutexGuard<'_, Option<(i64, oneshot::Sender<Value>)>> {
        self.ending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Who waits for the turn this update says is over, and what to tell them.
    fn idle(&self, params: &Object) -> Option<(oneshot::Sender<Value>, Value)> {
        let update = object(params.get("update"))?;
        let ours = self.settings().session.as_deref() == text(params, "sessionId");
        let idle = text(update, "sessionUpdate") == Some("state_update")
            && text(update, "state") == Some("idle");
        if !ours || !idle {
            return None;
        }
        let (_, sender) = self.ending().take()?;
        let mut answer = Object::new();
        let reason = text(update, "stopReason").unwrap_or("end_turn");
        answer.insert("stopReason".to_owned(), json!(reason));
        for key in ["usage", "error", "_meta"] {
            if let Some(value) = update.get(key) {
                answer.insert(key.to_owned(), value.clone());
            }
        }
        Some((sender, Value::Object(answer)))
    }

    /// Whether the agent still has to answer this prompt.
    #[must_use]
    pub fn waits_for(&self, prompt: i64) -> bool {
        self.wire.waits_for(prompt)
            || self
                .ending()
                .as_ref()
                .is_some_and(|(number, _)| *number == prompt)
    }

    /// Whether the agent has a prompt it has not answered.
    #[must_use]
    pub fn is_prompting(&self) -> bool {
        *self.prompts.borrow() > 0
    }

    /// Returns once the agent works on no prompt.
    pub async fn answered(&self) {
        let mut prompts = self.prompts.subscribe();
        let _ = prompts.wait_for(|count| *count == 0).await;
    }

    /// Asks the agent to stop its prompt and waits until it did. An agent that
    /// does not is stopped itself.
    pub async fn cancel(&self) -> Result<(), AcpError> {
        // What waits for its turn to be written is dropped as well.
        if let Some(opening) = self.opening.get() {
            opening.stop();
        }
        let session = self.session();
        self.wire
            .notify("session/cancel", json!({"sessionId": session}));
        let mut prompts = self.prompts.subscribe();
        let done = prompts.wait_for(|count| *count == 0);
        if talia_prims::clock::timeout(&*self.clock, CANCEL, done)
            .await
            .is_some()
        {
            return Ok(());
        }
        self.kill();
        Err(AcpError::Transport {
            method: "session/cancel".to_owned(),
            detail: "The ACP agent did not finish cancellation. Its process was stopped".to_owned(),
        })
    }

    /// A request by its name and in the words of version 1, whichever the
    /// agent speaks.
    pub fn request(
        &self,
        method: &str,
        params: Value,
    ) -> impl Future<Output = Result<Value, AcpError>> + Send + use<> {
        let v2 = self.settings().v2;
        let (sent, params) = match v2 {
            true => v2::request(method, params),
            false => (method, params),
        };
        let answer = self.wire.request(sent, params);
        let method = method.to_owned();
        async move {
            let answer = answer.await?;
            Ok(if v2 {
                v2::answer(&method, answer)
            } else {
                answer
            })
        }
    }

    pub fn respond(&self, id: Value, answer: Result<Value, AcpError>) {
        self.wire.respond(id, answer);
    }

    pub fn kill(&self) {
        self.wire.kill();
    }

    /// Ends an agent that keeps what it was told when it is asked to end:
    /// `SIGTERM`, and after `grace` what is left of it is killed
    /// (`forceKillAfter`).
    pub async fn terminate(&self, grace: Duration) {
        self.wire.terminate();
        let _ = talia_prims::clock::timeout(&*self.clock, grace, self.wire.gone()).await;
        self.wire.kill();
    }

    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.wire.is_closed()
    }

    pub async fn gone(&self) {
        self.wire.gone().await;
    }

    /// [`Runtime::gone`] for a task that must not keep the agent running.
    pub fn until_gone(&self) -> impl Future<Output = ()> + Send + 'static + use<> {
        self.wire.until_gone()
    }
}

/// A start or a session that is given up half way takes its agent with it:
/// the task that reads from it would keep it running.
impl Drop for Runtime {
    fn drop(&mut self) {
        self.wire.kill();
    }
}

impl Settings {
    fn read_config(&mut self, options: &Value) {
        if let Some(options) = options.as_array() {
            self.config.clone_from(options);
        }
        if let Some(mode) = mode_of_config(options) {
            self.mode = Some(mode);
        }
    }

    /// A change of mode alone would leave the agent's mode option at the old
    /// one.
    fn mirror_mode(&mut self, mode: &str) {
        let stale = self.config.iter_mut().filter(|option| {
            option["category"] == "mode"
                && option["type"] == "select"
                && option["currentValue"] != mode
                && (!mode.is_empty() || offers(option, ""))
        });
        for option in stale {
            option["currentValue"] = json!(mode);
        }
    }
}
