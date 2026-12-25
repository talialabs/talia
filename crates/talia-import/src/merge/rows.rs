//! The rows of the other database's copy, attached as `stage` to the writer of
//! the talia in use, and how each gets into the tables here. Rows are only
//! added: nothing here changes or removes one of a thread that is there.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use talia_store::rusqlite::{Connection, OptionalExtension as _, Params, params};
use talia_store::{Error, WriteTx};

/// What becomes of a table's rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Goes {
    /// With the thread that this column names. A row whose id is taken stops
    /// that thread.
    With(&'static str),
    /// With its thread, unless it is there: several threads share it.
    Shared,
    /// By a rule of its own, below.
    Mapped,
    /// If there is none with its id.
    Besides,
    /// SQLite's triggers make it from the others.
    Made,
    /// Of the first generation: its threads were converted in the copy.
    Old,
    /// Not at all.
    Stays,
}
use Goes::{Besides, Made, Mapped, Old, Shared, Stays, With};

/// Every table of a talia's database. The thread's own row comes first, as the
/// triggers of the others look at it; the runs come before what is counted by
/// them.
pub(super) const TABLES: &[(&str, Goes)] = &[
    ("projection_projects", Mapped),
    ("orchestration_v2_projection_threads", Mapped),
    ("orchestration_v2_projection_runs", With("thread_id")),
    (
        "orchestration_v2_projection_run_attempts",
        With("thread_id"),
    ),
    ("orchestration_v2_projection_nodes", With("thread_id")),
    ("orchestration_v2_projection_subagents", With("thread_id")),
    (
        "orchestration_v2_projection_provider_threads",
        With("thread_id"),
    ),
    (
        "orchestration_v2_projection_provider_turns",
        With("thread_id"),
    ),
    (
        "orchestration_v2_projection_runtime_requests",
        With("thread_id"),
    ),
    ("orchestration_v2_projection_messages", With("thread_id")),
    ("orchestration_v2_projection_plans", With("thread_id")),
    ("orchestration_v2_projection_turn_items", With("thread_id")),
    ("orchestration_v2_turn_item_positions", With("thread_id")),
    (
        "orchestration_v2_projection_checkpoint_scopes",
        With("thread_id"),
    ),
    ("orchestration_v2_projection_checkpoints", With("thread_id")),
    (
        "orchestration_v2_projection_context_handoffs",
        With("thread_id"),
    ),
    (
        "orchestration_v2_projection_context_transfers",
        With("target_thread_id"),
    ),
    ("mcp_app_model_context", With("thread_id")),
    ("orchestration_v2_projection_provider_sessions", Shared),
    (
        "orchestration_v2_projection_provider_session_bindings",
        Shared,
    ),
    ("orchestration_v2_projection_thread_item_counts", Made),
    ("orchestration_v2_projection_turn_item_counts", Made),
    (
        "orchestration_v2_projection_turn_item_ordinal_buckets",
        Made,
    ),
    ("orchestration_v2_message_search", Made),
    ("orchestration_v2_message_cjk_search", Made),
    ("scheduled_tasks", Mapped),
    ("scheduled_task_webhook_deliveries", Mapped),
    ("home_widgets", Mapped),
    ("task_folders", Mapped),
    ("issue_tracker_accounts", Besides),
    ("issue_tracker_bindings", Mapped),
    ("pull_request_files_viewed", Besides),
    ("pull_request_review_guides", Besides),
    // What ran is history; the steps before what they refer to.
    ("workflow_runs", Besides),
    ("workflow_steps", Besides),
    ("workflow_marks", Besides),
    ("workflow_store", Besides),
    ("workflow_run_references", Besides),
    ("workflow_run_result_previews", Besides),
    ("workflow_opened_run_receipts", Besides),
    ("projection_threads", Old),
    ("projection_thread_messages", Old),
    ("projection_thread_pull_requests", Old),
    ("projection_thread_sessions", Old),
    ("provider_session_runtime", Old),
    ("orchestration_v2_legacy_imports", Old),
    // The log is not needed for what the other tables say, and is pruned.
    ("orchestration_events", Stays),
    ("orchestration_v2_events", Stays),
    ("orchestration_v2_projection_metadata", Stays),
    ("effect_sql_migrations", Stays),
    // Answers to commands and work that is done.
    ("orchestration_command_receipts", Stays),
    ("orchestration_v2_command_receipts", Stays),
    ("orchestration_v2_effect_outbox", Stays),
    ("orchestration_v2_thread_launch_workflows", Stays),
    ("agent_feedback", Stays),
    // Somebody allowed these commands to the other app.
    ("layout_command_approvals", Stays),
    // Who may come in, and what waits for a server: gone from the copy.
    ("auth_connect_devices", Stays),
    ("auth_pairing_links", Stays),
    ("auth_sessions", Stays),
    ("peer_environment_links", Stays),
    ("pending_settle_scripts", Stays),
    ("scheduled_task_webhook_pending", Stays),
    ("scheduled_task_webhook_relay_deliveries", Stays),
    ("scheduled_task_webhook_replay_keys", Stays),
    ("workflow_hooks", Stays),
    ("workflow_mail", Stays),
    ("workflow_pool_places", Stays),
    ("workflow_signals", Stays),
    ("workflow_triggers", Stays),
    ("workflow_waits", Stays),
];

