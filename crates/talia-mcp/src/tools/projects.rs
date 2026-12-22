//! `t3_project_list`, `_read`, `_create`, `_update`, `_delete` and `_clone`
//! (`toolkits/project`). A linked environment finds its own project in the
//! list by the repository, so every row names it.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_app::{Registry, Want};
use talia_contracts::{Project, ServerSettings};
use talia_kernel::{ProjectActions, ProjectFolders, RepositoryCloner, ScratchFolders};
use talia_model::ProjectId;

use super::access::{Services, unavailable};
use super::output;
use super::routed::{Check, add_routed};
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput};

const NAME: &str = "t3_project_list";
const DEFAULT_LIMIT: u64 = 20;
const MAX_LIMIT: u64 = 100;

struct List {
    services: Arc<Services>,
    projects: Want<dyn ProjectFolders>,
}

/// The project as the settings have it, which hold more of it than its row
/// (`withSavedProjectSettings`).
fn saved(settings: &ServerSettings, project: &Project) -> Value {
    let mut row = serde_json::to_value(project).unwrap_or_default();
    let mut overrides = settings.project_settings_overrides.iter();
    let own = overrides.find(|(id, _)| id.as_str() == project.id.as_str());
    let own = own.map(|(_, own)| own);
    let folded = settings.project_settings_folded;

    let model = own.and_then(|own| own.default_model_selection.clone());
    let model = model.unwrap_or_else(|| {
        let stored = project.default_model_selection.clone();
        stored.filter(|_| !folded)
    });
    row["defaultModelSelection"] = json!(model);

    let scripts = own.and_then(|own| own.default_project_scripts.clone());
    row["scripts"] = json!(scripts.unwrap_or_else(|| {
        let mut older = settings.project_script_overrides.iter();
        let older = older.find(|(id, _)| id.as_str() == project.id.as_str());
        match older.map(|(_, scripts)| scripts) {
            _ if folded => settings.default_project_scripts.clone(),
            Some(Some(scripts)) => scripts.clone(),
            None if !project.scripts.is_empty() => project.scripts.clone(),
            _ => settings.default_project_scripts.clone(),
        }
    }));

    let pull = own.and_then(|own| own.default_auto_pull);
    row["autoPull"] = json!(pull.unwrap_or(settings.default_auto_pull));
    row
}

#[async_trait]
impl Tool for List {
    fn is_available(&self) -> bool {
        self.projects.get().is_some()
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        self.services.caller(&call.caller).await?;
        let projects = self.projects.get();
        let projects = projects.ok_or_else(|| unavailable("no projects"))?;
        let settings = self.services.settings.get();
        let settings = settings.ok_or_else(|| unavailable("no settings"))?;
        let number = |key: &str| call.arguments.get(key).and_then(Value::as_u64);
        let cursor = number("cursor").unwrap_or(0);
        let limit = number("limit").unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
        let size = |number: u64| usize::try_from(number).unwrap_or(usize::MAX);
        let page = projects.page(size(cursor), size(limit)).await;
        let (page, next) = page.map_err(unavailable)?;
        let settings = settings.current();
        let rows: Vec<Value> = page.iter().map(|it| saved(&settings, it)).collect();
        let result = json!({ "projects": rows, "nextCursor": next });
        Ok(output(NAME, &result))
    }
}

#[derive(Clone, Copy)]
enum Act {
    Read,
    Create,
    Update,
    Delete,
    Clone,
}

impl Act {
    const fn tool(self) -> &'static str {
        match self {
            Self::Read => "t3_project_read",
            Self::Create => "t3_project_create",
            Self::Update => "t3_project_update",
            Self::Delete => "t3_project_delete",
            Self::Clone => "t3_project_clone",
        }
    }

    const fn check(self) -> Check {
        match self {
            Self::Read => Check::Reads,
            // Adding a project leaves everything here as it was.
            Self::Create | Self::Clone => Check::Environment,
            Self::Update | Self::Delete => Check::Existing,
        }
    }
}

struct One {
    act: Act,
    services: Arc<Services>,
    actions: Want<dyn ProjectActions>,
    scratch: Want<dyn ScratchFolders>,
    cloner: Want<dyn RepositoryCloner>,
}

fn invalid(message: impl Into<String>) -> ToolError {
    ToolError::orchestrator("invalid_request", message)
}

fn not_found() -> ToolError {
    invalid("The project was not found.")
}

/// Whether an argument carries anything.
fn given(arguments: &Map<String, Value>, key: &str) -> bool {
    match arguments.get(key) {
        None | Some(Value::Null) => false,
        Some(Value::Array(items)) => !items.is_empty(),
        Some(_) => true,
    }
}

fn project_id(arguments: &Map<String, Value>) -> Result<ProjectId, ToolError> {
    let id = arguments.get("projectId").and_then(Value::as_str);
    ProjectId::new(id.unwrap_or_default()).map_err(|_| not_found())
}

