//! What two migrations read from upstream's old tables
//! (`serverSettings.ts:1176-1230`), and the projects for the sweep of their
//! settings.

use talia_store::rusqlite::{self, Row};
use talia_store::{FromRow, Query as _, Store};

use crate::migrate::{ProjectRow, ProviderUse};

impl FromRow for ProviderUse {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            provider_name: row.get(0)?,
            provider_instance_id: row.get(1)?,
        })
    }
}

impl FromRow for ProjectRow {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            project_id: row.get(0)?,
            default_model_selection: row.get(1)?,
            default_thread_env_mode: row.get(2)?,
            auto_pull: row.get::<_, i64>(3)? == 1,
            scripts: row.get(4)?,
        })
    }
}

/// The rows the migrations of one load may need.
#[derive(Default)]
pub(crate) struct Rows {
    pub history: Vec<ProviderUse>,
    pub projects: Vec<ProjectRow>,
}

pub(crate) async fn read(store: &Store) -> Result<Rows, talia_store::Error> {
    store
        .read(|connection| {
            let history = connection.all(
                "SELECT DISTINCT provider_name, provider_instance_id FROM projection_thread_sessions
                 WHERE provider_name IN ('cursor', 'opencode')
                 UNION
                 SELECT DISTINCT provider_name, provider_instance_id FROM provider_session_runtime
                 WHERE provider_name IN ('cursor', 'opencode')",
                [],
            )?;
            let projects = connection.all(
                "SELECT project_id, default_model_selection_json, default_thread_env_mode,
                        auto_pull, scripts_json
                 FROM projection_projects
                 WHERE deleted_at IS NULL",
                [],
            )?;
            Ok::<_, talia_store::Error>(Rows { history, projects })
        })
        .await
}

/// Every project's id, and whether it is deleted.
pub(crate) async fn projects(store: &Store) -> Result<Vec<(String, bool)>, talia_store::Error> {
    store
        .read(|connection| {
            let projects = connection.all(
                "SELECT project_id, deleted_at IS NOT NULL FROM projection_projects",
                [],
            )?;
            Ok::<_, talia_store::Error>(
                projects
                    .into_iter()
                    .map(|Listed(id, deleted)| (id, deleted))
                    .collect(),
            )
        })
        .await
}

struct Listed(String, bool);

impl FromRow for Listed {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self(row.get(0)?, row.get(1)?))
    }
}
