//! What the provider list says about an instance
//! (`buildCheckedAcpRegistrySnapshot` in `driver.ts`).

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value, json};
use talia_contracts::ModelCapabilities;
use talia_prims::js::trim;

use crate::configuration::Configuration;

const UNCONFIGURED: &str =
    "Select an ACP Registry agent or configure a local ACP executable before starting a thread.";
const NO_LOCAL: &str = "Local ACP executable is not available on this environment's PATH.";
const DISABLED: &str = "ACP Registry is disabled in T3 Code settings.";
/// What an instance shows while the agent is asked what it offers.
pub const ASKING: &str = "Checking ACP authentication, models, and commands in the background...";

/// Whether the agent's program is there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Inspection {
    /// A local command that is there.
    Ready,
    /// A registry agent that can be started, installed first if need be.
    Registry {
        /// None with a command of the user's own.
        version: Option<String>,
        /// The agent's website, else its repository.
        documentation: Option<String>,
        /// Changes when the agent would be started another way.
        identity: String,
    },
    Unconfigured,
    /// The local command is not found.
    Missing,
    /// What a registry agent is started or installed with is not on the `PATH`.
    NoRunner {
        runner: String,
        version: String,
    },
    /// The registry has no agent of this id.
    NotFound(String),
    /// The registry has no download of the agent for this computer.
    Incompatible {
        agent: String,
        version: String,
    },
    /// A binary agent that was never downloaded here.
    Unprepared {
        agent: String,
        version: String,
    },
    /// An agent this server cannot run.
    Unsupported(String),
    Failed(String),
}

impl Inspection {
    #[must_use]
    pub fn is_ready(&self) -> bool {
        matches!(self, Self::Ready | Self::Registry { .. })
    }
}

/// What a test session of the agent said (`AcpRegistryProbeResult`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Probe {
    pub configuration: Configuration,
    pub slash_commands: Vec<Value>,
    pub skills: Vec<Value>,
    pub agent_version: Option<String>,
    pub audio: bool,
    pub can_list: bool,
    pub can_load: bool,
    pub can_resume: bool,
    pub can_delete: bool,
    pub can_logout: bool,
    pub configurable_providers: bool,
    /// The agent advertises a way to sign in.
    pub can_sign_in: bool,
}

/// Why no test session could be made.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    /// The agent asks to be signed in.
    pub unauthenticated: bool,
    pub message: String,
    pub auth_methods: Vec<Value>,
}

/// What is known of an instance.
pub struct State<'a> {
    pub enabled: bool,
    pub instance: &'a str,
    /// The registry agent's id; `None` for a local command.
    pub agent: Option<&'a str>,
    pub custom_models: &'a [Value],
    /// The one the settings name, for the sign-in message.
    pub auth_method: &'a str,
    pub inspection: &'a Inspection,
    pub probe: Option<&'a Probe>,
    pub failure: Option<&'a Failure>,
    /// Shown when the program is there and nothing is wrong.
    pub message: Option<&'a str>,
}

struct Custom {
    slug: String,
    name: String,
    capabilities: Option<Value>,
}

/// `readCustomModelEntries`
fn custom_entries(custom: &[Value]) -> Vec<Custom> {
    let filled = |value: &Value| {
        let text = trim(value.as_str()?);
        (!text.is_empty()).then(|| text.to_owned())
    };
    let mut seen = HashSet::new();
    custom
        .iter()
        .filter_map(|raw| {
            let slug = filled(raw).or_else(|| filled(&raw["slug"]))?;
            if !seen.insert(slug.clone()) {
                return None;
            }
            let capabilities = Some(&raw["capabilities"])
                .filter(|it| !it.is_null())
                .and_then(|it| serde_json::from_value::<ModelCapabilities>(it.clone()).ok())
                .and_then(|it| {
                    let listed = it.option_descriptors.flatten().unwrap_or_default();
                    serde_json::to_value(listed).ok()
                })
                .map(|listed| json!({"optionDescriptors": listed}));
            Some(Custom {
                name: filled(&raw["name"]).unwrap_or_else(|| slug.clone()),
                slug,
                capabilities,
            })
        })
        .collect()
}

/// The slugs of the instance's own models.
#[must_use]
pub fn custom_slugs(custom: &[Value]) -> Vec<String> {
    let entries = custom_entries(custom).into_iter();
    entries.map(|entry| entry.slug).collect()
}