impl One {
    fn actions(&self) -> Result<Arc<dyn ProjectActions>, ToolError> {
        let actions = self.actions.get().cloned();
        actions.ok_or_else(|| unavailable("no projects"))
    }

    fn with_settings(&self, project: &Project) -> Result<Value, ToolError> {
        let settings = self.services.settings.get();
        let settings = settings.ok_or_else(|| unavailable("no settings"))?;
        Ok(saved(&settings.current(), project))
    }

    async fn run_command(
        &self,
        kind: &str,
        command_id: String,
        mut command: Map<String, Value>,
    ) -> Result<Project, ToolError> {
        command.insert("type".into(), kind.into());
        command.insert("commandId".into(), command_id.into());
        let done = self.actions()?.mutate(command.into()).await;
        done.map_err(|told| told.map_or_else(|| unavailable(kind), invalid))
    }

    async fn create(&self, mut arguments: Map<String, Value>) -> Result<Value, ToolError> {
        let model = given(&arguments, "defaultModelSelection");
        if !given(&arguments, "workspaceRoot") {
            // Only updates record model defaults, and a project made from its
            // title has nothing else to take.
            let more = ["scripts", "trackedFolders"];
            if model
                || more.iter().any(|key| given(&arguments, key))
                || arguments.contains_key("createWorkspaceRootIfMissing")
            {
                return Err(invalid(
                    "A project started from its title takes only a title; set scripts or defaultModelSelection afterwards with t3_project_update.",
                ));
            }
            let title = arguments.get("title").and_then(Value::as_str);
            let actions = self.actions()?;
            let made = actions.create_named(title.unwrap_or_default());
            let (project, commit_error) = made
                .await
                .map_err(|told| ToolError::orchestrator("orchestration_error", told))?;
            let mut result = self.with_settings(&project)?;
            if let Some(why) = commit_error {
                result["commitError"] = why.into();
            }
            return Ok(result);
        }
        if model {
            return Err(invalid(
                "Creating a project does not set its default model; set defaultModelSelection afterwards with t3_project_update.",
            ));
        }
        arguments.shift_remove("defaultModelSelection");
        let command_id = self.services.new_command_id();
        arguments.insert("projectId".into(), command_id.clone().into());
        let made = self.run_command("project.create", command_id, arguments);
        self.with_settings(&made.await?)
    }

    async fn result(&self, arguments: Map<String, Value>) -> Result<Value, ToolError> {
        match self.act {
            Act::Read => {
                let id = project_id(&arguments)?;
                let found = self.actions()?.read(&id).await.map_err(unavailable)?;
                self.with_settings(&found.ok_or_else(not_found)?)
            }
            Act::Create => self.create(arguments).await,
            Act::Update => {
                let command_id = self.services.new_command_id();
                let updated = self.run_command("project.update", command_id, arguments);
                self.with_settings(&updated.await?)
            }
            Act::Delete => {
                let id = project_id(&arguments)?;
                if let Some(scratch) = self.scratch.get()
                    && scratch.is_scratch_project(&id).await
                {
                    return Err(invalid(
                        "\"No project\" is the built-in scratch project and cannot be deleted through MCP. The user can remove it in Settings.",
                    ));
                }
                let command_id = self.services.new_command_id();
                let deleted = self.run_command("project.delete", command_id, arguments);
                serde_json::to_value(deleted.await?).map_err(unavailable)
            }
            Act::Clone => {
                let cloner = self.cloner.get();
                let cloner = cloner.ok_or_else(|| unavailable("nothing clones"))?;
                let done = cloner.clone_repository(&arguments.into()).await;
                done.map_err(|error| match error["detail"].as_str() {
                    Some(detail) => ToolError::orchestrator("orchestration_error", detail),
                    None => unavailable(error),
                })
            }
        }
    }
}

#[async_trait]
impl Tool for One {
    fn is_available(&self) -> bool {
        match self.act {
            Act::Clone => self.cloner.get().is_some(),
            _ => self.actions.get().is_some(),
        }
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        // What writes was checked on the way here.
        if let Act::Read = self.act {
            self.services.caller(&call.caller).await?;
        }
        let result = self.result(call.arguments).await?;
        Ok(output(self.act.tool(), &result))
    }
}

pub(super) fn register(app: &mut Registry, services: &Arc<Services>) {
    let list = List {
        services: Arc::clone(services),
        projects: app.wants(),
    };
    add_routed(app, services, NAME, Check::Reads, list);
    for act in [Act::Read, Act::Create, Act::Update, Act::Delete, Act::Clone] {
        let one = One {
            act,
            services: Arc::clone(services),
            actions: app.wants(),
            scratch: app.wants(),
            cloner: app.wants(),
        };
        add_routed(app, services, act.tool(), act.check(), one);
    }
}
