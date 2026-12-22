//! `tools.list`: the servers and skills a thread's sessions get, or what a new
//! thread of a project would (`toolsList`, `ws.ts`, and `listAgentTools`,
//! `resolveAgentTools.ts`). The answer holds no secrets.

use std::sync::Arc;

use futures_util::future::join_all;
use indexmap::IndexMap;
use serde_json::{Value, json};
use talia_app::{Need, RpcError, RpcRequest, Want};
use talia_contracts::ThreadToolOverrides;
use talia_contracts_rpc::{
    AgentToolsList, AgentToolsListInput, AgentToolsMcpServer, AgentToolsMcpServerDefinedBy,
    AgentToolsSkill,
};
use talia_kernel::{ProjectFolders, ProviderSnapshot, ProviderSnapshots, Reads, SettingsReader};
use talia_model::{ProjectId, ServerSettings, Thread, ThreadId};
use talia_prims::collate::locale_compare;

use crate::agent_tools;

pub(crate) struct ToolList {
    pub(crate) reads: Need<dyn Reads>,
    pub(crate) settings: Want<dyn SettingsReader>,
    pub(crate) projects: Want<dyn ProjectFolders>,
    pub(crate) providers: Want<dyn ProviderSnapshots>,
}

pub(crate) async fn rpc(list: Arc<ToolList>, request: RpcRequest) -> Result<Value, RpcError> {
    let invalid = |_| RpcError::Die("Invalid tools request.".to_owned());
    let input: AgentToolsListInput = serde_json::from_value(request.payload).map_err(invalid)?;
    let answer = list.list(input).await?;
    serde_json::to_value(answer).map_err(invalid)
}

impl ToolList {
    async fn list(&self, input: AgentToolsListInput) -> Result<AgentToolsList, RpcError> {
        let thread = match input.thread_id.flatten() {
            Some(id) => Some(self.thread(&id).await?),
            None => None,
        };
        let project = (thread.as_ref().map(|thread| thread.project_id.clone()))
            .or_else(|| input.project_id.flatten());
        let cwd = self.folder(thread.as_ref(), project.as_ref()).await;
        // Some agents find skills per folder.
        let mut providers = Vec::new();
        if let Some(snapshots) = self.providers.get() {
            providers = snapshots.current();
            if let Some(cwd) = &cwd {
                let enabled = providers.iter().filter(|provider| provider.enabled);
                join_all(enabled.map(|it| snapshots.refresh_folder(&it.instance_id, cwd))).await;
                providers = snapshots.current();
            }
        }
        let settings = self.settings.get().map(|reader| reader.current());
        let switches = (thread.as_ref())
            .and_then(|thread| thread.tool_overrides.as_ref())
            .and_then(Option::as_ref);
        let project = project.as_ref().map(ProjectId::as_str);
        Ok(settings.map_or_else(
            || AgentToolsList {
                mcp_servers: Vec::new(),
                skills: Vec::new(),
            },
            |settings| AgentToolsList {
                mcp_servers: servers(&settings, project, switches),
                skills: skills(&settings, project, switches, &providers, cwd.as_deref()),
            },
        ))
    }

    async fn thread(&self, id: &ThreadId) -> Result<Thread, RpcError> {
        let store = match self.reads.get().find_thread(id).await {
            Ok(Some(thread)) => return Ok(thread),
            Ok(None) => json!({
                "name": "ProjectionStoreThreadNotFoundError",
                "message": format!("No orchestration projection exists for thread {id}."),
            }),
            Err(error) => {
                tracing::warn!(%error, "could not read a thread for its tools");
                json!({
                    "name": "ProjectionStoreReadError",
                    "message": format!("Failed to read orchestration projection for thread {id}."),
                })
            }
        };
        Err(RpcError::Fail(json!({
            "_tag": "AgentToolsListError",
            "message": format!("Couldn't read thread {id}."),
            "cause": {
                "name": "OrchestratorProjectionError",
                "message": format!("Failed to load orchestration projection for thread {id}."),
                "cause": store,
            },
        })))
    }