/// `providerModelsFromSettings`
#[must_use]
pub fn with_custom(mut models: Vec<Value>, custom: &[Value], capabilities: &Value) -> Vec<Value> {
    let entries = custom_entries(custom);
    let names: HashMap<&str, &str> = entries
        .iter()
        .filter(|entry| entry.name != entry.slug)
        .map(|entry| (entry.slug.as_str(), entry.name.as_str()))
        .collect();
    let mut seen: HashSet<String> = HashSet::new();
    for model in &mut models {
        let Some(slug) = model["slug"].as_str().map(str::to_owned) else {
            continue;
        };
        if let Some(name) = names.get(slug.as_str()) {
            model["name"] = json!(name);
        }
        seen.insert(slug);
    }
    for entry in entries {
        if !seen.insert(entry.slug.clone()) {
            continue;
        }
        models.push(json!({
            "slug": entry.slug,
            "name": entry.name,
            "isCustom": true,
            "capabilities": entry.capabilities.unwrap_or_else(|| capabilities.clone()),
        }));
    }
    models
}

/// `modelsFromDiscovery`: `previous` are the models offered before, whose own
/// options are kept.
#[must_use]
pub fn models(found: Option<&Configuration>, custom: &[Value], previous: &[Value]) -> Vec<Value> {
    let options = found.map_or(&[][..], |found| found.options.as_slice());
    let capabilities = json!({"optionDescriptors": options});
    let listed = found.map_or(&[][..], |found| found.models.as_slice());
    if listed.is_empty() {
        let model = json!({
            "slug": "default",
            "name": "Default",
            "isCustom": false,
            "isDefault": true,
            "capabilities": capabilities,
        });
        return with_custom(vec![model], custom, &capabilities);
    }
    let per_model: HashSet<&str> = found
        .into_iter()
        .flat_map(|found| found.model_option_ids.iter().map(String::as_str))
        .collect();
    let id = |option: &Value| option["id"].as_str().unwrap_or("").to_owned();
    let shared: Vec<Value> = options
        .iter()
        .filter(|option| !per_model.contains(id(option).as_str()))
        .cloned()
        .collect();
    let shared_ids: HashSet<String> = shared.iter().map(id).collect();
    let current = found.and_then(|found| found.current.as_deref());
    let built = listed
        .iter()
        .map(|model| {
            let is_current = Some(model.id.as_str()) == current;
            let own = if is_current {
                capabilities.clone()
            } else {
                let before = previous.iter().find(|old| old["slug"] == model.id.as_str());
                let kept = before
                    .and_then(|old| old["capabilities"]["optionDescriptors"].as_array())
                    .into_iter()
                    .flatten()
                    .filter(|option| {
                        !shared_ids.contains(&id(option))
                            && (model.reasoning.is_none()
                                || option["type"] != "select"
                                || option["role"] != "reasoning")
                    })
                    .cloned();
                let mut all = shared.clone();
                all.extend(kept);
                all.extend(model.reasoning.clone().flatten());
                json!({"optionDescriptors": all})
            };
            let mut entry = Map::new();
            entry.insert("slug".to_owned(), json!(model.id));
            entry.insert("name".to_owned(), json!(model.name));
            entry.insert("isCustom".to_owned(), json!(false));
            if is_current {
                entry.insert("isDefault".to_owned(), json!(true));
            }
            entry.insert("capabilities".to_owned(), own);
            Value::Object(entry)
        })
        .collect();
    with_custom(built, custom, &capabilities)
}

pub(crate) fn with_audio(mut models: Vec<Value>, supported: bool) -> Vec<Value> {
    for model in models.iter_mut().filter_map(Value::as_object_mut) {
        if supported {
            model.insert("supportsAudioInput".to_owned(), json!(true));
        } else {
            model.shift_remove("supportsAudioInput");
        }
    }
    models
}

/// The sign-in method a failure speaks of.
fn asked_for<'a>(state: &State<'a>) -> Option<&'a Value> {
    let failure = state.failure.filter(|failure| failure.unauthenticated)?;
    let methods = &failure.auth_methods;
    methods
        .iter()
        .find(|method| method["id"] == state.auth_method)
        .or_else(|| methods.first())
}