const THREADS: &str = "orchestration_v2_projection_threads";
const SESSIONS: &str = "orchestration_v2_projection_provider_sessions";
const BINDINGS: &str = "orchestration_v2_projection_provider_session_bindings";

/// The columns that both databases have in `table`: the order may differ, and
/// one that SQLite makes itself cannot be written.
fn columns(conn: &Connection, table: &str) -> Result<Vec<String>, Error> {
    let mut statement = conn.prepare_cached(
        "SELECT name FROM pragma_table_xinfo(?1, 'main') WHERE hidden = 0
         INTERSECT SELECT name FROM pragma_table_xinfo(?1, 'stage') WHERE hidden = 0",
    )?;
    let names = statement.query_map([table], |row| row.get(0))?;
    Ok(names.collect::<Result<_, _>>()?)
}

/// Copies the rows of `table` that `which` names. `instead` has the columns that
/// get another value.
fn bring(
    conn: &Connection,
    verb: &str,
    table: &str,
    instead: &[(&str, &str)],
    which: &str,
    params: impl Params,
) -> Result<usize, Error> {
    let columns = columns(conn, table)?;
    let quoted = |name: &String| format!("\"{name}\"");
    let values = columns.iter().map(|name| {
        let other = instead.iter().find(|(column, _)| column == name);
        other.map_or_else(|| quoted(name), |(_, value)| (*value).to_owned())
    });
    let sql = format!(
        "{verb} INTO main.\"{table}\" ({}) SELECT {} FROM stage.\"{table}\" WHERE {which}",
        columns.iter().map(quoted).collect::<Vec<_>>().join(", "),
        values.collect::<Vec<_>>().join(", "),
    );
    Ok(conn.prepare_cached(&sql)?.execute(params)?)
}

const INSERT: &str = "INSERT";
const BESIDES: &str = "INSERT OR IGNORE";

pub(super) fn attach(conn: &Connection, database: &Path) -> Result<(), Error> {
    conn.execute("ATTACH DATABASE ?1 AS stage", [database.to_string_lossy()])?;
    Ok(())
}

pub(super) fn detach(conn: &Connection) -> Result<(), Error> {
    let there = "SELECT 1 FROM pragma_database_list WHERE name = 'stage'";
    if conn.query_row(there, [], |_| Ok(())).optional()?.is_some() {
        // Statements on it would keep it.
        conn.flush_prepared_statement_cache();
        conn.execute_batch("DETACH DATABASE stage")?;
    }
    Ok(())
}

/// What became of the projects.
#[derive(Clone, Debug, Default)]
pub(super) struct Projects {
    /// The id here of each project there that threads can go to.
    pub ids: BTreeMap<String, String>,
    /// New here, by id and title.
    pub added: Vec<(String, String)>,
    /// Joined with the one here that has the same folder: its id and title.
    pub joined: Vec<(String, String)>,
    /// There, and deleted here.
    pub deleted_here: BTreeSet<String>,
}

struct Project {
    id: String,
    title: String,
    root: String,
}