    /// The thread's worktree, or its project's folder.
    async fn folder(&self, thread: Option<&Thread>, project: Option<&ProjectId>) -> Option<String> {
        if let Some(path) = thread.and_then(|thread| thread.worktree_path.as_ref()) {
            return Some(path.to_string());
        }
        let root = self.projects.get()?.workspace_root(project?).await;
        root.ok().flatten()
    }
}

/// The project's servers, switched off ones included.
fn servers(
    settings: &ServerSettings,
    project: Option<&str>,
    thread: Option<&ThreadToolOverrides>,
) -> Vec<AgentToolsMcpServer> {
    let own = project
        .and_then(|id| settings.project_settings_overrides.get(id))
        .and_then(|project| project.mcp_servers.as_ref());
    let switches = thread.and_then(|thread| thread.mcp_servers.as_ref());
    let mut list: Vec<AgentToolsMcpServer> = agent_tools::servers_of(settings, project)
        .into_iter()
        .filter_map(|(name, (settings_enabled, transport))| {
            let mut entries = own.into_iter().flatten();
            let entry = entries.find(|(other, _)| other.as_str() == name);
            let defined_by = match entry.is_some_and(|(_, entry)| entry.transport.is_some()) {
                true => AgentToolsMcpServerDefinedBy::Project,
                false => AgentToolsMcpServerDefinedBy::Settings,
            };
            let mut switches = switches.into_iter().flatten();
            let switch = switches.find(|(other, _)| other.as_str() == name);
            Some(AgentToolsMcpServer {
                name: name.to_owned().try_into().ok()?,
                summary: agent_tools::summary(transport),
                defined_by,
                settings_enabled,
                enabled: switch.map_or(settings_enabled, |(_, on)| *on),
            })
        })
        .collect();
    list.sort_by(|left, right| locale_compare(left.name.as_str(), right.name.as_str()));
    list
}

/// What the agents can load, one entry to a name however many of them have it.
fn skills(
    settings: &ServerSettings,
    project: Option<&str>,
    thread: Option<&ThreadToolOverrides>,
    providers: &[ProviderSnapshot],
    cwd: Option<&str>,
) -> Vec<AgentToolsSkill> {
    let off_in_settings = agent_tools::resolve(settings, project, None).disabled_skills;
    let off = agent_tools::resolve(settings, project, thread).disabled_skills;
    let is_off = |list: &[String], name: &str| {
        let name = name.to_lowercase();
        list.iter().any(|other| other.to_lowercase() == name)
    };
    let mut skills: IndexMap<String, AgentToolsSkill> = IndexMap::new();
    for provider in providers {
        let mut folders = provider.workspace_snapshots.iter().flatten();
        let folder = folders.find(|folder| Some(folder.cwd.as_str()) == cwd);
        let found = folder.map_or(&provider.skills, |folder| &folder.skills);
        for skill in found.iter().filter(|skill| skill.enabled) {
            let name = skill.name.as_str();
            let entry = skills
                .entry(name.to_lowercase())
                .or_insert_with(|| AgentToolsSkill {
                    name: name.to_owned(),
                    description: (skill.description.as_ref())
                        .and_then(Option::as_ref)
                        .map(ToString::to_string),
                    providers: Vec::new(),
                    settings_enabled: true,
                    enabled: true,
                });
            if !entry.providers.contains(&provider.instance_id) {
                entry.providers.push(provider.instance_id.clone());
            }
        }
    }
    let mut list: Vec<AgentToolsSkill> = skills.into_values().collect();
    for skill in &mut list {
        skill.settings_enabled = !is_off(&off_in_settings, &skill.name);
        skill.enabled = !is_off(&off, &skill.name);
    }
    list.sort_by(|left, right| locale_compare(&left.name, &right.name));
    list
}