fn sign_in_message(method: &Value) -> String {
    let name = method["name"].as_str().unwrap_or("");
    let variables: Vec<&str> = method["envVarNames"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if method["type"] == "terminal" && method["command"].is_string() {
        format!(
            "Sign in in provider settings using \"{name}\". The login terminal runs on this environment."
        )
    } else if method["type"] == "env_var" && !variables.is_empty() {
        format!(
            "Set {} under this instance's environment variables in provider settings. T3 Code will detect it on the next provider refresh.",
            variables.join(", ")
        )
    } else {
        format!("Sign in in provider settings using \"{name}\".")
    }
}

/// Everything but what the list adds to every instance.
#[must_use]
pub fn build(state: &State<'_>) -> Value {
    let (installed, mut status, readiness) = match state.inspection {
        Inspection::Ready | Inspection::Registry { .. } => (true, "ready", None),
        Inspection::Unconfigured => (false, "warning", Some(UNCONFIGURED.to_owned())),
        Inspection::Missing => (false, "error", Some(NO_LOCAL.to_owned())),
        Inspection::NoRunner { runner, .. } => (
            false,
            "error",
            Some(format!(
                "ACP executable '{runner}' is not available on this environment's PATH."
            )),
        ),
        Inspection::NotFound(agent) => (
            false,
            "error",
            Some(format!("ACP Registry does not contain agent '{agent}'.")),
        ),
        Inspection::Incompatible { agent, .. } => (
            false,
            "error",
            Some(format!(
                "ACP Registry agent '{agent}' has no compatible distribution for this environment."
            )),
        ),
        Inspection::Unprepared { agent, .. } => (
            false,
            "warning",
            Some(format!(
                "ACP Registry agent '{agent}' has not been prepared on this environment."
            )),
        ),
        Inspection::Unsupported(reason) | Inspection::Failed(reason) => {
            (false, "error", Some(reason.clone()))
        }
    };
    let mut probe = state.probe;
    let mut failure = state.failure;
    let mut message = readiness.or_else(|| state.message.map(str::to_owned));
    if !state.enabled {
        (probe, failure) = (None, None);
        status = "disabled";
        message = Some(DISABLED.to_owned());
    } else if let Some(failure) = failure {
        // A failed test is a warning: the agent may still run real turns.
        status = "warning";
        let method = asked_for(state).map(sign_in_message);
        message = Some(method.unwrap_or_else(|| failure.message.clone()));
    }
    let installed = installed && state.enabled;
    let mut auth = Map::new();
    let can_logout = probe.is_some_and(|probe| probe.can_logout);
    if probe.is_none() && failure.is_some_and(|failure| failure.unauthenticated) {
        auth.insert("status".to_owned(), json!("unauthenticated"));
        if let Some(method) = asked_for(state) {
            auth.insert("type".to_owned(), method["type"].clone());
            auth.insert("label".to_owned(), method["name"].clone());
        }
    } else {
        auth.insert("status".to_owned(), json!("unknown"));
    }
    auth.insert("canLogout".to_owned(), json!(can_logout));
    // A registry agent's version is the registry's; a local one says its own.
    let version = match state.inspection {
        Inspection::Registry { version, .. } => version.clone(),
        Inspection::NoRunner { version, .. }
        | Inspection::Incompatible { version, .. }
        | Inspection::Unprepared { version, .. } => Some(version.clone()),
        _ => probe
            .and_then(|probe| probe.agent_version.clone())
            .filter(|_| state.agent.is_none() && installed),
    };
    let can_sign_in = installed
        && match (probe, state.agent) {
            (Some(probe), _) => probe.can_sign_in,
            (None, Some(agent)) => !agent.is_empty(),
            (None, None) => failure.is_some_and(|failure| !failure.auth_methods.is_empty()),
        };
    let found = probe.map(|probe| &probe.configuration);
    let offered = models(found, state.custom_models, &[]);
    let mut out = json!({
        "continuation": {"groupKey": format!("acpRegistry:instance:{}", state.instance)},
        "investigatesCheckout": false,
        "setup": {"canAuthenticate": can_sign_in, "canInstall": false},
        "enabled": state.enabled,
        "installed": installed,
        "version": version,
        "status": status,
        "auth": auth,
        "models": with_audio(offered, probe.is_some_and(|probe| probe.audio)),
        "slashCommands": probe.map_or_else(Vec::new, |probe| probe.slash_commands.clone()),
        "skills": probe.map_or_else(Vec::new, |probe| probe.skills.clone()),
    });
    if let Inspection::Registry {
        documentation: Some(url),
        ..
    } = state.inspection
    {
        out["setup"]["documentationUrl"] = json!(url);
    }
    if let Some(probe) = probe {
        out["nativeSessions"] = json!({
            "canList": probe.can_list,
            "canLoad": probe.can_load,
            "canResume": probe.can_resume,
            "canDelete": probe.can_delete,
        });
        out["configurableProviders"] = json!(probe.configurable_providers);
    }
    if let Some(agent) = state.agent
        && is_agent_id(agent)
    {
        out["iconUrl"] = json!(format!(
            "https://cdn.agentclientprotocol.com/registry/v1/latest/{agent}.svg"
        ));
    }
    if let Some(message) = message.filter(|message| !message.is_empty()) {
        out["message"] = json!(message);
    }
    out
}

/// `ACP_REGISTRY_AGENT_ID_PATTERN`
fn is_agent_id(id: &str) -> bool {
    let first = id.chars().next();
    first.is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c))
}
