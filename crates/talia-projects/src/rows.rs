//! The `projection_projects` table (`v2/ProjectStore.ts`).

use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_contracts::{
    ModelSelection, NonBlankString, OrchestrationProjectShell, ProjectIconOverride, ProjectId,
    ProjectScript, ProjectTrackedFolder, ThreadEnvMode, TrimmedNonEmptyString,
};
use talia_contracts_rpc::Project;
use talia_store::rusqlite::types::Type;
use talia_store::rusqlite::{self, Connection, Row, params};
use talia_store::{FromRow, Query};

/// One row, active or deleted.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectRow {
    pub project_id: String,
    pub title: String,
    pub has_custom_title: bool,
    pub workspace_root: String,
    pub default_model_selection: Option<ModelSelection>,
    pub default_thread_env_mode: Option<ThreadEnvMode>,
    pub auto_pull: bool,
    pub favicon_path: Option<String>,
    pub project_icon: Option<ProjectIconOverride>,
    pub scripts: Vec<ProjectScript>,
    pub tracked_folders: Vec<ProjectTrackedFolder>,
    pub pinned_at: Option<String>,
    pub archived_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub deleted_at: Option<String>,
}

fn invalid(column: usize, error: serde_json::Error) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(column, Type::Text, Box::new(error))
}

fn value_of(row: &Row<'_>, column: usize) -> rusqlite::Result<Option<Value>> {
    let Some(text) = row.get::<_, Option<String>>(column)? else {
        return Ok(None);
    };
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|error| invalid(column, error))
}

fn decode<T: DeserializeOwned>(column: usize, value: Value) -> rusqlite::Result<T> {
    serde_json::from_value(value).map_err(|error| invalid(column, error))
}

fn optional<T: DeserializeOwned>(row: &Row<'_>, column: usize) -> rusqlite::Result<Option<T>> {
    value_of(row, column)?
        .map(|value| decode(column, value))
        .transpose()
}

fn list<T: DeserializeOwned>(row: &Row<'_>, column: usize) -> rusqlite::Result<Vec<T>> {
    Ok(optional(row, column)?.unwrap_or_default())
}

/// `StoredProjectIcon`: a monogram was once stored as a lucide icon with the
/// text beside it.
fn from_legacy_monogram(mut icon: Value) -> Value {
    if icon["kind"] == "lucide" {
        let text = ["monogramText", "monogram"]
            .iter()
            .find_map(|key| icon.get(*key).filter(|text| !text.is_null()));
        if let Some(text) = text.cloned() {
            return json!({ "kind": "monogram", "text": text, "color": icon["color"].take() });
        }
    }
    icon
}

impl FromRow for ProjectRow {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        let env_mode: Option<String> = row.get(5)?;
        Ok(Self {
            project_id: row.get(0)?,
            title: row.get(1)?,
            has_custom_title: row.get(2)?,
            workspace_root: row.get(3)?,
            default_model_selection: optional(row, 4)?,
            default_thread_env_mode: env_mode
                .map(|mode| decode(5, Value::String(mode)))
                .transpose()?,
            auto_pull: row.get(6)?,
            favicon_path: row.get(7)?,
            project_icon: value_of(row, 8)?
                .map(|icon| decode(8, from_legacy_monogram(icon)))
                .transpose()?,
            scripts: list(row, 9)?,
            tracked_folders: list(row, 10)?,
            pinned_at: row.get(11)?,
            archived_at: row.get(12)?,
            created_at: row.get(13)?,
            updated_at: row.get(14)?,
            deleted_at: row.get(15)?,
        })
    }
}

macro_rules! select {
    ($condition:literal) => {
        concat!(
            "SELECT project_id, title, has_custom_title, workspace_root, \
             default_model_selection_json, default_thread_env_mode, auto_pull, favicon_path, \
             project_icon_json, scripts_json, tracked_folders_json, pinned_at, archived_at, \
             created_at, updated_at, deleted_at FROM projection_projects WHERE ",
            $condition,
            " ORDER BY created_at ASC, project_id ASC"
        )
    };
}

pub(crate) fn get(conn: &Connection, project_id: &str) -> talia_store::Result<Option<ProjectRow>> {
    conn.first(select!("project_id = ?1"), [project_id])
}

/// Every project that was not deleted, oldest first.
pub(crate) fn active(conn: &Connection) -> talia_store::Result<Vec<ProjectRow>> {
    conn.all(select!("deleted_at IS NULL"), [])
}

/// Roots match by exact string; callers normalize before asking.
pub(crate) fn active_by_workspace_root(
    conn: &Connection,
    workspace_root: &str,
) -> talia_store::Result<Option<ProjectRow>> {
    conn.first(
        select!("deleted_at IS NULL AND workspace_root = ?1"),
        [workspace_root],
    )
}

/// Whether any project, a deleted one too, has this folder.
pub(crate) fn any_by_workspace_root(
    conn: &Connection,
    workspace_root: &str,
) -> talia_store::Result<bool> {
    let row: Option<ProjectRow> = conn.first(select!("workspace_root = ?1"), [workspace_root])?;
    Ok(row.is_some())
}

/// A value as upstream writes it into a JSON column.
fn column<T: serde::Serialize>(value: &T) -> Result<String, rusqlite::Error> {
    talia_contracts::stored::to_value(value)
        .and_then(|value| talia_json::to_string(&value))
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))
}

