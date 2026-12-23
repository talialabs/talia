//! An instance in the provider list (`checkAcpRegistryProvider`): what a test
//! session of its agent said, which is asked again after a quarter of an hour
//! (`probeAcpRegistryConfiguration`, and the cache in `driver.ts`).

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use regex::Regex;
use serde_json::{Value, json};
use talia_acp::error::{AUTH_REQUIRED, AcpError, METHOD_NOT_FOUND};
use talia_acp::js::Object;
use talia_acp::runtime::{Launch, Listener, Runtime, choices, model_option};
use talia_acp::wire::Later;
use talia_claude_cli::{Command, Spawner};
use talia_kernel::ProviderStatus;
use talia_prims::{Clock, clock};
use tokio::sync::watch;

use crate::accounts::Record;
use crate::agents::Shared;
use crate::configuration::{self, auth_methods};
use crate::devin;
use crate::launch;
use crate::live::{self, Live};
use crate::settings::{Instance, Source};
use crate::snapshot::{self, ASKING, Failure, Inspection, Probe, State};
use crate::url_auth::UrlAuth;

/// How long the agent has to say what it offers.
const PROBE: Duration = Duration::from_secs(60);
/// How long an agent that lists no models or commands yet has to do so.
const ADVERTISEMENT: Duration = Duration::from_secs(5);
const DELETE: Duration = Duration::from_secs(5);
/// How long an answer stands.
const FRESH_MS: i64 = 15 * 60_000;
/// How soon an agent that listed at most one model is asked again: an agent
/// that is still loading its catalog says more later.
const PROVISIONAL_MS: i64 = 30_000;
const PROVISIONAL_MAX_MS: i64 = 5 * 60_000;
const TOO_SLOW: &str = "The ACP agent did not create a test session within 60 seconds. Agent startup may be slow; this check retries on the next provider refresh.";

/// What earlier checks of an instance and its running sessions found.
#[derive(Default)]
pub struct Cache {
    found: Option<(Probe, i64)>,
    /// Counts what made earlier answers worthless, so that a check which began
    /// before is not kept (`enrichmentCache.generation`).
    generation: u64,
    provisional: u32,
    /// What the last open session said, which counts over the test.
    live: Option<Live>,
    commands: Option<(Vec<Value>, Vec<Value>)>,
    /// The models last shown with `live` in them, whose own options are kept.
    shown: Vec<Value>,
    /// What the last look at a registry agent found.
    looked: Option<Inspection>,
    /// The agent is another than the one that was last asked.
    runtime_changed: bool,
    /// A person signed in here, and nothing has said otherwise since.
    signed_in: bool,
    /// Where that is kept, and whose credentials the agent uses.
    record: Option<Record>,
}

impl Cache {
    pub(crate) fn of(record: Record) -> Self {
        Self {
            signed_in: record.confirmed(),
            record: Some(record),
            ..Self::default()
        }
    }

    pub(crate) fn agent_key(&self) -> Option<&str> {
        self.record.as_ref().map(|record| record.agent_key.as_str())
    }

    /// What was found before says nothing of the account now.
    pub(crate) fn account_changed(&mut self, signed_in: bool) {
        self.generation += 1;
        self.signed_in = signed_in;
        self.found = None;
        if !signed_in {
            // Also of an instance whose credentials another one gave up.
            if let Some(record) = &self.record {
                record.keep(false);
            }
            self.live = None;
            self.commands = None;
            self.shown = Vec::new();
        }
    }

    /// What was found says nothing of an agent that was set up anew.
    pub(crate) fn forget(&mut self) {
        self.generation += 1;
        self.found = None;
        self.live = None;
        self.shown = Vec::new();
    }

    /// Whether this is news.
    pub fn heard_session(&mut self, live: Live) -> bool {
        let news = self.live.as_ref() != Some(&live);
        self.live = Some(live);
        news
    }

