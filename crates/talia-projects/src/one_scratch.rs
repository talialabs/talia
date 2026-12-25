//! One "No project" after an import. A home that was imported before the import
//! gave that project the folder of its new server has two: the imported one, with
//! the threads, in the other server's `scratch`, and one that this server made
//! because it knows its own only by the folder. The imported one takes the
//! threads of the other and its folder. What the threads work in stays where it is.

use std::path::Path;

use serde_json::json;
use talia_contracts::{NonBlankString, ProjectTrackedFolder};
use talia_kernel::{EventSink, ImportedWork, ReadError, Reads, SinkError, Write};
use talia_model::{EventBody, EventDraft, ProjectId, ThreadId};
use talia_prims::DateTimeUtc;
use talia_store::rusqlite::{self, Connection, Row, params};
use talia_store::{FromRow, Query, WriteTx};

use crate::log::{self, NewEvent};
use crate::managed::{Managed, real_path};
use crate::plan::{self, Command, PlanError, State, Update};
use crate::rows::{self, ProjectRow};
use crate::{folders, paths};

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error(transparent)]
    Store(#[from] talia_store::Error),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] talia_json::Error),
    #[error(transparent)]
    Encode(#[from] serde_json::Error),
    #[error(transparent)]
    Plan(#[from] PlanError),
    #[error(transparent)]
    Read(#[from] ReadError),
    #[error(transparent)]
    Sink(#[from] SinkError),
    #[error(transparent)]
    Id(#[from] talia_contracts::BlankStringError),
    #[error("could not make the folder of No project")]
    Folder(#[source] std::io::Error),
    #[error("a thread could not be moved to the imported No project")]
    Left,
}

fn millis(time: &str) -> Option<i64> {
    DateTimeUtc::parse(time).map(DateTimeUtc::millis)
}

struct Text(String);

impl FromRow for Text {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        row.get(0).map(Self)
    }
}

/// The threads that have to change before the projects do: those of `other`, and
/// those of `imported` that work in the project's own folder, which is about to
/// be another one.
fn threads(
    conn: &Connection,
    imported: &str,
    other: Option<&str>,
) -> talia_store::Result<Vec<String>> {
    let found: Vec<Text> = conn.all(
        "SELECT thread_id FROM orchestration_v2_projection_threads
         WHERE deleted_at IS NULL AND (project_id = ?2 OR (project_id = ?1 AND
           CASE WHEN json_valid(payload_json) THEN payload_json ->> '$.worktreePath' END IS NULL))
         ORDER BY created_at, thread_id",
        params![imported, other],
    )?;
    Ok(found.into_iter().map(|id| id.0).collect())
}

/// Leaves one "No project", if there is one that came with an import. Asked at
/// the start, before any command is taken; one that was stopped goes on at the next.
pub(crate) async fn merge(
    managed: &Managed,
    imported: &dyn ImportedWork,
    reads: &dyn Reads,
    sink: &dyn EventSink,
) -> Result<(), Error> {
    let (Some(home), Some(at)) = (imported.home(), imported.imported_at()) else {
        return Ok(());
    };
    let Some(root) = managed.scratch_root().await else {
        return Ok(());
    };
    let projects = managed.projects();
    let store = projects.store();
    let active = store.read(rows::active).await?;
    let theirs = home.join("scratch").to_string_lossy().into_owned();
    let Some(old) = find(&active, &theirs).await else {
        return Ok(());
    };
    let other = find(&active, &root).await;
    // A project that a person made of that folder later is theirs, and one of
    // this server's that came with the import was given its folder by it.
    let Some(at) = millis(&at.to_string()) else {
        return Ok(());
    };
    let before = |row: &ProjectRow| millis(&row.created_at).map(|made| made < at);
    if before(old) != Some(true) || other.is_some_and(|other| before(other) != Some(false)) {
        return Ok(());
    }
    // A thread without a folder of its own works in that of its project.
    let own = |project: &str| match other {
        Some(other) if other.project_id == project => other.workspace_root.clone(),
        _ => old.workspace_root.clone(),
    };
    let ids = (
        old.project_id.clone(),
        other.map(|other| other.project_id.clone()),
    );
    let (id, other_id) = ids.clone();
    let moving = store
        .read(move |conn| threads(conn, &id, other_id.as_deref()))
        .await?;
    let count = moving.len();
    let env = projects.env();
    for thread_id in moving {
        let thread_id = ThreadId::new(thread_id)?;
        let Some(mut thread) = reads.find_thread(&thread_id).await? else {
            return Err(Error::Left);
        };
        if thread.worktree_path.is_none() {
            thread.worktree_path = Some(NonBlankString::new(own(thread.project_id.as_str()))?);
        }
        thread.project_id = ProjectId::new(old.project_id.clone())?;
        let instance = thread.provider_instance_id.clone();
        // `updated_at` stays: nothing happened in the thread.
        let body = EventBody::ThreadMetadataUpdated(Box::new(thread));
        let event = EventDraft::new(thread_id, env.now(), body).instance(instance);
        let write = Write {
            events: vec![event.with_id(env.event_id())],
            ..Write::default()
        };
        sink.write(write).await?;
    }
    tokio::fs::create_dir_all(&root)
        .await
        .map_err(Error::Folder)?;
    let change = Change {
        old: ids.0,
        other: ids.1,
        root,
        at: env.now().to_string(),
        events: [env.event_id(), env.event_id()].map(|id| id.as_str().to_owned()),
        command: format!("server:one-no-project:{}", managed.uuid()),
    };
    let committed = projects.committed.clone();
    let gone = change.other.clone();
    store
        .write(move |tx| {
            let sequence = change.make(tx)?;
            tx.after_commit(move || {
                committed.send_replace(sequence);
            });
            Ok::<_, Error>(())
        })
        .await?;
    if let Some(gone) = &gone {
        projects
            .clear_settings(&ProjectId::new(gone.clone())?)
            .await;
    }
    tracing::info!(
        project = old.project_id,
        merged = gone,
        threads = count,
        "the imported No project is this server's now"
    );
    Ok(())
}

/// The project with this folder, by its name or by what a link leads to.
async fn find<'a>(active: &'a [ProjectRow], root: &str) -> Option<&'a ProjectRow> {
    let same =
        |row: &&ProjectRow| paths::resolve("/", &row.workspace_root) == paths::resolve("/", root);
    if let Some(found) = active.iter().find(same) {
        return Some(found);
    }
    let real = real_path(root).await;
    for row in active {
        if real_path(&row.workspace_root).await == real {
            return Some(row);
        }
    }
    None
}

/// What happens to the two projects, all of it or nothing.
struct Change {
    old: String,
    other: Option<String>,
    root: String,
    at: String,
    events: [String; 2],
    command: String,
}

impl Change {
    /// The sequence of the last event.
    fn make(&self, tx: &mut WriteTx<'_>) -> Result<i64, Error> {
        if !threads(tx, &self.old, self.other.as_deref())?.is_empty() {
            return Err(Error::Left);
        }
        let old = rows::get(tx, &self.old)?.ok_or(Error::Left)?;
        let mut folders = tracked(&old)?;
        let mut update = Update {
            workspace_root: Some(self.root.clone()),
            ..Update::default()
        };
        if let Some(id) = &self.other {
            let other = rows::get(tx, id)?.ok_or(Error::Left)?;
            for folder in added(&other) {
                let path = folders::absolute(&folder.path);
                if folders
                    .iter()
                    .all(|one| folders::absolute(&one.path) != path)
                {
                    folders.push(folder.clone());
                }
            }
            // The one that was in use says whether it is put away.
            if old.archived_at.is_some() && other.archived_at.is_none() {
                update.archived = Some(false);
            }
            if old.pinned_at.is_none() && other.pinned_at.is_some() {
                update.pinned = Some(true);
            }
            tx.run(
                "UPDATE scheduled_tasks SET project_id = ?1 WHERE project_id = ?2",
                [&self.old, id],
            )?;
            // The imported project's own tracker stays.
            tx.run(
                "UPDATE OR IGNORE issue_tracker_bindings SET project_id = ?1 WHERE project_id = ?2",
                [&self.old, id],
            )?;
            self.commit(tx, id, &Command::Delete, &self.events[0])?;
        }
        update.tracked_folders = Some(folders);
        let update = Command::Update(Box::new(update));
        self.commit(tx, &self.old, &update, &self.events[1])
    }

    fn commit(
        &self,
        tx: &WriteTx<'_>,
        project_id: &str,
        command: &Command,
        event_id: &str,
    ) -> Result<i64, Error> {
        let project = rows::get(tx, project_id)?;
        let owner = match command.workspace_root() {
            Some(root) => rows::active_by_workspace_root(tx, root)?,
            None => None,
        };
        let state = State {
            project: project.as_ref(),
            workspace_owner: owner.as_ref(),
        };
        let planned = plan::plan(command, project_id, &state, &self.at)?;
        let event = NewEvent {
            event_id,
            project_id,
            event_type: planned.event_type,
            occurred_at: &self.at,
            command_id: &self.command,
            payload_json: &talia_json::to_string(&planned.payload)?,
        };
        let sequence = log::append(tx, &event)?;
        if let Some(row) = &planned.row {
            rows::upsert(tx, row)?;
        }
        Ok(sequence)
    }
}

/// The folders a person added, without what the server found by itself.
fn added(project: &ProjectRow) -> impl Iterator<Item = &ProjectTrackedFolder> {
    let folders = project.tracked_folders.iter();
    folders.filter(|folder| folder.discovered != Some(Some(true)))
}

/// Files are written and changes shown only in folders that belong to a project,
/// so the old one goes on being this project's, as `talia-import` does it. What
/// the server found in it by itself is not in the new one; what was added stays.
fn tracked(old: &ProjectRow) -> Result<Vec<ProjectTrackedFolder>, Error> {
    let first = folders::absolute(&old.workspace_root);
    let mut tracked: Vec<_> = added(old)
        .filter(|folder| folders::absolute(&folder.path) != first)
        .cloned()
        .collect();
    let name = Path::new(&first).file_name().unwrap_or_default();
    let name = name.to_string_lossy();
    tracked.push(serde_json::from_value(
        json!({ "path": first, "name": name }),
    )?);
    Ok(tracked)
}
