//! How fx differs from other agents (`adapter.ts` and `acpSupport.ts`).

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_acp::error::{AcpError, INVALID_PARAMS};
use talia_acp::flavor::{CancelCheck, Flavor, Start, SubagentReport};
use talia_acp::js::Object;
use talia_acp::model::ToolCall;
use talia_acp::policy::{Disposition, Policy};
use talia_acp::runtime::{Runtime, choices};
use talia_acp_registry::launch::client_info;
use talia_claude::settings::set;
use talia_claude_cli::Command;
use talia_model::*;
use talia_prims::Clock;
use talia_prims::js::trim;
use talia_provider::{OpenSession, RuntimePolicy};

use crate::models::{self, Choice, DEFAULT, DEFAULT_EFFORT, EFFORT_OPTION, FULL_ACCESS_MODE};
use crate::settings::Instance;
use crate::status::default_choice;
use crate::subagents;

const PROVIDER_OPTION: &str = "provider";
const MODEL_OPTION: &str = "model";
const MODE_OPTION: &str = "mode";

fn capabilities() -> &'static ProviderCapabilities {
    static CAPABILITIES: OnceLock<ProviderCapabilities> = OnceLock::new();
    CAPABILITIES.get_or_init(|| {
        serde_json::from_str(include_str!("../data/capabilities.json"))
            .expect("the embedded capabilities are generated and tested")
    })
}

/// What a session offers fx.
fn client_capabilities() -> Value {
    json!({
        "fs": {"readTextFile": false, "writeTextFile": false},
        "terminal": false,
        "elicitation": {"form": {}},
        "session": {"notices": {}, "compaction": {}},
    })
}

/// Supervised runs fx's `ask` mode, Auto its automatic review and Full access
/// its `full-access`. An explicit approval or sandbox policy runs `ask`, so
/// that no mode is launched which performs writes the policy meant to confine.
#[must_use]
pub fn mode_of(runtime_mode: &str, overridden: bool) -> &'static str {
    match runtime_mode {
        _ if overridden => "ask",
        "auto" => "auto",
        FULL_ACCESS_MODE => FULL_ACCESS_MODE,
        _ => "ask",
    }
}

fn overridden(policy: &Policy) -> bool {
    policy.approval_policy.is_some() || policy.sandbox_policy.is_some()
}

/// In automatic review fx asks only about what it refused itself, so every
/// prompt reaches the user. Full access answers by the general policy.
#[must_use]
pub fn disposition(policy: &Policy, request: &Object) -> Disposition {
    match mode_of(&policy.runtime_mode, overridden(policy)) {
        "auto" => Disposition::Ask,
        FULL_ACCESS_MODE => policy.permission(request),
        _ => {
            let mut supervised = policy.clone();
            supervised.runtime_mode = "approval-required".to_owned();
            supervised.permission(request)
        }
    }
}

/// fx's id for a requested mode. fx 0.0.13 calls automatic review `code`,
/// later fx `auto`.
#[must_use]
pub fn mode_id<'a>(requested: &str, offered: &'a [String]) -> Option<&'a str> {
    let candidates: &[&str] = match requested {
        "ask" => &["ask"],
        FULL_ACCESS_MODE => &[FULL_ACCESS_MODE],
        "auto" | "code" => &["auto", "code"],
        _ => &[],
    };
    candidates
        .iter()
        .find_map(|&id| offered.iter().find(|offered| *offered == id))
        .map(String::as_str)
}

/// The text of one of the update's contents.
fn content_text(item: &Value) -> Option<&str> {
    item.get("content")?.get("text")?.as_str()
}

fn says_cancelled(text: &str) -> bool {
    if matches!(text, "Cancelled" | "Cancelled.") {
        return true;
    }
    let envelope: Option<Value> = serde_json::from_str(text).ok();
    let error = envelope.as_ref().and_then(|it| it.get("error"));
    error.is_some_and(|error| {
        error["details"]["error"] == "Cancelled" || error["code"] == "Cancelled"
    })
}

/// Whether the text begins as an error envelope does.
fn is_error_envelope(text: &str) -> bool {
    let rest = text.trim_start().strip_prefix('{');
    let rest = rest.and_then(|rest| rest.trim_start().strip_prefix("\"error\""));
    rest.is_some_and(|rest| rest.trim_start().starts_with(':'))
}

/// `fxToolCallWasCancelled`: what Stop did to a call, as opposed to a failure.
#[must_use]
pub fn was_cancelled(params: &Object) -> bool {
    let Some(update) = params.get("update") else {
        return false;
    };
    let content = update.get("content").and_then(Value::as_array);
    let content = content.map_or(&[][..], Vec::as_slice);
    if content
        .first()
        .and_then(content_text)
        .is_some_and(says_cancelled)
    {
        return true;
    }
    // fx also calls a real failure indeterminate, whose error may be clipped.
    let result = &update["command_result"];
    let null = |key: &str| result.get(key).is_some_and(Value::is_null);
    null("exit_code")
        && null("signal")
        && result["timed_out"] == false
        && result["termination_indeterminate"] == true
        && !content
            .iter()
            .filter_map(content_text)
            .any(is_error_envelope)
}