    pub fn heard_commands(&mut self, commands: (Vec<Value>, Vec<Value>)) -> bool {
        let news = self.commands.as_ref() != Some(&commands);
        self.commands = Some(commands);
        news
    }

    /// Takes a test session's answer.
    fn keep(&mut self, probe: &Probe, now: i64) {
        let provisional = probe.configuration.models.len() <= 1;
        self.provisional = match provisional {
            true => self.provisional.saturating_add(1),
            false => 0,
        };
        let age = match provisional {
            true => {
                let doublings = (self.provisional - 1).min(10);
                (PROVISIONAL_MS << doublings).min(PROVISIONAL_MAX_MS)
            }
            false => FRESH_MS,
        };
        // A new test is newer than what sessions said before it, and the
        // sessions of another version said nothing of this one.
        let changed = std::mem::take(&mut self.runtime_changed);
        if changed || self.found.is_some() {
            self.live = None;
            self.commands = None;
            self.shown.clear();
        }
        self.found = Some((probe.clone(), now + age));
    }
}

pub struct Status {
    /// Where a sign-in of this instance is kept.
    pub record: Record,
    pub id: String,
    pub instance: Arc<Instance>,
    /// Where the test session is opened: the server's own folder.
    pub cwd: PathBuf,
    pub spawner: Arc<dyn Spawner>,
    pub clock: Arc<dyn Clock>,
    pub cache: Arc<Mutex<Cache>>,
    /// Where a registry agent comes from.
    pub agents: Arc<Shared>,
}

/// What the agent said on its own, beside its answers.
#[derive(Default)]
struct Heard {
    commands: Option<(Vec<Value>, Vec<Value>)>,
    config: Option<Vec<Value>>,
    mode: Option<String>,
    /// Whether it listed commands, and a catalog of models.
    listed: (bool, bool),
}

struct Look {
    heard: Mutex<Heard>,
    listed: watch::Sender<(bool, bool)>,
    /// Where a page the agent asks a person to open waits for them.
    asks: Arc<UrlAuth>,
    instance: String,
    clock: Arc<dyn Clock>,
}

/// Whether these options or models are a catalog, not a placeholder
/// (`acpRegistryAdvertisesModelCatalog`).
fn has_catalog(config: &[Value], models: &Value) -> bool {
    let options = model_option(config).is_some_and(|option| choices(option).len() > 1);
    options
        || models["availableModels"]
            .as_array()
            .is_some_and(|it| it.len() > 1)
}

