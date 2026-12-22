//! `t3_project_list` (`toolkits/project`). A linked environment finds its own
//! project here by the repository, so every row names it.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Registry, Want};
use talia_contracts::{Project, ServerSettings};
use talia_kernel::ProjectFolders;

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

pub(super) fn register(app: &mut Registry, services: &Arc<Services>) {
    let list = List {
        services: Arc::clone(services),
        projects: app.wants(),
    };
    add_routed(app, services, NAME, Check::Reads, list);
}