fn projects_of(conn: &Connection, database: &str, which: &str) -> Result<Vec<Project>, Error> {
    let mut statement = conn.prepare(&format!(
        "SELECT project_id, title, workspace_root FROM {database}.projection_projects
         WHERE {which} ORDER BY created_at, project_id"
    ))?;
    let rows = statement.query_map([], |row| {
        Ok(Project {
            id: row.get(0)?,
            title: row.get(1)?,
            root: row.get(2)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// A folder by the path that all its names lead to.
pub(super) fn folder(path: &str) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| PathBuf::from(path))
}

/// Brings the projects. `known` are those that earlier imports joined with one
/// here, which stay as they are now.
pub(super) fn projects(
    tx: &mut WriteTx<'_>,
    known: &BTreeMap<String, String>,
) -> Result<Projects, Error> {
    let here = projects_of(tx, "main", "deleted_at IS NULL")?;
    let deleted = projects_of(tx, "main", "deleted_at IS NOT NULL")?;
    let is_here = |id: &str| here.iter().any(|project| project.id == id);
    let mut by_folder: HashMap<PathBuf, &str> = HashMap::new();
    for project in &here {
        by_folder
            .entry(folder(&project.root))
            .or_insert(project.id.as_str());
    }
    let mut found = Projects::default();
    for project in projects_of(tx, "stage", "deleted_at IS NULL")? {
        let mine = known.get(&project.id).unwrap_or(&project.id).clone();
        if is_here(&mine) {
            found.ids.insert(project.id, mine);
            continue;
        }
        // Another project may have the folder now, but the person removed this.
        if known.contains_key(&project.id) || deleted.iter().any(|gone| gone.id == project.id) {
            found.deleted_here.insert(project.id);
            continue;
        }
        if let Some(id) = by_folder.get(&folder(&project.root)) {
            join(tx, &project.id, id)?;
            found.ids.insert(project.id, (*id).to_owned());
            found.joined.push(((*id).to_owned(), project.title));
            continue;
        }
        let which = "project_id = ?1";
        bring(tx, INSERT, "projection_projects", &[], which, [&project.id])?;
        found.ids.insert(project.id.clone(), project.id.clone());
        found.added.push((project.id, project.title));
    }
    Ok(found)
}

/// Gives the project `here` what `there`, on the same folder, has and it does
/// not: its scripts, how it looks, and the folders that were added to it.
fn join(tx: &WriteTx<'_>, there: &str, here: &str) -> Result<(), Error> {
    let tracked = |database: &str, id: &str| -> Result<Vec<Value>, Error> {
        let sql = format!(
            "SELECT tracked_folders_json FROM {database}.projection_projects WHERE project_id = ?1"
        );
        let text: String = tx.query_row(&sql, [id], |row| row.get(0))?;
        Ok(talia_json::from_str(&text).unwrap_or_default())
    };
    let mut folders = tracked("main", here)?;
    for folder in tracked("stage", there)? {
        let is_there = folders.iter().any(|one| one["path"] == folder["path"]);
        if folder["discovered"] != true && !is_there {
            folders.push(folder);
        }
    }
    tx.execute(
        "UPDATE main.projection_projects AS mine
         SET tracked_folders_json = ?3,
             scripts_json = CASE WHEN mine.scripts_json = '[]' THEN theirs.scripts_json
                                 ELSE mine.scripts_json END,
             default_model_selection_json = coalesce(mine.default_model_selection_json,
                                                     theirs.default_model_selection_json),
             project_icon_json = coalesce(mine.project_icon_json, theirs.project_icon_json),
             favicon_path = coalesce(mine.favicon_path, theirs.favicon_path)
         FROM stage.projection_projects AS theirs
         WHERE mine.project_id = ?1 AND theirs.project_id = ?2",
        params![here, there, Value::from(folders).to_string()],
    )?;
    Ok(())
}

/// A thread of the copy, without what it says.
#[derive(Clone, Debug)]
pub(super) struct Thread {
    pub id: String,
    pub title: String,
    pub project: String,
    /// The thread whose subagent it is, which shows it.
    pub parent: Option<String>,
    /// How it is here: `None` where it is not, else whether it was deleted.
    pub here: Option<bool>,
}

/// The threads that the other app shows, those that others came from first.
pub(super) fn threads(conn: &Connection) -> Result<Vec<Thread>, Error> {
    let mut statement = conn.prepare(
        "SELECT theirs.thread_id, theirs.title, theirs.project_id,
                CASE WHEN json_valid(theirs.payload_json)
                  AND theirs.payload_json ->> '$.lineage.relationshipToParent' = 'subagent'
                  THEN theirs.payload_json ->> '$.lineage.parentThreadId' END,
                CASE WHEN mine.thread_id IS NOT NULL THEN mine.deleted_at IS NOT NULL END
         FROM stage.orchestration_v2_projection_threads AS theirs
         LEFT JOIN main.orchestration_v2_projection_threads AS mine USING (thread_id)
         WHERE theirs.deleted_at IS NULL
         ORDER BY theirs.created_at, theirs.thread_id",
    )?;
    let rows = statement.query_map([], |row| {
        Ok(Thread {
            id: row.get(0)?,
            title: row.get(1)?,
            project: row.get(2)?,
            parent: row.get(3)?,
            here: row.get(4)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Whether the other app wrote messages in a thread that is here after it was
/// imported at `since`.
pub(super) fn went_on(conn: &Connection, id: &str, since: &str) -> Result<bool, Error> {
    let mut statement = conn.prepare_cached(
        "SELECT EXISTS (
           SELECT 1 FROM stage.orchestration_v2_projection_messages AS theirs
           WHERE thread_id = ?1 AND created_at > ?2 AND NOT EXISTS (
             SELECT 1 FROM main.orchestration_v2_projection_messages AS mine
             WHERE mine.message_id = theirs.message_id))",
    )?;
    Ok(statement.query_row([id, since], |row| row.get(0))?)
}

/// Brings a thread with all that belongs to it, into the project `project`.
pub(super) fn thread(tx: &mut WriteTx<'_>, id: &str, project: &str) -> Result<(), Error> {
    let of_thread = "thread_id = ?1";
    let payload = "CASE WHEN json_valid(payload_json)
        THEN json_set(payload_json, '$.projectId', ?2) ELSE payload_json END";
    let instead = [("project_id", "?2"), ("payload_json", payload)];
    bring(tx, INSERT, THREADS, &instead, of_thread, [id, project])?;
    // A session is of the thread that began it, and others may have used it.
    let sessions = format!(
        "thread_id = ?1 OR provider_session_id IN (
           SELECT provider_session_id FROM stage.{BINDINGS} WHERE thread_id = ?1)"
    );
    bring(tx, BESIDES, SESSIONS, &[], &sessions, [id])?;
    bring(tx, BESIDES, BINDINGS, &[], of_thread, [id])?;
    for (table, goes) in TABLES {
        if let With(column) = goes {
            bring(tx, INSERT, table, &[], &format!("{column} = ?1"), [id])?;
        }
    }
    Ok(())
}

/// Threads here that came by themselves from an agent's own sessions and are now
/// here a second time, as one of `ids`: the titles of those.
pub(super) fn twins(conn: &Connection, ids: &[String]) -> Result<Vec<String>, Error> {
    let native = |table: &str| {
        format!(
            "CASE WHEN json_valid({table}.payload_json)
             THEN {table}.payload_json ->> '$.nativeThreadRef.nativeId' END"
        )
    };
    let mut statement = conn.prepare(&format!(
        "SELECT DISTINCT thread.title
         FROM main.orchestration_v2_projection_provider_threads AS session
         JOIN main.orchestration_v2_projection_provider_threads AS other
           ON {} = {} AND other.thread_id LIKE 'import:%'
         JOIN main.orchestration_v2_projection_threads AS thread
           ON thread.thread_id = other.thread_id AND thread.deleted_at IS NULL
         WHERE session.thread_id IN (SELECT value FROM json_each(?1))
           AND session.thread_id NOT LIKE 'import:%'
         ORDER BY thread.title",
        native("session"),
        native("other"),
    ))?;
    let titles = statement.query_map([Value::from(ids).to_string()], |row| row.get(0))?;
    Ok(titles.collect::<Result<_, _>>()?)
}

/// The scheduled tasks that came, by title, and those that did not.
#[derive(Clone, Debug, Default)]
pub(super) struct Tasks {
    pub came: Vec<String>,
    pub left_out: Vec<String>,
}

/// Brings what belongs to no thread. `projects` has the id here of each project.
pub(super) fn rest(
    tx: &mut WriteTx<'_>,
    projects: &BTreeMap<String, String>,
) -> Result<Tasks, Error> {
    let map = serde_json::json!(projects).to_string();
    // Where a project is under its id here; nothing for one that did not come.
    let project = "(SELECT value FROM json_each(?1) WHERE key = project_id)";
    let has_project = format!("{project} IS NOT NULL");
    let has_thread = format!(
        "(thread_id IS NULL OR thread_id IN (
           SELECT thread_id FROM main.{THREADS} WHERE deleted_at IS NULL))"
    );
    let instead = [("project_id", project)];

    let titles = |tx: &WriteTx<'_>, which: &str| -> Result<Vec<String>, Error> {
        let mut statement = tx.prepare(&format!(
            "SELECT title FROM stage.scheduled_tasks
             WHERE task_id NOT IN (SELECT task_id FROM main.scheduled_tasks) AND ({which})
             ORDER BY title, task_id"
        ))?;
        let titles = statement.query_map([&map], |row| row.get(0))?;
        Ok(titles.collect::<Result<_, _>>()?)
    };
    let comes = format!("{has_project} AND {has_thread}");
    let tasks = Tasks {
        came: titles(tx, &comes)?,
        left_out: titles(tx, &format!("NOT ({comes})"))?,
    };
    // The calls of a task that is here are of its own address.
    let new_tasks = "task_id IN (SELECT task_id FROM stage.scheduled_tasks)
        AND task_id NOT IN (SELECT task_id FROM main.scheduled_tasks)";
    let deliveries: Vec<String> = {
        let mut statement = tx.prepare(&format!(
            "SELECT delivery_id FROM stage.scheduled_task_webhook_deliveries WHERE {new_tasks}"
        ))?;
        let ids = statement.query_map([], |row| row.get(0))?;
        ids.collect::<Result<_, _>>()?
    };
    // Switched off in the copy.
    bring(tx, BESIDES, "scheduled_tasks", &instead, &comes, [&map])?;
    bring(
        tx,
        BESIDES,
        "scheduled_task_webhook_deliveries",
        &[],
        "delivery_id IN (SELECT value FROM json_each(?1))
         AND task_id IN (SELECT task_id FROM main.scheduled_tasks)",
        [Value::from(deliveries).to_string()],
    )?;
    bring(tx, BESIDES, "home_widgets", &[], &has_thread, [])?;
    for table in ["task_folders", "issue_tracker_bindings"] {
        bring(tx, BESIDES, table, &instead, &has_project, [&map])?;
    }
    for (table, goes) in TABLES {
        if *goes == Besides {
            bring(tx, BESIDES, table, &[], "TRUE", [])?;
        }
    }
    Ok(tasks)
}

#[cfg(test)]
mod tests {
    use talia_store::{Options, StateDir, Store};

    use super::*;

    /// A table that a later migration adds has to be thought of here.
    #[tokio::test]
    async fn every_table_of_the_database_has_its_way() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Options::new(StateDir::new(dir.path()))).await;
        let store = store.unwrap();
        let there = store.read(|conn| -> Result<BTreeSet<String>, Error> {
            // A search index keeps its own in tables named after it.
            let mut names = conn.prepare(
                "SELECT name FROM sqlite_schema AS found
                 WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND NOT EXISTS (
                   SELECT 1 FROM sqlite_schema AS index_
                   WHERE index_.sql LIKE 'CREATE VIRTUAL TABLE%'
                     AND found.name LIKE index_.name || '\\_%' ESCAPE '\\')",
            )?;
            let names = names.query_map([], |row| row.get(0))?;
            Ok(names.collect::<Result<_, _>>()?)
        });
        let there = there.await.unwrap();
        store.close().await;
        let named: BTreeSet<String> = { TABLES.iter() }
            .map(|(table, _)| (*table).to_owned())
            .collect();
        assert_eq!(named, there);
        assert_eq!(named.len(), TABLES.len(), "one is named twice");
    }
}