impl Look {
    fn heard(&self) -> std::sync::MutexGuard<'_, Heard> {
        self.heard.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Listener for Look {
    fn update(&self, _runtime: &Arc<Runtime>, params: Object) -> Option<Later> {
        let update = params.get("update").unwrap_or(&Value::Null);
        let mut heard = self.heard();
        match update["sessionUpdate"].as_str() {
            Some("available_commands_update") => {
                let list = update["availableCommands"].as_array();
                let list = list.map_or(&[][..], Vec::as_slice);
                heard.commands = Some(configuration::commands(list));
                heard.listed.0 = true;
            }
            Some("config_option_update") => {
                let config = configuration::options(update).to_vec();
                heard.listed.1 |= has_catalog(&config, &Value::Null);
                heard.config = Some(config);
            }
            Some("current_mode_update") => {
                heard.mode = update["currentModeId"].as_str().map(str::to_owned);
            }
            _ => return None,
        }
        let listed = heard.listed;
        drop(heard);
        self.listed.send_replace(listed);
        None
    }

    /// Nothing is granted to a test session.
    fn request(&self, runtime: &Arc<Runtime>, id: Value, method: &str, params: Object) {
        if method == "elicitation/create" {
            let (instance, clock) = (&self.instance, &*self.clock);
            self.asks.answer(instance, clock, runtime, id, &params);
            return;
        }
        let error = AcpError::request(METHOD_NOT_FOUND, format!("Method not found: {method}"));
        runtime.respond(id, Err(error));
    }

    fn closed(&self, _runtime: &Arc<Runtime>, _error: &AcpError) {}
}

/// `acpRegistryProbeFailure`
fn failure(error: &AcpError, methods: Vec<Value>) -> Failure {
    let detail = match error {
        AcpError::Transport { detail, .. } if !detail.is_empty() => detail.clone(),
        AcpError::Spawn { detail, .. } => detail.clone(),
        other => other.to_string(),
    };
    let speaks_of_sign_in =
        Regex::new(r"(?i)\b(?:authenticat(?:e|ed|es|ing|ion)|credentials?|log(?:[\s-]+)?in)\b")
            .is_ok_and(|pattern| pattern.is_match(&detail));
    let unauthenticated = matches!(
        error,
        AcpError::Request {
            code: AUTH_REQUIRED,
            ..
        }
    ) || speaks_of_sign_in;
    let message = match unauthenticated {
        true => "The ACP agent could not complete authentication.",
        false => "The ACP agent could not create a test session.",
    };
    Failure {
        unauthenticated,
        message: message.to_owned(),
        auth_methods: methods,
    }
}

impl Status {
    fn built(
        &self,
        inspection: &Inspection,
        probe: Option<&Probe>,
        failure: Option<&Failure>,
        message: Option<&str>,
    ) -> Value {
        let agent = match &self.instance.source {
            Source::Registry(agent) => Some(agent.as_str()),
            Source::Local => None,
        };
        let mut shown = snapshot::build(&State {
            enabled: self.instance.enabled,
            instance: &self.id,
            agent,
            custom_models: &self.instance.custom_models,
            auth_method: &self.instance.auth_method_id,
            inspection,
            probe,
            failure,
            message,
        });
        if self.instance.enabled && inspection.is_ready() {
            self.lay_over(&mut shown);
        }
        if devin::is_started(&self.instance) {
            shown["supportedRuntimeModes"] = json!(devin::MODES);
        }
        self.show_sign_in(&mut shown);
        self.show_page(&mut shown);
        shown
    }

    /// The page a person is asked to open, while one is waited for
    /// (`applyAcpRegistryUrlAuthAction`).
    fn show_page(&self, shown: &mut Value) {
        let action = self.agents.url_auth.action(&self.id);
        if let Some(auth) = shown["auth"].as_object_mut() {
            match action {
                Some(action) => {
                    auth.insert("action".to_owned(), action);
                }
                None => {
                    auth.shift_remove("action");
                }
            }
        }
    }

    /// An agent says nothing of being signed in, so what a person did here does
    /// (`withLiveRuntimeState`).
    fn show_sign_in(&self, shown: &mut Value) {
        let mut cache = self.cache();
        match shown["auth"]["status"].as_str() {
            Some("unauthenticated") if cache.signed_in => {
                cache.signed_in = false;
                self.record.keep(false);
            }
            Some("unknown") if cache.signed_in && shown["installed"] == true => {
                shown["auth"]["status"] = json!("authenticated");
            }
            _ => {}
        }
    }

    /// Adds what running sessions said to an entry.
    fn lay_over(&self, shown: &mut Value) {
        let mut cache = self.cache();
        if let Some(live) = cache.live.clone() {
            let listed = shown["models"].as_array().map_or(&[][..], Vec::as_slice);
            let custom = &self.instance.custom_models;
            let models = live::apply(listed, &live, custom, &cache.shown);
            cache.shown.clone_from(&models);
            shown["models"] = Value::Array(models);
            shown["status"] = json!("ready");
            if let Some(entry) = shown.as_object_mut() {
                entry.shift_remove("message");
            }
        }
        if let Some((slash_commands, skills)) = &cache.commands {
            shown["slashCommands"] = json!(slash_commands);
            shown["skills"] = json!(skills);
        }
    }