/// `upsertRow`: a custom title survives a write that has none.
pub(crate) fn upsert(conn: &Connection, row: &ProjectRow) -> talia_store::Result<()> {
    let model = row
        .default_model_selection
        .as_ref()
        .map(column)
        .transpose()?;
    let icon = row.project_icon.as_ref().map(column).transpose()?;
    let env_mode = row.default_thread_env_mode.map(|mode| mode.as_str());
    conn.run(
        "INSERT INTO projection_projects (
           project_id, title, has_custom_title, workspace_root, default_model_selection_json,
           default_thread_env_mode, auto_pull, favicon_path, project_icon_json, scripts_json,
           tracked_folders_json, pinned_at, archived_at, created_at, updated_at, deleted_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
         ON CONFLICT (project_id) DO UPDATE SET
           title = CASE
             WHEN projection_projects.has_custom_title = 1 AND excluded.has_custom_title = 0
               THEN projection_projects.title
             ELSE excluded.title
           END,
           has_custom_title = MAX(projection_projects.has_custom_title, excluded.has_custom_title),
           workspace_root = excluded.workspace_root,
           default_model_selection_json = excluded.default_model_selection_json,
           default_thread_env_mode = excluded.default_thread_env_mode,
           auto_pull = excluded.auto_pull,
           favicon_path = excluded.favicon_path,
           project_icon_json = excluded.project_icon_json,
           scripts_json = excluded.scripts_json,
           tracked_folders_json = excluded.tracked_folders_json,
           pinned_at = excluded.pinned_at,
           archived_at = excluded.archived_at,
           created_at = excluded.created_at,
           updated_at = excluded.updated_at,
           deleted_at = excluded.deleted_at",
        params![
            row.project_id,
            row.title,
            row.has_custom_title,
            row.workspace_root,
            model,
            env_mode,
            row.auto_pull,
            row.favicon_path,
            icon,
            column(&row.scripts)?,
            column(&row.tracked_folders)?,
            row.pinned_at,
            row.archived_at,
            row.created_at,
            row.updated_at,
            row.deleted_at,
        ],
    )?;
    Ok(())
}

/// The two records clients see of a row. Neither has a repository identity or a
/// found favicon: talia does not enrich projects yet.
struct Fields {
    id: ProjectId,
    title: TrimmedNonEmptyString,
    workspace_root: TrimmedNonEmptyString,
    favicon_path: Option<NonBlankString>,
}

impl ProjectRow {
    fn fields(&self) -> Result<Fields, talia_contracts::BlankStringError> {
        Ok(Fields {
            id: ProjectId::new(self.project_id.as_str())?,
            title: TrimmedNonEmptyString::new(self.title.as_str())?,
            workspace_root: TrimmedNonEmptyString::new(self.workspace_root.as_str())?,
            favicon_path: self
                .favicon_path
                .as_deref()
                .map(NonBlankString::new)
                .transpose()?,
        })
    }

    /// The project part of the shell (`toShell`).
    pub fn to_shell(&self) -> Result<OrchestrationProjectShell, RowError> {
        let fields = self.fields()?;
        Ok(OrchestrationProjectShell {
            id: fields.id,
            title: fields.title,
            has_custom_title: Some(Some(self.has_custom_title)),
            workspace_root: fields.workspace_root,
            repository_identity: Some(None),
            default_model_selection: self.default_model_selection.clone(),
            default_thread_env_mode: Some(self.default_thread_env_mode),
            auto_pull: Some(Some(self.auto_pull)),
            favicon_path: Some(fields.favicon_path),
            project_icon: Some(self.received_icon()?),
            scripts: self.scripts.clone(),
            tracked_folders: Some(Some(self.tracked_folders.clone())),
            pinned_at: Some(self.pinned_at.clone()),
            archived_at: Some(self.archived_at.clone()),
            created_at: self.created_at.clone(),
            updated_at: self.updated_at.clone(),
        })
    }

    /// The answer of `projects.mutate` (`toProject`).
    pub fn to_project(&self) -> Result<Project, RowError> {
        let fields = self.fields()?;
        Ok(Project {
            id: fields.id,
            title: fields.title,
            workspace_root: fields.workspace_root,
            repository_identity: Some(None),
            favicon_path: Some(fields.favicon_path),
            project_icon: Some(self.received_icon()?),
            default_model_selection: self.default_model_selection.clone(),
            default_thread_env_mode: Some(self.default_thread_env_mode),
            auto_pull: Some(Some(self.auto_pull)),
            scripts: self.scripts.clone(),
            tracked_folders: Some(Some(self.tracked_folders.clone())),
            pinned_at: Some(self.pinned_at.clone()),
            archived_at: Some(self.archived_at.clone()),
            created_at: self.created_at.clone(),
            updated_at: self.updated_at.clone(),
            deleted_at: self.deleted_at.clone(),
        })
    }

    fn received_icon<T: DeserializeOwned>(&self) -> Result<Option<T>, RowError> {
        self.project_icon
            .as_ref()
            .map(|icon| serde_json::from_value(serde_json::to_value(icon)?))
            .transpose()
            .map_err(RowError::Icon)
    }
}

/// A stored row that cannot be sent.
#[derive(Debug, thiserror::Error)]
pub enum RowError {
    #[error("a stored project has a blank field")]
    Blank(#[from] talia_contracts::BlankStringError),
    #[error("a stored project icon cannot be sent")]
    Icon(#[source] serde_json::Error),
}
