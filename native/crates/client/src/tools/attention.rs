//! The servers agents could not start, and a project's own (the web app's
//! `mcpFailuresByEnvironmentAtom` and the first two sections of `ToolsSettingsPanel`).

use std::time::Duration;

use serde_json::{Map, Value, json};

use super::{SERVERS, agent_server_off, configs, list, text, update};
use crate::client::Call;
use crate::events::plugin_name;

const SESSION_START: &str = "provider.mcpSignIn.start";
const SESSION_COMPLETE: &str = "provider.mcpSignIn.complete";

/// Where the server that failed is configured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefinedBy {
    Agent,
    Settings,
    Project,
}

/// The session that reported a failure for want of a sign-in: it is the one that signs in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub thread: String,
    pub provider_thread: String,
}

/// A server a provider's agents could not start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub name: String,
    pub instance: String,
    /// The provider as the user knows it.
    pub provider: String,
    pub defined_by: DefinedBy,
    pub project: Option<String>,
    pub can_disable: bool,
    pub session: Option<Session>,
}

impl Failure {
    /// The setting its removal writes.
    #[must_use]
    pub fn setting(&self) -> String {
        let name = &self.name;
        match self.defined_by {
            DefinedBy::Agent => "disabledAgentMcpServers".to_owned(),
            DefinedBy::Settings => format!("mcpServers.{name}"),
            DefinedBy::Project => {
                let project = self.project.as_deref().unwrap_or_default();
                format!("projectSettingsOverrides.{project}.mcpServers.{name}")
            }
        }
    }
}

/// Those of the enabled providers of this configuration, without the agents' own servers that are
/// turned off for the agents here.
#[must_use]
pub fn failures(config: &Value) -> Vec<Failure> {
    let settings = &config["settings"];
    if !settings.is_object() {
        return Vec::new();
    }
    let providers = list(&config["providers"]).iter();
    providers
        .filter(|provider| provider["enabled"] == json!(true))
        .flat_map(|provider| {
            let called = provider["displayName"].as_str();
            let called = called.map_or_else(|| text(&provider["driver"]), str::to_owned);
            let failed = list(&provider["mcpStartupFailures"]).iter();
            failed.filter_map(move |one| {
                let name = text(&one["name"]);
                if agent_server_off(settings, &name) {
                    return None;
                }
                let sign_in = &one["signIn"];
                Some(Failure {
                    name,
                    instance: text(&provider["instanceId"]),
                    provider: called.clone(),
                    defined_by: match one["definedBy"].as_str() {
                        Some("settings") => DefinedBy::Settings,
                        Some("project") => DefinedBy::Project,
                        _ => DefinedBy::Agent,
                    },
                    project: one["projectId"].as_str().map(str::to_owned),
                    can_disable: one["canDisable"] == json!(true),
                    session: sign_in.is_object().then(|| Session {
                        thread: text(&sign_in["threadId"]),
                        provider_thread: text(&sign_in["providerThreadId"]),
                    }),
                })
            })
        })
        .collect()
}

/// Whether the name is one talia gives agents, of the environment or of a project.
fn ours(settings: &Value, name: &str) -> bool {
    settings["mcpServers"].get(name).is_some()
        || settings["projectSettingsOverrides"]
            .as_object()
            .into_iter()
            .flatten()
            .any(|(_, project)| project["mcpServers"][name].get("transport").is_some())
}

/// What "Remove" of a server takes out.
#[derive(Clone, Debug, PartialEq)]
pub enum Held {
    /// The environment's own; `http` when there may be a sign-in to end.
    Environment { http: bool },
    /// A project's own.
    Project { project: String, http: bool },
    /// An agent configures it itself: the agents here stop loading it.
    Agent,
}

fn over_http(transport: &Value) -> bool {
    transport["type"] == "http"
}

/// What removing a failed server takes out; none when it cannot be removed from here.
#[must_use]
pub fn held(settings: &Value, failure: &Failure) -> Option<Held> {
    let name = &failure.name;
    match failure.defined_by {
        DefinedBy::Settings => {
            let config = configs(settings).remove(name)?;
            let http = over_http(&config["transport"]);
            Some(Held::Environment { http })
        }
        DefinedBy::Project => {
            let project = failure.project.clone()?;
            let config = project_configs(settings, &project).remove(name)?;
            let http = over_http(&config["transport"]);
            Some(Held::Project { project, http })
        }
        DefinedBy::Agent => (failure.can_disable && !ours(settings, name)).then_some(Held::Agent),
    }
}

/// A project's own servers, as configured ones.
#[must_use]
pub fn project_configs(settings: &Value, project: &str) -> Map<String, Value> {
    let own = settings["projectSettingsOverrides"][project]["mcpServers"].as_object();
    let own = own.into_iter().flatten();
    own.filter(|(_, config)| config.get("transport").is_some())
        .map(|(name, config)| (name.clone(), config.clone()))
        .collect()
}

/// The project's own servers with their state.
#[must_use]
pub fn project_servers(project: &str) -> Call {
    Call::read(SERVERS, json!({ "projectId": project }))
}

#[must_use]
pub fn remove_project(project: &str, name: &str) -> Call {
    update(json!({ "removeProjectMcpServer": { "projectId": project, "name": name } }))
}

#[must_use]
pub fn session_sign_in_start(session: &Session, server: &str) -> Call {
    let payload = json!({
        "threadId": session.thread,
        "providerThreadId": session.provider_thread,
        "server": server,
    });
    Call::change(SESSION_START, payload).within(Duration::from_secs(120))
}

/// `callback` is the address the browser ended on: it holds the code, once.
#[must_use]
pub fn session_sign_in_complete(session: &Session, server: &str, callback: &str) -> Call {
    let payload = json!({
        "threadId": session.thread,
        "providerThreadId": session.provider_thread,
        "server": server,
        "callbackUrl": callback,
    });
    Call::change(SESSION_COMPLETE, payload)
        .within(Duration::from_secs(120))
        .private()
}

/// The name a sign-in that the agent does is shown under: without the plugin that brings it.
#[must_use]
pub fn server_shown(name: &str) -> &str {
    let name = name.trim();
    plugin_name(name).unwrap_or(name)
}