    fn cache(&self) -> std::sync::MutexGuard<'_, Cache> {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn inspect(&self) -> Inspection {
        let agent = Shared::registry_id(&self.instance);
        let (Some(id), Some(agents)) = (agent, self.agents.agents()) else {
            let instance = Arc::clone(&self.instance);
            let looked = tokio::task::spawn_blocking(move || launch::inspect(&instance));
            return looked.await.unwrap_or(Inspection::Missing);
        };
        agents.catalog().renew().await;
        let looked = agents.inspect(&self.instance, id).await;
        let mut cache = self.cache();
        // What an agent started another way said no longer counts.
        if cache
            .looked
            .as_ref()
            .is_some_and(|before| *before != looked)
        {
            cache.found = None;
            cache.runtime_changed = true;
        }
        cache.looked = Some(looked.clone());
        looked
    }

    /// How the test session's agent is started, installing it first.
    async fn command(&self) -> Result<Command, Failure> {
        // Keeps a version manager from fetching tools for a mere check.
        let extra = vec![("MISE_OFFLINE".to_owned(), "1".to_owned())];
        let started = launch::start(&self.agents, &self.instance, &self.cwd, extra).await;
        started.map_err(|detail| {
            if Shared::registry_id(&self.instance).is_some() {
                return Failure {
                    unauthenticated: false,
                    message: detail,
                    auth_methods: Vec::new(),
                };
            }
            let error = AcpError::Spawn {
                command: self.instance.command_path.clone(),
                detail,
            };
            failure(&error, Vec::new())
        })
    }

    /// Starts the agent, opens one session, reads what it offers and ends it.
    async fn probe(&self, command: Command) -> Result<Probe, Failure> {
        let spawn = (command.program.clone(), command.args.clone());
        let method = &self.instance.auth_method_id;
        let launch = Launch {
            command,
            client_info: json!({"name": "t3-code-provider-test", "version": "0.0.0"}),
            client_capabilities: json!({
                "auth": {"terminal": false},
                "elicitation": {"url": {}},
                "fs": {"readTextFile": false, "writeTextFile": false},
                "terminal": false,
            }),
            auth_method: (!method.is_empty()).then(|| method.clone()),
            authenticate_eagerly: false,
            prefer_resume: false,
            cwd: self.cwd.display().to_string(),
            mcp_servers: Vec::new(),
            additional_directories: Vec::new(),
        };
        let ear = Arc::new(Look {
            heard: Mutex::default(),
            listed: watch::Sender::new((false, false)),
            asks: Arc::clone(&self.agents.url_auth),
            instance: self.id.clone(),
            clock: Arc::clone(&self.clock),
        });
        let listener = Arc::clone(&ear) as Arc<dyn Listener>;
        let runtime = Runtime::start(&*self.spawner, launch, Arc::clone(&self.clock), listener)
            .await
            .map_err(|error| failure(&error, Vec::new()))?;
        let looked = self.look_at(&runtime, &ear, (&spawn.0, &spawn.1)).await;
        runtime.kill();
        looked
    }

