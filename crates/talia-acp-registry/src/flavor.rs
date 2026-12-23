//! An agent a person added, as an ACP agent (`makeAcpRegistryAdapter`).

use std::ffi::OsStr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_acp::error::{AcpError, INVALID_PARAMS};
use talia_acp::flavor::{Consent, Flavor, Form, Rewrite, SessionNotice, Start, SubagentReport};
use talia_acp::js::Object;
use talia_acp::model::ToolCall;
use talia_acp::runtime::{Runtime, model_option, offers};
use talia_acp::terminals::Options;
use talia_app::Want;
use talia_claude_cli::Command;
use talia_kernel::ProviderSnapshots;
use talia_model::*;
use talia_prims::Clock;
use talia_provider::{OpenSession, RuntimePolicy};

use crate::agents::Shared;
use crate::claude;
use crate::configuration;
use crate::copilot;
use crate::devin;
use crate::failures;
use crate::forms;
use crate::launch::{self, client_capabilities, client_info};
use crate::live;
use crate::settings::Instance;
use crate::snapshot::custom_slugs;
use crate::spawner::RUN_TEMP;
use crate::status::Cache;
use crate::url_auth::Page;

pub const DRIVER: &str = "acpRegistry";

/// `AcpProviderCapabilities`
pub fn capabilities() -> &'static ProviderCapabilities {
    static CAPABILITIES: OnceLock<ProviderCapabilities> = OnceLock::new();
    CAPABILITIES.get_or_init(|| {
        serde_json::from_str(include_str!("../data/capabilities.json"))
            .expect("the embedded capabilities are generated and tested")
    })
}

pub struct Registry {
    pub id: ProviderInstanceId,
    pub instance: Arc<Instance>,
    /// Shared with the instance's entry in the provider list.
    pub cache: Arc<Mutex<Cache>>,
    pub snapshots: Want<dyn ProviderSnapshots>,
    /// Where a registry agent comes from.
    pub agents: Arc<Shared>,
    pub clock: Arc<dyn Clock>,
    /// The agent of the open session calls itself Hermes, which may run
    /// through a wrapper.
    pub hermes: AtomicBool,
    /// What was started is Devin.
    pub devin: AtomicBool,
}

/// What the user is told when the agent does not take a model
/// (`AcpModelSelectionError`).
fn refused(model: &str) -> AcpError {
    let message = format!(
        "The agent did not accept the model \"{model}\". Choose another model for this provider, then retry."
    );
    AcpError::request(INVALID_PARAMS, message)
}

impl Registry {
    fn cache(&self) -> std::sync::MutexGuard<'_, Cache> {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Also behind a name of its own.
    async fn starts_devin(&self, command: &Command) -> bool {
        let program = command.program.clone();
        let link = tokio::task::spawn_blocking(move || devin::is_link(Path::new(&program)));
        devin::is_started(&self.instance)
            || devin::is_command(&command.program, &command.args)
            || link.await.unwrap_or(true)
    }

    fn is_devin(&self) -> bool {
        self.devin.load(Ordering::Relaxed)
    }

    /// Has the list built again, with what was just heard.
    fn publish(&self) {
        if let Some(snapshots) = self.snapshots.get().cloned() {
            let id = self.id.clone();
            tokio::spawn(async move { snapshots.refresh(&id).await });
        }
    }
}

#[async_trait]
impl Flavor for Registry {
    fn open_url(&self, params: &Object) -> Option<Consent> {
        let page = Page::of_thread(params)?;
        let asked = self
            .agents
            .url_auth
            .ask(self.id.as_str(), page, &*self.clock);
        Some(Box::pin(asked))
    }