/// The select option of this id.
fn select<'a>(options: &'a [Value], id: &str) -> Option<&'a Value> {
    options
        .iter()
        .find(|option| option["id"] == id)
        .filter(|option| option["type"] == "select")
}

fn current(option: Option<&Value>) -> Option<String> {
    option?["currentValue"].as_str().map(str::to_owned)
}

fn values(option: &Value) -> Vec<&str> {
    let choices = choices(option).into_iter();
    choices
        .filter_map(|choice| choice["value"].as_str())
        .collect()
}

/// The string a thread picked for an option beside its model.
fn picked(selection: &ModelSelection, id: &str) -> Option<String> {
    let options = selection.options.iter().flat_map(|options| options.iter());
    let mut options = options.filter_map(|option| serde_json::to_value(option).ok());
    let found = options.find(|option| option["id"] == id)?;
    let value = trim(found["value"].as_str()?).to_owned();
    (!value.is_empty()).then_some(value)
}

/// Writes the model of a backend that is selected already.
async fn write_model(runtime: &Runtime, target: &Choice, is_default: bool) -> Result<(), AcpError> {
    let options = runtime.config_options();
    let option = select(&options, MODEL_OPTION);
    if current(option).as_deref() == Some(target.model.as_str()) {
        return Ok(());
    }
    if is_default && !option.is_some_and(|it| values(it).contains(&target.model.as_str())) {
        return Err(AcpError::request(
            INVALID_PARAMS,
            "The default fx model is unavailable on its configured backend.",
        ));
    }
    runtime
        .set_unlisted_option(MODEL_OPTION, &json!(target.model))
        .await
}

/// `applyFxModelSelection`: fx's models change with its backend, so the model
/// is read after the backend is written. A backend that was changed for a
/// model that then cannot be used is put back.
pub async fn apply_model(
    runtime: &Runtime,
    selection: &ModelSelection,
    default: impl Future<Output = Option<Choice>> + Send,
) -> Result<(), AcpError> {
    let options = runtime.config_options();
    let backend_option = select(&options, PROVIDER_OPTION);
    let original_backend = current(backend_option);
    let original_model = current(select(&options, MODEL_OPTION));
    let requested = trim(&selection.model);
    let is_default = requested.is_empty() || requested == DEFAULT;
    let target = if is_default {
        default.await
    } else {
        let backends = backend_option.map(values).unwrap_or_default();
        Some(models::parse_slug(requested, &backends))
    };
    let Some(target) = target else {
        return Ok(());
    };
    let wanted = target.backend.as_deref();
    let can_select = wanted.is_none_or(|wanted| {
        backend_option.is_some_and(|option| {
            option["currentValue"] == wanted || values(option).contains(&wanted)
        })
    });
    let changing = wanted.filter(|&wanted| {
        can_select && original_backend.as_deref() != Some(wanted) && backend_option.is_some()
    });
    let written = async {
        if let Some(backend) = changing {
            runtime
                .set_config_option(PROVIDER_OPTION, &json!(backend))
                .await?;
        }
        if is_default && !can_select {
            return Ok(());
        }
        write_model(runtime, &target, is_default).await
    }
    .await;
    if written.is_err()
        && changing.is_some()
        && let Some(backend) = &original_backend
    {
        let restored = async {
            runtime
                .set_config_option(PROVIDER_OPTION, &json!(backend))
                .await?;
            let options = runtime.config_options();
            let now = current(select(&options, MODEL_OPTION));
            match &original_model {
                Some(model) if now.as_ref() != Some(model) => {
                    runtime
                        .set_unlisted_option(MODEL_OPTION, &json!(model))
                        .await
                }
                _ => Ok(()),
            }
        };
        if let Err(error) = restored.await {
            tracing::warn!(%error, "fx did not take back its backend");
        }
    }
    written
}

/// `applyFxEffortDefault`: a thread without an effort starts at medium, or
/// auto where medium is not offered.
pub async fn default_effort(runtime: &Runtime, selection: &ModelSelection) -> Result<(), AcpError> {
    if picked(selection, EFFORT_OPTION).is_some() {
        return Ok(());
    }
    let options = runtime.config_options();
    let Some(option) = select(&options, EFFORT_OPTION) else {
        return Ok(());
    };
    let values = values(option);
    let target = [DEFAULT_EFFORT, "auto"]
        .into_iter()
        .find(|level| values.contains(level));
    match target {
        Some(level) => {
            runtime
                .set_config_option(EFFORT_OPTION, &json!(level))
                .await
        }
        None => Ok(()),
    }
}

pub struct Fx {
    pub instance: Arc<Instance>,
    pub clock: Arc<dyn Clock>,
    /// The sessions that were just opened and have had no mode written.
    unwritten: Mutex<HashSet<(usize, String)>>,
}