    async fn look_at(
        &self,
        runtime: &Arc<Runtime>,
        ear: &Look,
        spawn: (&str, &[String]),
    ) -> Result<Probe, Failure> {
        let initialized = runtime.initialized();
        let offered = initialized["authMethods"].as_array();
        let methods = auth_methods(offered.map_or(&[][..], Vec::as_slice), Some(spawn));
        // Asked for directly: signing in on the agent's demand could open a
        // browser, and a test must not.
        let params = json!({"cwd": self.cwd.display().to_string(), "mcpServers": []});
        let answer = runtime
            .request("session/new", params)
            .await
            .map_err(|error| failure(&error, methods.clone()))?;

        let models = &answer["models"];
        let initial = has_catalog(configuration::options(&answer), models);
        let advertised = |wanted: fn(&(bool, bool)) -> bool| {
            let mut listed = ear.listed.subscribe();
            async move {
                let done = listed.wait_for(wanted);
                clock::timeout(&*self.clock, ADVERTISEMENT, done)
                    .await
                    .is_some()
            }
        };
        let commands = advertised(|listed| listed.0);
        let catalog = async {
            if !initial {
                advertised(|listed| listed.1).await;
            }
        };
        tokio::join!(commands, catalog);

        let session = answer["sessionId"].clone();
        let capabilities = &initialized["agentCapabilities"];
        let can = |name: &str| !capabilities["sessionCapabilities"][name].is_null();
        if can("delete") {
            // Agents that keep their sessions would otherwise gather empty ones.
            let deleted = runtime.request("session/delete", json!({"sessionId": session}));
            let _ = clock::timeout(&*self.clock, DELETE, deleted).await;
        }

        let heard = ear.heard();
        let config = heard
            .config
            .clone()
            .unwrap_or_else(|| configuration::options(&answer).to_vec());
        let mut modes = configuration::modes(&answer);
        if let (Some(modes), Some(current)) = (&mut modes, &heard.mode) {
            modes.current.clone_from(current);
        }
        let models = Some(models).filter(|models| models.is_object());
        let (slash_commands, skills) = heard.commands.clone().unwrap_or_default();
        let version = initialized["agentInfo"]["version"].as_str().unwrap_or("");
        let version = configuration::bounded(version, 128);
        Ok(Probe {
            configuration: configuration::configuration(&config, modes.as_ref(), models),
            slash_commands,
            skills,
            agent_version: (!version.is_empty()).then_some(version),
            audio: capabilities["promptCapabilities"]["audio"] == true,
            can_list: can("list"),
            can_load: capabilities["loadSession"] == true,
            can_resume: can("resume"),
            can_delete: can("delete"),
            can_logout: !capabilities["auth"]["logout"].is_null(),
            configurable_providers: !capabilities["providers"].is_null(),
            can_sign_in: !methods.is_empty(),
        })
    }

    /// The cached answer, if it still stands.
    fn fresh(&self, now: i64) -> Option<Probe> {
        let cache = self.cache();
        let (probe, expires) = cache.found.as_ref()?;
        (now < *expires).then(|| probe.clone())
    }

    /// Keeps the answer of a check that began at `generation`, unless what it
    /// asked about has changed since.
    fn keep(&self, probe: &Probe, now: i64, generation: u64) {
        let mut cache = self.cache();
        if cache.generation == generation {
            cache.keep(probe, now);
        }
    }
}

#[async_trait]
impl ProviderStatus for Status {
    fn restate(&self, shown: &mut Value) {
        self.show_page(shown);
    }

    /// The program is looked for, which is quick; the agent is not asked.
    fn pending(&self, now: i64) -> Value {
        let inspection = match self.cache().looked.clone() {
            Some(looked) => looked,
            None => launch::inspect(&self.instance),
        };
        let known = self.fresh(now);
        let asking = known.is_none().then_some(ASKING);
        self.built(&inspection, known.as_ref(), None, asking)
    }

