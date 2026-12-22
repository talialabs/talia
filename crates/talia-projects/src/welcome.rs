//! What the first client is told to open (`resolveAutoBootstrapWelcomeTargets`,
//! `serverRuntimeStartup.ts`): the project of the folder and its thread, which a
//! project without one gets.

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_app::WelcomeTargets;
use talia_contracts::OrchestrationV2ThreadLaunchInput;
use talia_kernel::{ServerLaunches, SettingsReader};
use talia_store::rusqlite::{Connection, OptionalExtension as _};

use crate::Projects;
use crate::service::Bootstrapped;

/// The model of a thread when no setting names one (`DEFAULT_MODEL`).
const DEFAULT_MODEL: &str = "gpt-6.3-astra";

/// Told in the lifecycle `welcome`, once [`Welcome::open`] has found it.
#[derive(Default)]
pub(crate) struct Welcome(OnceLock<Map<String, Value>>);

#[async_trait]
impl WelcomeTargets for Welcome {
    async fn targets(&self) -> Map<String, Value> {
        self.0.get().cloned().unwrap_or_default()
    }
}

/// The oldest thread of the project that the sidebar lists
/// (`findWelcomeThreadId`).
fn listed_thread(conn: &Connection, project_id: &str) -> talia_store::Result<Option<String>> {
    let sql = "SELECT thread_id FROM orchestration_v2_projection_threads \
         WHERE project_id = ?1 AND deleted_at IS NULL AND archived_at IS NULL \
         AND json_extract(payload_json, '$.lineage.relationshipToParent') IS NOT 'subagent' \
         AND json_extract(payload_json, '$.lineage.sideChat') IS NOT 1 \
         ORDER BY updated_at, thread_id LIMIT 1";
    let found = conn.query_row(sql, [project_id], |row| row.get(0));
    Ok(found.optional()?)
}

impl Welcome {
    /// Keeps what the client is to open. Nothing here stops the server from
    /// starting: without a thread the project alone is named.
    pub(crate) async fn open(
        &self,
        projects: &Arc<Projects>,
        done: &Bootstrapped,
        settings: Option<&Arc<dyn SettingsReader>>,
        launches: Option<&Arc<dyn ServerLaunches>>,
    ) {
        let project_id = done.project.project_id.clone();
        let id = project_id.clone();
        let existing = projects
            .store()
            .read(move |conn| listed_thread(conn, &id))
            .await;
        let thread = match existing {
            Ok(Some(thread)) => Some((thread, false)),
            Ok(None) => match launch(projects, done, settings, launches).await {
                Ok(thread) => Some((thread, true)),
                Err(error) => {
                    tracing::warn!(%project_id, %error, "Failed to launch bootstrap thread");
                    None
                }
            },
            Err(error) => {
                tracing::warn!(%project_id, %error, "Failed to look for a thread to open");
                return;
            }
        };
        let mut targets = Map::new();
        targets.insert("bootstrapProjectId".to_owned(), project_id.into());
        targets.insert("bootstrapProjectCreated".to_owned(), done.created.into());
        if let Some((thread, created)) = thread {
            targets.insert("bootstrapThreadId".to_owned(), thread.into());
            targets.insert("bootstrapThreadCreated".to_owned(), created.into());
        }
        // Found once, as the server starts.
        let _first = self.0.set(targets);
    }
}

/// A new thread in the project's own folder, with the model and the mode the
/// settings give the project.
async fn launch(
    projects: &Projects,
    done: &Bootstrapped,
    settings: Option<&Arc<dyn SettingsReader>>,
    launches: Option<&Arc<dyn ServerLaunches>>,
) -> Result<String, String> {
    let launches = launches.ok_or("threads cannot be launched on this server")?;
    let settings = settings.ok_or("the settings are not available")?.current();
    let project = &done.project;
    let own = settings
        .project_settings_overrides
        .get(project.project_id.as_str());
    // A project from before its settings moved into the settings file keeps its model in its row.
    let legacy = (!settings.project_settings_folded)
        .then(|| project.default_model_selection.clone())
        .flatten();
    let selection = own
        .and_then(|own| own.default_model_selection.clone())
        .unwrap_or_else(|| {
            legacy
                .map(Some)
                .unwrap_or_else(|| settings.default_model_selection.clone())
        });
    let selection = match selection {
        Some(selection) => json!(selection),
        None => json!({ "instanceId": "codex", "model": DEFAULT_MODEL }),
    };
    let mode = own
        .and_then(|own| own.default_runtime_mode)
        .unwrap_or(settings.default_runtime_mode);
    let input = json!({
        "commandId": projects.env().uuids.v4(),
        "projectId": project.project_id,
        "title": "New thread",
        "modelSelection": selection,
        "runtimeMode": mode,
        "interactionMode": "default",
        "workspaceStrategy": { "type": "root" },
        "creationSource": "server",
    });
    let input: OrchestrationV2ThreadLaunchInput =
        serde_json::from_value(input).map_err(|error| error.to_string())?;
    let thread = launches.launch_for_system(input).await?;
    Ok(thread.as_str().to_owned())
}
