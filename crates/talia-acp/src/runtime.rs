//! One agent process and the native session it works on: the parts of
//! `AcpSessionRuntime.ts` that an agent speaking the first version needs.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use talia_claude_cli::{Command, Spawner};
use talia_prims::Clock;
use talia_prims::js::{trim, utf16_len};
use tokio::sync::watch;

use crate::error::{AUTH_REQUIRED, AcpError, INVALID_PARAMS};
use crate::js::{Object, object, text, trimmed};
use crate::update::mode_of_config;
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
    /// The process is gone.
    fn closed(&self, runtime: &Arc<Runtime>, error: &AcpError);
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
    /// Counts updates of the agent, so that an answer does not undo one.
    revision: u64,
}

pub struct Runtime {
    wire: Wire,
    launch: Launch,
    settings: Mutex<Settings>,
    clock: Arc<dyn Clock>,
    /// How many prompts the agent works on.
    prompts: watch::Sender<usize>,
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
        let (Some(runtime), "session/update", Value::Object(params)) =
            (self.runtime(), method, params)
        else {
            return None;
        };
        runtime.observe(&params);
        self.listener.update(&runtime, params)
    }

    fn request(&self, id: Value, method: &str, params: Value) {
        let Some(runtime) = self.runtime() else {
            return;
        };
        match params {
            Value::Object(params) => self.listener.request(&runtime, id, method, params),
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

impl Runtime {
    fn settings(&self) -> MutexGuard<'_, Settings> {
        self.settings.lock().unwrap_or_else(PoisonError::into_inner)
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
            listener,
        });
        let peer = Arc::clone(&ears);
        let heard_by = Arc::clone(&clock);
        let wire = wire::start(spawner, &launch.command, heard_by, move |_| peer)?;
        let runtime = Arc::new(Self {
            wire,
            launch,
            settings: Mutex::default(),
            clock,
            prompts: watch::Sender::new(0),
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
        // Both versions' names for the same things, so that either agent reads it.
        let params = json!({
            "protocolVersion": 2,
            "info": client_info,
            "capabilities": client_capabilities,
            "clientCapabilities": client_capabilities,
            "clientInfo": client_info,
        });
        let answer = self.wire.request("initialize", params).await?;
        self.settings().initialized = answer;
        if self.launch.authenticate_eagerly {
            self.authenticate().await?;
        }
        Ok(())
    }

    /// The configured way to sign in, or else the first one the agent can do
    /// by itself (`selectAcpAgentAuthMethod`).
    fn auth_method(&self) -> Option<String> {
        if self.launch.auth_method.is_some() {
            return self.launch.auth_method.clone();
        }
        let settings = self.settings();
        let offered = settings.initialized["authMethods"].as_array()?;
        let own = offered
            .iter()
            .find(|method| matches!(method["type"].as_str(), None | Some("agent")))?;
        own["id"].as_str().map(str::to_owned)
    }

    async fn authenticate(&self) -> Result<(), AcpError> {
        if let Some(method) = self.auth_method() {
            let params = json!({"methodId": method});
            self.wire.request("authenticate", params).await?;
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

    /// Tells the agent that its session is not used any more.
    pub async fn close_session(&self) {
        let closed = self
            .wire
            .request("session/close", json!({"sessionId": self.session()}));
        let _ = talia_prims::clock::timeout(&*self.clock, CLOSE, closed).await;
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
        let answer = self.wire.request(method, Value::Object(params)).await?;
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

    fn mcp_servers(&self) -> Vec<Value> {
        let settings = self.settings();
        let takes_http = !settings.drop_unadvertised_http
            || settings.initialized["agentCapabilities"]["mcpCapabilities"]["http"] == true;
        let servers = self.launch.mcp_servers.iter();
        servers
            .filter(|server| takes_http || server["type"] != "http")
            .cloned()
            .collect()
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
        self.wire.request("session/set_model", params).await?;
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
        let mut settings = self.settings();
        let session = text(params, "sessionId");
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
        let (session, revision) = {
            let settings = self.settings();
            let option = settings
                .config
                .iter()
                .find(|option| trimmed(option.get("id")) == Some(id));
            if let Some(option) = option {
                if option.get("currentValue") == Some(value) {
                    return Ok(());
                }
                if let (Some(wanted), true) = (value.as_str(), option["type"] == "select")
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
            .wire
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
        self.wire.request("session/set_mode", params).await?;
        self.settings().mode = Some(mode.to_owned());
        Ok(())
    }

    /// Sends a prompt; the answer comes when the agent is done with it.
    /// Sends a prompt. The number is for [`Runtime::waits_for`].
    pub fn prompt(
        self: &Arc<Self>,
        prompt: Vec<Value>,
    ) -> (
        i64,
        impl Future<Output = Result<Value, AcpError>> + Send + use<>,
    ) {
        let params = json!({"sessionId": self.session(), "prompt": prompt});
        self.prompts.send_modify(|count| *count += 1);
        let (id, answer) = self.wire.numbered("session/prompt", params);
        let runtime = Arc::clone(self);
        let answer = async move {
            let answer = answer.await;
            runtime
                .prompts
                .send_modify(|count| *count = count.saturating_sub(1));
            answer
        };
        (id, answer)
    }

    /// Whether the agent still has to answer this prompt.
    #[must_use]
    pub fn waits_for(&self, prompt: i64) -> bool {
        self.wire.waits_for(prompt)
    }

    /// Whether the agent has a prompt it has not answered.
    #[must_use]
    pub fn is_prompting(&self) -> bool {
        *self.prompts.borrow() > 0
    }

    /// Asks the agent to stop its prompt and waits until it did. An agent that
    /// does not is stopped itself.
    pub async fn cancel(&self) -> Result<(), AcpError> {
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

    pub fn request(
        &self,
        method: &str,
        params: Value,
    ) -> impl Future<Output = Result<Value, AcpError>> + Send + use<> {
        self.wire.request(method, params)
    }

    pub fn respond(&self, id: Value, answer: Result<Value, AcpError>) {
        self.wire.respond(id, answer);
    }

    pub fn kill(&self) {
        self.wire.kill();
    }

    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.wire.is_closed()
    }

    pub async fn gone(&self) {
        self.wire.gone().await;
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