    async fn check(&self, now: i64) -> Value {
        if !self.instance.enabled {
            return self.pending(now);
        }
        let inspection = self.inspect().await;
        if !inspection.is_ready() {
            return self.built(&inspection, None, None, None);
        }
        if let Some(known) = self.fresh(now) {
            return self.built(&inspection, Some(&known), None, None);
        }
        let generation = self.cache().generation;
        // An install takes as long as it takes; only the session is timed.
        let probed = match self.command().await {
            Err(failed) => Err(failed),
            Ok(command) => clock::timeout(&*self.clock, PROBE, self.probe(command))
                .await
                .unwrap_or_else(|| {
                    Err(Failure {
                        unauthenticated: false,
                        message: TOO_SLOW.to_owned(),
                        auth_methods: Vec::new(),
                    })
                }),
        };
        match probed {
            Ok(probe) => {
                self.keep(&probe, now, generation);
                self.built(&inspection, Some(&probe), None, None)
            }
            Err(failed) => {
                tracing::warn!(instance = %self.id, message = %failed.message, "the ACP agent failed its check");
                self.built(&inspection, None, Some(&failed), None)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use talia_acp::testing::{Agent, Reply, soon};
    use talia_prims::ManualClock;

    use super::*;

    #[test]
    fn a_new_version_drops_what_sessions_of_the_old_one_said() {
        let mut cache = Cache::default();
        cache.keep(&Probe::default(), 0);
        cache.heard_session(Live::default());
        cache.heard_commands((vec![Value::Null], Vec::new()));
        // What `inspect` does when the version it finds is another.
        cache.found = None;
        cache.runtime_changed = true;
        cache.keep(&Probe::default(), 1);
        assert!(cache.live.is_none() && cache.commands.is_none());
    }

    /// Save, a sign-in or a sign-out while the agent is being asked.
    #[tokio::test]
    async fn a_check_that_began_before_a_change_is_not_kept() {
        let folder = tempfile::tempdir().unwrap();
        // Any program that is there: the scripted agent answers in its place.
        let program = std::env::current_exe().unwrap();
        let entry = json!({"config": {"source": "local", "commandPath": program}});
        let instance = Instance::read(&entry, &Default::default(), folder.path()).unwrap();
        let agent = Agent::new(|method, _| match method {
            "initialize" => Reply::Result(json!({"protocolVersion": 1})),
            "session/new" => Reply::Later,
            _ => Reply::Result(json!({})),
        });
        let status = Arc::new(Status {
            record: Record::new(folder.path(), "mine", &instance),
            agents: Shared::absent(),
            id: "mine".to_owned(),
            instance: Arc::new(instance),
            cwd: folder.path().to_owned(),
            spawner: Arc::new(agent.clone()),
            clock: Arc::new(ManualClock::at(1_000)),
            cache: Arc::default(),
        });
        let changes: [Option<fn(&mut Cache)>; 4] = [
            Some(Cache::forget),
            Some(|cache| cache.account_changed(true)),
            Some(|cache| cache.account_changed(false)),
            None,
        ];
        for (at, change) in changes.into_iter().enumerate() {
            let own = Arc::clone(&status);
            let checked = tokio::spawn(async move { own.check(1_000).await });
            let opening = agent.heard("session/new").await;
            if let Some(change) = change {
                change(&mut status.cache());
            }
            let models = json!([{"modelId": "a", "name": "A"}, {"modelId": "b", "name": "B"}]);
            let models = json!({"currentModelId": "a", "availableModels": models});
            agent.reply(&opening, json!({"sessionId": "test", "models": models}));
            let commands =
                json!({"sessionUpdate": "available_commands_update", "availableCommands": []});
            agent.update(at, "test", commands);
            soon("the check", checked).await.unwrap();
            assert_eq!(status.fresh(1_000).is_some(), change.is_none(), "{at}");
        }
        assert_eq!(agent.processes(), 4);
    }

    #[test]
    fn only_devin_says_which_modes_it_has() {
        let folder = tempfile::tempdir().unwrap();
        let modes = |config: Value| {
            let entry = json!({ "config": config });
            let instance = Instance::read(&entry, &Default::default(), folder.path()).unwrap();
            let status = Status {
                record: Record::new(folder.path(), "mine", &instance),
                agents: Shared::absent(),
                id: "mine".to_owned(),
                instance: Arc::new(instance),
                cwd: folder.path().to_owned(),
                spawner: Arc::new(Agent::new(|_, _| Reply::Later)),
                clock: Arc::new(ManualClock::at(1_000)),
                cache: Arc::default(),
            };
            status.pending(1_000)["supportedRuntimeModes"].clone()
        };
        let both = json!(["approval-required", "full-access"]);
        assert_eq!(modes(json!({"agentId": "devin"})), both);
        assert_eq!(
            modes(json!({"source": "local", "commandPath": "devin"})),
            both
        );
        assert_eq!(modes(json!({"agentId": "goose"})), Value::Null);
    }

    #[test]
    fn the_first_test_keeps_what_a_session_already_said() {
        let mut cache = Cache::default();
        cache.heard_session(Live::default());
        cache.keep(&Probe::default(), 0);
        assert!(cache.live.is_some());
    }
}