    fn driver(&self) -> &'static str {
        DRIVER
    }

    /// Upstream names the driver where it has no name of the agent's own.
    fn harness(&self) -> &'static str {
        DRIVER
    }

    fn capabilities(&self) -> ProviderCapabilities {
        let mut all = capabilities().clone();
        // Cancelling a Copilot prompt also kills the background agents it started.
        if self.instance.is_copilot() {
            all.turns.supports_steering_by_interrupt_restart = false;
        }
        all
    }

    fn subagent(&self, call: &ToolCall) -> Option<SubagentReport> {
        if self.is_devin() {
            return devin::subagent(call);
        }
        if self.instance.is_claude() {
            return claude::subagent(call);
        }
        self.instance
            .is_copilot()
            .then(|| copilot::subagent(call))?
    }

    fn normalize_call(&self, call: ToolCall) -> ToolCall {
        match self.is_devin() {
            true => devin::named(call),
            false => call,
        }
    }

    fn rewrite_text(&self, text: &str) -> Option<String> {
        if !self.is_devin() {
            return None;
        }
        Some(devin::with_skills(text, self.cache().skills()))
    }

    fn subagents_need_work_state(&self) -> bool {
        self.instance.is_claude()
    }

    fn rewrite(&self) -> Option<Box<dyn Rewrite>> {
        if self.is_devin() {
            return Some(Box::new(devin::Routing));
        }
        let copilot = self.instance.is_copilot();
        copilot.then(|| Box::new(copilot::Routing::default()) as Box<dyn Rewrite>)
    }

    fn subagents_outlive_turns(&self) -> bool {
        true
    }

    fn follows_work_state(&self) -> bool {
        true
    }

    /// Hermes replies by itself when a command it left running ends, and `agy`
    /// does the same (`enablePostSettleContinuation`).
    fn works_after_prompt(&self) -> bool {
        let agy = self.instance.local_program().is_some_and(|program| {
            let name = program.to_ascii_lowercase();
            let endings = [".exe", ".cmd", ".bat"];
            let stem = endings.iter().find_map(|end| name.strip_suffix(end));
            matches!(stem.unwrap_or(&name), "agy" | "antigravity")
        });
        agy || self.hermes.load(Ordering::Relaxed)
    }

    /// A background agent of Copilot that finishes speaks after the turn.
    fn wakes_after_turn(&self) -> bool {
        self.instance.is_copilot() || self.works_after_prompt()
    }

    fn session_notice(&self, method: &str, params: &Value) -> Option<(String, SessionNotice)> {
        self.instance
            .is_copilot()
            .then(|| copilot::notice(method, params))?
    }

    /// Of the sessions whose commands list it.
    fn compacts_by_command(&self) -> bool {
        true
    }

    fn mcp_over_http(&self) -> bool {
        self.instance.wants_http_mcp()
    }

    async fn start(&self, session: &OpenSession, cwd: &str) -> Result<Start, AcpError> {
        let environment = &session.runtime_policy.environment;
        let extra: Vec<(String, String)> = environment
            .iter()
            .map(|(name, value)| (name.clone(), value.reveal().to_owned()))
            .collect();
        let started = launch::start(&self.agents, &self.instance, Path::new(cwd), extra).await;
        let command = started.map_err(|detail| AcpError::Spawn {
            command: self.instance.command_path.clone(),
            detail,
        })?;
        let is_devin = self.starts_devin(&command).await;
        self.devin.store(is_devin, Ordering::Relaxed);
        let method = &self.instance.auth_method_id;
        Ok(Start {
            keep: None,
            command,
            auth_method: (!method.is_empty()).then(|| method.clone()),
            authenticate_eagerly: false,
            client_info: client_info(),
            client_capabilities: {
                let mut capabilities = client_capabilities();
                if self.instance.is_copilot() {
                    capabilities["_meta"] = copilot::client_meta();
                }
                if is_devin {
                    capabilities["_meta"] = devin::client_meta();
                }
                capabilities
            },
        })
    }

    /// Devin has no way to ask over ACP, so its commands are run for it.
    async fn client_terminals(&self, command: &Command) -> Option<Options> {
        let is_devin = self.starts_devin(command).await;
        let mut environment = self.instance.env.clone();
        environment.remove(OsStr::new(RUN_TEMP));
        is_devin.then_some(Options {
            shell_commands: true,
            environment,
        })
    }

    /// One that would run its commands itself works only where nothing asks.
    fn policy_refusal(
        &self,
        policy: &RuntimePolicy,
        initialized: &Value,
        asks: bool,
    ) -> Option<String> {
        let is_devin = self.is_devin() || devin::greets(initialized);
        (is_devin && !asks)
            .then(|| devin::refusal(policy))
            .flatten()
    }

    fn answers_with(&self, option: &Value) -> bool {
        !devin::is_bypass(option)
    }

    fn opened(&self, runtime: &Runtime) {
        let hermes = runtime.initialized()["agentInfo"]["name"] == "hermes-agent";
        self.hermes.store(hermes, Ordering::Relaxed);
        if self.cache().heard_session(live::read(runtime)) {
            self.publish();
        }
    }

    fn reconfigured(&self, runtime: &Runtime, update: &Value) {
        let news = match update["sessionUpdate"].as_str() {
            Some("available_commands_update") => {
                let list = update["availableCommands"].as_array();
                let commands = configuration::commands(list.map_or(&[], Vec::as_slice));
                self.cache().heard_commands(commands)
            }
            _ => self.cache().heard_session(live::read(runtime)),
        };
        if news {
            self.publish();
        }
    }

    fn check_model(&self, runtime: &Runtime, selection: &ModelSelection) -> Result<(), AcpError> {
        let model = selection.model.as_str();
        let custom = custom_slugs(&self.instance.custom_models);
        if matches!(model, "" | "default" | "auto") || custom.iter().any(|slug| slug == model) {
            return Ok(());
        }
        let options = runtime.config_options();
        let offered = match model_option(&options) {
            Some(option) => Some(offers(option, model)),
            None => runtime.models().and_then(|models| {
                let all = models["availableModels"].as_array()?;
                Some(all.iter().any(|it| it["modelId"] == model))
            }),
        };
        match offered {
            Some(false) => Err(refused(model)),
            _ => Ok(()),
        }
    }

    /// The model is a choice of the session's model option, or of the models
    /// that `session/new` listed beside its options.
    async fn select_model(
        &self,
        runtime: &Runtime,
        selection: &ModelSelection,
    ) -> Result<(), AcpError> {
        let model = selection.model.as_str();
        if model.is_empty() {
            return Ok(());
        }
        let custom = custom_slugs(&self.instance.custom_models)
            .iter()
            .any(|slug| slug == model);
        let options = runtime.config_options();
        let option = model_option(&options);
        let listed = runtime.models();
        let asked = if let Some(option) = option {
            let id = option["id"].as_str().unwrap_or("model");
            if offers(option, model) {
                let value = json!(model);
                // Copilot's session names a built-in default, not the model it
                // runs (github/copilot-cli#5363).
                Some(match self.instance.is_copilot() {
                    true => runtime.resend_config_option(id, &value).await,
                    false => runtime.set_config_option(id, &value).await,
                })
            } else if custom {
                // The agent is asked, although it does not list the model.
                let params =
                    json!({"sessionId": runtime.session(), "configId": id, "value": model});
                let asked = runtime.request("session/set_config_option", params);
                Some(asked.await.map(|_| ()))
            } else {
                None
            }
        } else {
            let offered = listed
                .as_ref()
                .and_then(|models| models["availableModels"].as_array());
            let known = offered.is_some_and(|all| all.iter().any(|it| it["modelId"] == model));
            match listed.is_some() && (custom || known) {
                true => Some(runtime.set_model(model).await),
                false => None,
            }
        };
        match asked {
            Some(Err(error)) if error.code() == Some(INVALID_PARAMS) => Err(refused(model)),
            Some(answer) => answer,
            None => {
                let has_list = option.is_some() || listed.is_some();
                match has_list && !custom && !matches!(model, "default" | "auto") {
                    true => Err(refused(model)),
                    false => Ok(()),
                }
            }
        }
    }

    /// A mode picked beside the model is the user's own choice, unless the
    /// thread is held below full access.
    fn mode_choices_allowed(&self, policy: &RuntimePolicy) -> bool {
        policy
            .max_runtime_mode
            .is_none_or(|ceiling| ceiling == RuntimeMode::FullAccess)
    }

    fn tool_exposure(&self) -> Option<&'static str> {
        self.instance.tool_exposure()
    }

    fn elicitation(&self, params: &Object) -> Option<Form> {
        forms::native(&self.instance, params)
    }

    fn restarts_after(&self, error: &AcpError) -> bool {
        self.instance.is_copilot() && failures::lost_session(error)
    }

    fn prompt_failure(&self, error: &AcpError) -> Option<ProviderFailure> {
        failures::refused(&self.instance, error)
    }

    fn retry_notice(&self, method: &str, params: &Value) -> Option<(String, ProviderFailure)> {
        failures::retrying(&self.instance, method, params)
    }

    fn failure(&self, error: &AcpError) -> Option<String> {
        match error {
            AcpError::Spawn { detail, .. } => Some(detail.clone()),
            _ => None,
        }
    }
}
