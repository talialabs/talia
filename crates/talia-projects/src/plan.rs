//! `planProjectCommand` (`v2/ProjectCommands.ts`): what one command does to
//! the project it names, decided from the rows read under the project's lock.

use serde::Serialize;
use serde_json::{Map, Value, json};
use talia_contracts::{
    ModelSelection, ProjectIconOverride, ProjectScript, ProjectTrackedFolder, ThreadEnvMode,
};

use crate::monogram;
use crate::rows::ProjectRow;

const MAX_SCRIPT_ID_LENGTH: usize = 24;

#[derive(Clone, Debug)]
pub(crate) enum Command {
    Create(Box<Create>),
    Update(Box<Update>),
    Delete,
}

#[derive(Clone, Debug)]
pub(crate) struct Create {
    pub title: String,
    pub workspace_root: String,
    pub default_model_selection: Option<ModelSelection>,
    pub scripts: Vec<ProjectScript>,
    pub tracked_folders: Vec<ProjectTrackedFolder>,
}

/// Absent fields stay as they are.
#[derive(Clone, Debug, Default)]
pub(crate) struct Update {
    pub title: Option<String>,
    pub workspace_root: Option<String>,
    pub default_model_selection: Option<Option<ModelSelection>>,
    pub default_thread_env_mode: Option<Option<ThreadEnvMode>>,
    pub auto_pull: Option<bool>,
    pub favicon_path: Option<Option<String>>,
    pub project_icon: Option<Option<ProjectIconOverride>>,
    pub scripts: Option<Vec<ProjectScript>>,
    pub tracked_folders: Option<Vec<ProjectTrackedFolder>>,
    pub pinned: Option<bool>,
    pub archived: Option<bool>,
}

impl Command {
    /// The name in the receipt.
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Create(_) => "project.create",
            Self::Update(_) => "project.meta.update",
            Self::Delete => "project.delete",
        }
    }

    /// The folder the command wants for the project.
    pub fn workspace_root(&self) -> Option<&str> {
        match self {
            Self::Create(create) => Some(&create.workspace_root),
            Self::Update(update) => update.workspace_root.as_deref(),
            Self::Delete => None,
        }
    }
}

/// A refusal, stored in the receipt as upstream writes it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Rejection {
    Invariant {
        command_type: String,
        detail: String,
    },
    MissingProject {
        command_type: String,
        project_id: String,
    },
    WorkspaceConflict {
        workspace_root: String,
        conflicting_project_id: String,
    },
}

impl Rejection {
    pub fn encode(&self) -> Result<String, serde_json::Error> {
        talia_json::to_string(&match self {
            Self::Invariant {
                command_type,
                detail,
            } => json!({
                "_tag": "ProjectCommandInvariantError",
                "commandType": command_type,
                "detail": detail,
            }),
            Self::MissingProject {
                command_type,
                project_id,
            } => json!({
                "_tag": "ProjectCommandMissingProjectError",
                "commandType": command_type,
                "projectId": project_id,
            }),
            Self::WorkspaceConflict {
                workspace_root,
                conflicting_project_id,
            } => json!({
                "_tag": "ProjectWorkspaceConflictError",
                "workspaceRoot": workspace_root,
                "conflictingProjectId": conflicting_project_id,
            }),
        })
    }

    /// `None` for a text that is not one of the three.
    pub fn decode(text: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(text).ok()?;
        let field = |key: &str| value[key].as_str().map(str::to_owned);
        match value["_tag"].as_str()? {
            "ProjectCommandInvariantError" => Some(Self::Invariant {
                command_type: field("commandType")?,
                detail: field("detail")?,
            }),
            "ProjectCommandMissingProjectError" => Some(Self::MissingProject {
                command_type: field("commandType")?,
                project_id: field("projectId")?,
            }),
            "ProjectWorkspaceConflictError" => Some(Self::WorkspaceConflict {
                workspace_root: field("workspaceRoot")?,
                conflicting_project_id: field("conflictingProjectId")?,
            }),
            _ => None,
        }
    }
}