impl Fx {
    #[must_use]
    pub fn new(instance: Arc<Instance>, clock: Arc<dyn Clock>) -> Self {
        Self {
            instance,
            clock,
            unwritten: Mutex::default(),
        }
    }

    fn unwritten(&self) -> std::sync::MutexGuard<'_, HashSet<(usize, String)>> {
        self.unwritten
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// Which session of which process.
fn key(runtime: &Runtime) -> (usize, String) {
    let process = std::ptr::from_ref(runtime) as usize;
    (process, runtime.session().unwrap_or_default())
}

#[async_trait]
impl Flavor for Fx {
    fn driver(&self) -> &'static str {
        crate::DRIVER
    }

    fn harness(&self) -> &'static str {
        "fx"
    }

    fn capabilities(&self) -> ProviderCapabilities {
        capabilities().clone()
    }

    async fn start(&self, session: &OpenSession, cwd: &str) -> Result<Start, AcpError> {
        let mut env = self.instance.env.clone();
        for (name, value) in &session.runtime_policy.environment {
            set(&mut env, name, value.reveal());
        }
        Ok(Start {
            keep: None,
            command: Command {
                program: self.instance.binary.clone(),
                args: vec!["acp".to_owned()],
                env,
                cwd: Some(PathBuf::from(cwd)),
            },
            auth_method: None,
            authenticate_eagerly: false,
            client_info: client_info(),
            client_capabilities: client_capabilities(),
        })
    }

    /// fx takes the user's own MCP servers only when a session asks for them.
    fn session_meta(&self, _initialized: &Value) -> Option<Value> {
        Some(json!({"fx": {"profileMcpServers": true}}))
    }

    fn tool_exposure(&self) -> Option<&'static str> {
        Some("deferred-proxy")
    }

    fn opened(&self, runtime: &Runtime) {
        self.unwritten().insert(key(runtime));
    }

    async fn select_model(
        &self,
        runtime: &Runtime,
        selection: &ModelSelection,
    ) -> Result<(), AcpError> {
        // "Default" is what fx would start in the folder of the session.
        let default = default_choice(&self.instance, runtime.cwd(), &*self.clock);
        apply_model(runtime, selection, default).await?;
        default_effort(runtime, selection).await
    }

    /// The mode follows the thread's permission level and nothing else.
    fn owns_option(&self, id: &str) -> bool {
        id == MODE_OPTION
    }

    /// fx 0.0.13 reports `ask` on a new or loaded session but enforces its
    /// saved default until a client writes the mode, so the first write after
    /// either goes out whatever the session reports.
    async fn apply_mode(&self, runtime: &Runtime, policy: &RuntimePolicy) -> Result<(), AcpError> {
        let level = serde_json::to_value(policy.runtime_mode).unwrap_or_default();
        let overridden = policy.approval_policy.is_some() || policy.sandbox_policy.is_some();
        let requested = mode_of(level.as_str().unwrap_or_default(), overridden);
        let offered = runtime.modes();
        let Some(target) = mode_id(requested, &offered) else {
            let offered = match offered.is_empty() {
                true => "no modes".to_owned(),
                false => offered.join(", "),
            };
            return Err(AcpError::request(
                INVALID_PARAMS,
                format!("fx cannot run in mode \"{requested}\"; it advertises {offered}."),
            ));
        };
        let key = key(runtime);
        let first = self.unwritten().contains(&key);
        if first && runtime.mode().as_deref() == Some(target) {
            let params = json!({
                "sessionId": runtime.session(),
                "configId": MODE_OPTION,
                "value": target,
            });
            runtime.request("session/set_config_option", params).await?;
        } else {
            runtime.set_mode(target).await?;
        }
        // Only a write fx took counts, so that a second try sends it again.
        self.unwritten().remove(&key);
        Ok(())
    }

    fn permission(&self, policy: &Policy, request: &Object) -> Disposition {
        disposition(policy, request)
    }

    /// fx 0.0.18+ says that it takes a message into the running turn.
    fn steers_with_prompt(&self, initialized: &Value) -> bool {
        initialized["agentCapabilities"]["_meta"]["fx"]["steering"] == true
    }

    fn steer_meta(&self) -> Option<Value> {
        Some(json!({"fx": {"steer": true}}))
    }

    /// fx's cancel only stops waiting for its subagents; closing the session
    /// stops what they do.
    fn closes_session_on_stop(&self) -> bool {
        true
    }

    fn cancel_check(&self) -> Option<CancelCheck> {
        Some(was_cancelled)
    }

    fn subagent(&self, call: &ToolCall) -> Option<SubagentReport> {
        subagents::extract(call)
    }

    fn failure(&self, error: &AcpError) -> Option<String> {
        match error {
            AcpError::Request { code, message, .. } if *code == INVALID_PARAMS => {
                Some(message.clone())
            }
            _ => None,
        }
    }
}