/// The event a command commits.
pub(crate) struct Planned {
    pub event_type: &'static str,
    /// As stored: the keys in upstream's order, the absent ones left out.
    pub payload: Value,
    /// The row after the event, `None` when the event changes no row.
    pub row: Option<ProjectRow>,
}

/// `^[a-z0-9][a-z0-9-]*$` of at most 24 characters.
fn is_script_id(id: &str) -> bool {
    let alphanumeric = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    id.len() <= MAX_SCRIPT_ID_LENGTH
        && id.bytes().next().is_some_and(alphanumeric)
        && id.bytes().all(|c| alphanumeric(c) || c == b'-')
}

fn put<T: Serialize>(
    payload: &mut Map<String, Value>,
    key: &str,
    value: &T,
) -> Result<(), serde_json::Error> {
    payload.insert(key.to_owned(), talia_contracts::stored::to_value(value)?);
    Ok(())
}

/// The rows the decision reads.
pub(crate) struct State<'a> {
    pub project: Option<&'a ProjectRow>,
    pub workspace_owner: Option<&'a ProjectRow>,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum PlanError {
    #[error("rejected")]
    Rejected(Rejection),
    #[error("could not write the project event")]
    Encode(#[from] serde_json::Error),
}

pub(crate) fn plan(
    command: &Command,
    project_id: &str,
    state: &State<'_>,
    occurred_at: &str,
) -> Result<Planned, PlanError> {
    let invariant = |detail: String| {
        PlanError::Rejected(Rejection::Invariant {
            command_type: command.kind().to_owned(),
            detail,
        })
    };
    let missing = || {
        PlanError::Rejected(Rejection::MissingProject {
            command_type: command.kind().to_owned(),
            project_id: project_id.to_owned(),
        })
    };
    let available = |root: &str| match state.workspace_owner {
        Some(owner) if owner.project_id != project_id => {
            Err(PlanError::Rejected(Rejection::WorkspaceConflict {
                workspace_root: root.to_owned(),
                conflicting_project_id: owner.project_id.clone(),
            }))
        }
        _ => Ok(()),
    };
    let script_ids = |scripts: &[ProjectScript], existing: &[ProjectScript]| match scripts
        .iter()
        .find(|script| {
            !existing.iter().any(|known| known.id == script.id) && !is_script_id(&script.id)
        }) {
        None => Ok(()),
        Some(script) => Err(invariant(format!(
            "Script IDs must be 1-{MAX_SCRIPT_ID_LENGTH} lowercase letters, digits or hyphens, \
             starting with a letter or digit (got {} characters).",
            script.id.encode_utf16().count()
        ))),
    };
    let active = state.project.filter(|row| row.deleted_at.is_none());
    let mut payload = Map::new();
    payload.insert("projectId".to_owned(), project_id.into());

    match command {
        Command::Create(create) => {
            if state.project.is_some() {
                return Err(invariant(format!(
                    "Project '{project_id}' already exists and cannot be created twice."
                )));
            }
            script_ids(&create.scripts, &[])?;
            available(&create.workspace_root)?;
            put(&mut payload, "title", &create.title)?;
            put(&mut payload, "workspaceRoot", &create.workspace_root)?;
            put(
                &mut payload,
                "defaultModelSelection",
                &create.default_model_selection,
            )?;
            payload.insert("faviconPath".to_owned(), Value::Null);
            payload.insert("projectIcon".to_owned(), Value::Null);
            put(&mut payload, "scripts", &create.scripts)?;
            if !create.tracked_folders.is_empty() {
                put(&mut payload, "trackedFolders", &create.tracked_folders)?;
            }
            put(&mut payload, "createdAt", &occurred_at)?;
            put(&mut payload, "updatedAt", &occurred_at)?;
            Ok(Planned {
                event_type: "project.created",
                payload: payload.into(),
                row: Some(ProjectRow {
                    project_id: project_id.to_owned(),
                    title: create.title.clone(),
                    has_custom_title: false,
                    workspace_root: create.workspace_root.clone(),
                    default_model_selection: create.default_model_selection.clone(),
                    default_thread_env_mode: None,
                    auto_pull: false,
                    favicon_path: None,
                    project_icon: None,
                    scripts: create.scripts.clone(),
                    tracked_folders: create.tracked_folders.clone(),
                    pinned_at: None,
                    archived_at: None,
                    created_at: occurred_at.to_owned(),
                    updated_at: occurred_at.to_owned(),
                    deleted_at: None,
                }),
            })
        }
        Command::Update(update) => {
            let project = active.ok_or_else(missing)?;
            if let Some(Some(ProjectIconOverride::Monogram(icon))) = &update.project_icon
                && monogram::count_graphemes(&icon.text) > 2
            {
                return Err(invariant(
                    "Project monograms must contain at most two characters.".to_owned(),
                ));
            }
            // Persisted invalid ids may be edited or removed, new ones may not appear.
            if let Some(scripts) = &update.scripts {
                script_ids(scripts, &project.scripts)?;
            }
            if let Some(root) = &update.workspace_root {
                available(root)?;
            }
            let mut row = project.clone();
            if let Some(title) = &update.title {
                put(&mut payload, "title", title)?;
                row.title.clone_from(title);
                row.has_custom_title = true;
            }
            if let Some(root) = &update.workspace_root {
                put(&mut payload, "workspaceRoot", root)?;
                row.workspace_root.clone_from(root);
            }
            if let Some(selection) = &update.default_model_selection {
                put(&mut payload, "defaultModelSelection", selection)?;
                row.default_model_selection.clone_from(selection);
            }
            if let Some(mode) = update.default_thread_env_mode {
                put(&mut payload, "defaultThreadEnvMode", &mode)?;
                row.default_thread_env_mode = mode;
            }
            if let Some(auto_pull) = update.auto_pull {
                put(&mut payload, "autoPull", &auto_pull)?;
                row.auto_pull = auto_pull;
            }
            if let Some(path) = &update.favicon_path {
                put(&mut payload, "faviconPath", path)?;
                row.favicon_path.clone_from(path);
            }
            if let Some(icon) = &update.project_icon {
                put(&mut payload, "projectIcon", icon)?;
                row.project_icon.clone_from(icon);
            }
            if let Some(scripts) = &update.scripts {
                put(&mut payload, "scripts", scripts)?;
                row.scripts.clone_from(scripts);
            }
            if let Some(folders) = &update.tracked_folders {
                put(&mut payload, "trackedFolders", folders)?;
                row.tracked_folders.clone_from(folders);
            }
            // Repeating a pin or archive keeps the original time.
            let stamp = |on: bool, since: &Option<String>| {
                on.then(|| since.clone().unwrap_or_else(|| occurred_at.to_owned()))
            };
            if let Some(pinned) = update.pinned {
                row.pinned_at = stamp(pinned, &project.pinned_at);
                put(&mut payload, "pinnedAt", &row.pinned_at)?;
            }
            if let Some(archived) = update.archived {
                row.archived_at = stamp(archived, &project.archived_at);
                put(&mut payload, "archivedAt", &row.archived_at)?;
            }
            put(&mut payload, "updatedAt", &occurred_at)?;
            occurred_at.clone_into(&mut row.updated_at);
            Ok(Planned {
                event_type: "project.meta-updated",
                payload: payload.into(),
                row: Some(row),
            })
        }
        Command::Delete => {
            // The project's threads were deleted before this event commits.
            let project = active.ok_or_else(missing)?;
            put(&mut payload, "deletedAt", &occurred_at)?;
            let mut row = project.clone();
            row.deleted_at = Some(occurred_at.to_owned());
            occurred_at.clone_into(&mut row.updated_at);
            Ok(Planned {
                event_type: "project.deleted",
                payload: payload.into(),
                row: Some(row),
            })
        }
    }
}
