//! The rows of the other database's copy, attached as `stage` to the writer of
//! the talia in use, and how each gets into the tables here. Rows are only
//! added: nothing here changes or removes one of a thread that is there.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use talia_store::rusqlite::{self, Connection, OptionalExtension as _, Params, params};
use talia_store::{Error, WriteTx};

use crate::shared::first_native_sessions;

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

/// The large ones of the tables that stay: they need not be there while the rows
/// come.
const LOGS: [&str; 2] = ["orchestration_events", "orchestration_v2_events"];

/// Empties the logs of the copy, which `conn` has open by itself.
pub(super) fn empty_logs(conn: &Connection) -> Result<(), Error> {
    for table in LOGS {
        conn.execute_batch(&format!("DELETE FROM \"{table}\""))?;
    }
    Ok(())
}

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
    // One that ended in a panic left its own.
    detach(conn)?;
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
    /// Joined now with the one here that has the same folder: the id there, the
    /// one here, and the title.
    pub joined: Vec<(String, String, String)>,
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

/// What becomes of the projects. `known` are those that earlier imports joined
/// with one here, which stay as they are now.
pub(super) fn plan(conn: &Connection, known: &BTreeMap<String, String>) -> Result<Projects, Error> {
    let here = projects_of(conn, "main", "deleted_at IS NULL")?;
    let deleted = projects_of(conn, "main", "deleted_at IS NOT NULL")?;
    let is_here = |id: &str| here.iter().any(|project| project.id == id);
    let mut by_folder: HashMap<PathBuf, &str> = HashMap::new();
    for project in &here {
        by_folder
            .entry(folder(&project.root))
            .or_insert(project.id.as_str());
    }
    let mut found = Projects::default();
    for project in projects_of(conn, "stage", "deleted_at IS NULL")? {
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
            found.ids.insert(project.id.clone(), (*id).to_owned());
            found
                .joined
                .push((project.id, (*id).to_owned(), project.title));
            continue;
        }
        found.ids.insert(project.id.clone(), project.id.clone());
        found.added.push((project.id, project.title));
    }
    Ok(found)
}

/// Brings the projects of a [`plan`].
pub(super) fn projects(tx: &mut WriteTx<'_>, plan: &Projects) -> Result<(), Error> {
    for (there, here, _) in &plan.joined {
        join(tx, there, here)?;
    }
    for (id, _) in &plan.added {
        let which = "project_id = ?1";
        bring(tx, INSERT, "projection_projects", &[], which, [id])?;
    }
    Ok(())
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
    /// The threads whose history it shows as its beginning, or waits to show.
    /// Those that were deleted there and are not here come with it: the other
    /// app keeps their rows for this.
    pub begins_in: Vec<String>,
    pub begins_in_deleted: Vec<String>,
    /// One of them is here, without the turn that this one goes on from.
    pub begins_short: bool,
}

/// The thread there whose history another shows, up to one of its turns.
struct Source {
    id: String,
    /// It is here already, also when it was deleted here.
    is_here: bool,
    /// But without that turn: it went on there since, or was emptied here. A
    /// side chat does not show the turns before it.
    is_short: bool,
}

/// The sources there, by the thread that shows them. These are the ones that the
/// purge of deleted threads leaves (`talia-log`).
fn sources(conn: &Connection) -> Result<HashMap<String, Vec<Source>>, Error> {
    let mut statement = conn.prepare(&format!(
        "WITH source(thread_id, source_id, run_id) AS (
           SELECT thread_id, payload_json ->> '$.forkedFrom.threadId',
                  CASE WHEN payload_json ->> '$.lineage.sideChat' IS NOT 1
                    THEN payload_json ->> '$.forkedFrom.runId' END
           FROM stage.{THREADS}
           WHERE CASE WHEN json_valid(payload_json)
             THEN payload_json ->> '$.forkedFrom.type' END = 'run'
           UNION
           SELECT target_thread_id, source_thread_id,
                  CASE WHEN json_valid(payload_json)
                    THEN payload_json ->> '$.sourcePoint.runId' END
           FROM stage.orchestration_v2_projection_context_transfers
           WHERE type = 'merge_back' AND status = 'pending')
         SELECT thread_id, source_id,
                EXISTS (SELECT 1 FROM main.{THREADS} AS mine WHERE mine.thread_id = source_id),
                run_id IS NOT NULL AND NOT EXISTS (
                  SELECT 1 FROM main.orchestration_v2_projection_runs AS mine
                  WHERE mine.run_id = source.run_id AND mine.thread_id = source_id)
         FROM source WHERE source_id IS NOT NULL"
    ))?;
    let rows = statement.query_map([], |row| {
        let source = Source {
            id: row.get(1)?,
            is_here: row.get(2)?,
            is_short: row.get(3)?,
        };
        Ok((row.get(0)?, source))
    })?;
    let mut found: HashMap<String, Vec<Source>> = HashMap::new();
    for row in rows {
        let (thread, source) = row?;
        found.entry(thread).or_default().push(source);
    }
    Ok(found)
}

/// The threads that the other app shows, those that others came from first.
pub(super) fn threads(conn: &Connection) -> Result<Vec<Thread>, Error> {
    let sources = sources(conn)?;
    let mut statement = conn.prepare(&format!(
        "SELECT theirs.thread_id, theirs.title, theirs.project_id,
                CASE WHEN json_valid(theirs.payload_json)
                  AND theirs.payload_json ->> '$.lineage.relationshipToParent' = 'subagent'
                  THEN theirs.payload_json ->> '$.lineage.parentThreadId' END,
                CASE WHEN mine.thread_id IS NOT NULL THEN mine.deleted_at IS NOT NULL END,
                theirs.deleted_at IS NOT NULL
         FROM stage.{THREADS} AS theirs
         LEFT JOIN main.{THREADS} AS mine USING (thread_id)
         ORDER BY theirs.created_at, theirs.thread_id"
    ))?;
    let rows = statement.query_map([], |row| {
        let thread = Thread {
            id: row.get(0)?,
            title: row.get(1)?,
            project: row.get(2)?,
            parent: row.get(3)?,
            here: row.get(4)?,
            begins_in: Vec::new(),
            begins_in_deleted: Vec::new(),
            begins_short: false,
        };
        Ok((thread, row.get(5)?))
    })?;
    let all: Vec<(Thread, bool)> = rows.collect::<Result<_, _>>()?;
    let deleted: HashSet<String> = { all.iter() }
        .filter(|(_, is_deleted)| *is_deleted)
        .map(|(thread, _)| thread.id.clone())
        .collect();
    let mut threads: Vec<Thread> = { all.into_iter() }
        .filter(|(_, is_deleted)| !is_deleted)
        .map(|(thread, _)| thread)
        .collect();
    for thread in &mut threads {
        let mut next = vec![&thread.id];
        let mut seen = BTreeSet::new();
        while let Some(id) = next.pop() {
            for source in sources.get(id).into_iter().flatten() {
                if !seen.insert(&source.id) {
                    continue;
                }
                thread.begins_short |= source.is_here && source.is_short;
                if !source.is_here && deleted.contains(&source.id) {
                    thread.begins_in_deleted.push(source.id.clone());
                    next.push(&source.id);
                } else {
                    thread.begins_in.push(source.id.clone());
                }
            }
        }
    }
    Ok(threads)
}

/// Threads there in the old format whose messages could not all be converted.
pub(super) fn half_converted(conn: &Connection) -> Result<BTreeSet<String>, Error> {
    let mut statement = conn.prepare(
        "SELECT thread_id FROM stage.orchestration_v2_legacy_imports
         WHERE transcript_imported_at IS NULL",
    )?;
    let ids = statement.query_map([], |row| row.get(0))?;
    Ok(ids.collect::<Result<_, _>>()?)
}

/// Those of the threads `ids` that are here and that no event ever told of: an
/// import that was cut off wrote their rows and nothing more.
pub(super) fn untold(conn: &Connection, ids: &[String]) -> Result<Vec<(String, String)>, Error> {
    let mut statement = conn.prepare(&format!(
        "SELECT thread_id, title FROM main.{THREADS} AS thread
         WHERE thread_id IN (SELECT value FROM json_each(?1)) AND deleted_at IS NULL
           AND NOT EXISTS (SELECT 1 FROM main.orchestration_events
                           WHERE aggregate_kind = 'thread' AND stream_id = thread.thread_id)"
    ))?;
    let ids = [Value::from(ids).to_string()];
    let found = statement.query_map(ids, |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(found.collect::<Result<_, _>>()?)
}

/// Those of the threads `ids` that are here and not deleted.
pub(super) fn present(conn: &Connection, ids: &[String]) -> Result<HashSet<String>, Error> {
    let mut statement = conn.prepare(&format!(
        "SELECT thread_id FROM main.{THREADS}
         WHERE thread_id IN (SELECT value FROM json_each(?1)) AND deleted_at IS NULL"
    ))?;
    let found = statement.query_map([Value::from(ids).to_string()], |row| row.get(0))?;
    Ok(found.collect::<Result<_, _>>()?)
}

/// Whether the other app wrote messages in a thread that is here after it was
/// imported at `since`. A thread that no import brought is of the same session
/// of an agent in both: there it counts from the last message that both have.
pub(super) fn went_on(conn: &Connection, id: &str, since: Option<&str>) -> Result<bool, Error> {
    let mut statement = conn.prepare_cached(
        "SELECT EXISTS (
           SELECT 1 FROM stage.orchestration_v2_projection_messages AS theirs
           WHERE thread_id = ?1
             AND created_at > coalesce(?2, (
               SELECT max(common.created_at)
               FROM stage.orchestration_v2_projection_messages AS common
               JOIN main.orchestration_v2_projection_messages AS mine USING (message_id)
               WHERE common.thread_id = ?1), (
               SELECT max(created_at) FROM main.orchestration_v2_projection_messages
               WHERE thread_id = ?1), '')
             AND NOT EXISTS (
               SELECT 1 FROM main.orchestration_v2_projection_messages AS mine
               WHERE mine.message_id = theirs.message_id))",
    )?;
    Ok(statement.query_row(params![id, since], |row| row.get(0))?)
}

/// Brings a thread with all that belongs to it, into the project `project`, and
/// with it the deleted ones in which it begins, which stay deleted. `projects`
/// has the id here of each project. Answers with the ids of all of these.
pub(super) fn thread(
    tx: &mut WriteTx<'_>,
    thread: &Thread,
    project: &str,
    projects: &BTreeMap<String, String>,
) -> Result<Vec<String>, Error> {
    let mut came = vec![thread.id.clone()];
    for source in &thread.begins_in_deleted {
        let of: Option<String> = tx
            .query_row(
                &format!(
                    "SELECT project_id FROM stage.{THREADS} WHERE thread_id = ?1
                       AND thread_id NOT IN (SELECT thread_id FROM main.{THREADS})"
                ),
                [source],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(of) = of {
            let own = projects.get(&of).map_or(project, String::as_str);
            rows_of(tx, source, own)?;
            came.push(source.clone());
        }
    }
    rows_of(tx, &thread.id, project)?;
    Ok(came)
}

fn rows_of(tx: &WriteTx<'_>, id: &str, project: &str) -> Result<(), Error> {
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

/// How the id of a thread begins that was made of an agent's own session.
const OF_SESSION: &str = "import:";

/// The threads of `database` that are not deleted, and the sessions of its
/// agents that each goes on in: only those made of a session, or only the
/// others. A session of a subagent is not the thread's. A thread of the old
/// format has messages that are in no session.
pub(super) fn sessions(
    conn: &Connection,
    database: &str,
    made_of_one: bool,
) -> rusqlite::Result<Vec<Holder>> {
    let mut statement = conn.prepare(&format!(
        "SELECT thread.thread_id, thread.title,
                CASE WHEN json_valid(session.payload_json) THEN
                  CASE WHEN json_type(session.payload_json, '$.nativeThreadRef.nativeId') = 'text'
                    THEN session.payload_json ->> '$.nativeThreadRef.nativeId' END END,
                EXISTS (SELECT 1 FROM {database}.orchestration_v2_legacy_imports AS old
                        WHERE old.thread_id = thread.thread_id)
         FROM {database}.orchestration_v2_projection_provider_threads AS session
         JOIN {database}.{THREADS} AS thread USING (thread_id)
         WHERE (substr(thread_id, 1, length(?1)) = ?1) = ?2 AND thread.deleted_at IS NULL
           AND session.owner_node_id IS NULL"
    ))?;
    let rows = statement.query_map(params![OF_SESSION, made_of_one], |row| {
        Ok(Holder {
            thread: row.get(0)?,
            title: row.get(1)?,
            session: row.get(2)?,
            is_old: row.get(3)?,
        })
    })?;
    rows.collect()
}

pub(super) struct Holder {
    thread: String,
    title: String,
    /// None where it did not begin, or nobody knows.
    session: Option<String>,
    is_old: bool,
}

/// The threads of `there` that are here as threads made of sessions, `here`
/// (`agentSessions.importChosen`): with them these would be here twice. One that
/// may say more than those sessions is not among them.
pub(super) fn made_of(here: &[Holder], there: &[Holder]) -> HashSet<String> {
    let here: HashSet<&str> = { here.iter() }
        .filter_map(|one| one.session.as_deref())
        .collect();
    let is_here = |one: &&Holder| {
        let session = one.session.as_deref();
        !one.is_old && session.is_some_and(|session| here.contains(session))
    };
    let (known, new): (Vec<&Holder>, Vec<&Holder>) = there.iter().partition(is_here);
    let new: HashSet<&str> = new.iter().map(|one| &*one.thread).collect();
    { known.into_iter() }
        .filter(|one| !new.contains(&*one.thread))
        .map(|one| one.thread.clone())
        .collect()
}

/// Those of the copy.
pub(super) fn made_here(conn: &Connection) -> Result<HashSet<String>, Error> {
    let here = sessions(conn, "main", true)?;
    Ok(made_of(&here, &sessions(conn, "stage", false)?))
}

/// `made_here` without those that another thread needs which comes: that one
/// would not come either. `threads` are not here, each with what it needs.
pub(super) fn without_needed(
    mut made_here: HashSet<String>,
    threads: &[(&str, Vec<&str>)],
) -> HashSet<String> {
    loop {
        let before = made_here.len();
        // One that comes for another may need one itself.
        let needed: Vec<&str> = { threads.iter() }
            .filter(|(id, _)| !made_here.contains(*id))
            .flat_map(|(_, needs)| needs.iter().copied())
            .collect();
        for id in needed {
            made_here.remove(id);
        }
        if made_here.len() == before {
            return made_here;
        }
    }
}

/// Threads here that were made of an agent's own session and are now here a
/// second time, as one of `ids`: the titles of those.
pub(super) fn twins(conn: &Connection, ids: &[String]) -> Result<Vec<String>, Error> {
    // One that was itself made of a session is not its own twin.
    let ids: HashSet<&String> = { ids.iter() }
        .filter(|id| !id.starts_with(OF_SESSION))
        .collect();
    let mut new: HashSet<String> = { sessions(conn, "main", false)?.into_iter() }
        .filter(|one| ids.contains(&one.thread))
        .filter_map(|one| one.session)
        .collect();
    // The session that one had in the old format is only there.
    let came = "thread_id IN (SELECT value FROM json_each(?1))";
    let mut old = conn.prepare(&first_native_sessions("stage", came))?;
    for session in old.query_map([serde_json::json!(ids).to_string()], |row| row.get(0))? {
        new.insert(session?);
    }
    let mut titles: Vec<String> = { sessions(conn, "main", true)?.into_iter() }
        .filter(|one| { one.session.as_ref() }.is_some_and(|session| new.contains(session)))
        .map(|one| one.title)
        .collect();
    titles.sort();
    titles.dedup();
    Ok(titles)
}

/// Keys of rows by their table, as they are in the other app.
pub(crate) type Keys = BTreeMap<String, BTreeSet<String>>;

/// The scheduled tasks that came, by title, and those that did not.
#[derive(Clone, Debug, Default)]
pub(super) struct Tasks {
    pub came: Vec<String>,
    pub left_out: Vec<String>,
    /// All rows that are here now or were removed here: the next import leaves
    /// them.
    pub keys: Keys,
}

/// The key of a row of `table` as one text.
fn key_of(conn: &Connection, database: &str, table: &str) -> Result<String, Error> {
    let mut statement =
        conn.prepare("SELECT name FROM pragma_table_info(?1, ?2) WHERE pk > 0 ORDER BY pk")?;
    let names = statement.query_map([table, database], |row| row.get::<_, String>(0))?;
    let names: Vec<String> = names
        .map(|name| Ok(format!("\"{}\"", name?)))
        .collect::<Result<_, talia_store::rusqlite::Error>>()?;
    Ok(format!("json_array({})", names.join(", ")))
}

/// Tables whose rows a person removes, and which then keep nothing of them. Of
/// the others only what is history comes besides.
const REMOVABLE: &[&str] = &[
    "scheduled_tasks",
    "home_widgets",
    "task_folders",
    "issue_tracker_bindings",
    "issue_tracker_accounts",
    "pull_request_files_viewed",
    "pull_request_review_guides",
    "workflow_store",
];
const RUNS: &str = "workflow_runs";

fn keys_json(keys: &Keys, table: &str) -> String {
    let none = BTreeSet::new();
    serde_json::json!(keys.get(table).unwrap_or(&none)).to_string()
}

/// The keys of all rows that a person may remove, of a database in which all of
/// them came.
pub(crate) fn removable(conn: &Connection) -> Result<Keys, Error> {
    let mut found = Keys::new();
    for table in REMOVABLE.iter().chain([&RUNS]) {
        let key = key_of(conn, "main", table)?;
        let mut statement = conn.prepare(&format!("SELECT {key} FROM \"{table}\""))?;
        let keys = statement.query_map([], |row| row.get(0))?;
        found.insert((*table).to_owned(), keys.collect::<Result<_, _>>()?);
    }
    Ok(found)
}

/// No keys, of each table that [`removable`] has.
pub(crate) fn no_keys() -> Keys {
    { REMOVABLE.iter().chain([&RUNS]) }
        .map(|table| ((*table).to_owned(), BTreeSet::new()))
        .collect()
}

/// The keys of what a person may remove that the other app had at `at`. Rows
/// without a time are not among them.
pub(super) fn older(conn: &Connection, at: &str) -> Result<Keys, Error> {
    const TIMES: [&str; 4] = ["created_at", "started_at", "viewed_at", "updated_at"];
    let mut found = Keys::new();
    for table in REMOVABLE.iter().chain([&RUNS]) {
        let names = columns(conn, table)?;
        let Some(time) = { TIMES.iter() }.find(|time| names.iter().any(|name| name == *time))
        else {
            continue;
        };
        let key = key_of(conn, "stage", table)?;
        let sql = format!("SELECT {key} FROM stage.\"{table}\" WHERE \"{time}\" <= ?1");
        let mut statement = conn.prepare(&sql)?;
        let keys = statement.query_map([at], |row| row.get(0))?;
        found.insert((*table).to_owned(), keys.collect::<Result<_, _>>()?);
    }
    Ok(found)
}

/// Brings what belongs to no thread. `projects` has the id here of each
/// project, `before` the keys that earlier imports saw.
pub(super) fn rest(
    tx: &mut WriteTx<'_>,
    projects: &BTreeMap<String, String>,
    before: &Keys,
) -> Result<Tasks, Error> {
    const TASKS: &str = "scheduled_tasks";
    let map = serde_json::json!(projects).to_string();
    // Where a project is under its id here; nothing for one that did not come.
    let project = "(SELECT value FROM json_each(?1) WHERE key = project_id)";
    let has_project = format!("{project} IS NOT NULL");
    let has_thread = format!(
        "(?1 <> '' AND (thread_id IS NULL OR thread_id IN (
           SELECT thread_id FROM main.{THREADS} WHERE deleted_at IS NULL)))"
    );
    let instead = [("project_id", project)];
    let comes = |table: &str| match table {
        TASKS => format!("{has_project} AND {has_thread}"),
        "home_widgets" => has_thread.clone(),
        "task_folders" | "issue_tracker_bindings" => has_project.clone(),
        _ => "?1 <> ''".to_owned(),
    };

    let mut tasks = Tasks {
        keys: before.clone(),
        ..Tasks::default()
    };
    let texts = |tx: &WriteTx<'_>, sql: &str, param: &str| -> Result<Vec<String>, Error> {
        let mut statement = tx.prepare(sql)?;
        let texts = statement.query_map([param], |row| row.get(0))?;
        Ok(texts.collect::<Result<_, _>>()?)
    };
    let key = key_of(tx, "stage", TASKS)?;
    // Neither here nor removed here.
    let new_tasks = texts(
        tx,
        &format!(
            "SELECT task_id FROM stage.{TASKS}
             WHERE task_id NOT IN (SELECT task_id FROM main.{TASKS})
               AND {key} NOT IN (SELECT value FROM json_each(?1))"
        ),
        &keys_json(before, TASKS),
    )?;
    let new_tasks = Value::from(new_tasks).to_string();
    let titles = |tx: &WriteTx<'_>, which: &str| -> Result<Vec<String>, Error> {
        let mut statement = tx.prepare(&format!(
            "SELECT title FROM stage.{TASKS}
             WHERE task_id IN (SELECT value FROM json_each(?2)) AND ({which})
             ORDER BY title, task_id"
        ))?;
        let params = [&map, &new_tasks];
        let titles = statement.query_map(params, |row| row.get(0))?;
        Ok(titles.collect::<Result<_, _>>()?)
    };
    tasks.came = titles(tx, &comes(TASKS))?;
    tasks.left_out = titles(tx, &format!("NOT ({})", comes(TASKS)))?;

    for table in REMOVABLE {
        let (key, comes) = (key_of(tx, "stage", table)?, comes(table));
        let there = texts(
            tx,
            &format!("SELECT {key} FROM stage.\"{table}\" WHERE {comes}"),
            &map,
        )?;
        let old = keys_json(before, table);
        let which = format!("{comes} AND {key} NOT IN (SELECT value FROM json_each(?2))");
        // Scheduled tasks were switched off in the copy.
        bring(tx, BESIDES, table, &instead, &which, [&map, &old])?;
        { tasks.keys.entry((*table).to_owned()).or_default() }.extend(there);
    }
    // The calls of a task that is here are of its own address.
    bring(
        tx,
        BESIDES,
        "scheduled_task_webhook_deliveries",
        &[],
        "task_id IN (SELECT value FROM json_each(?1))
         AND task_id IN (SELECT task_id FROM main.scheduled_tasks)",
        [new_tasks],
    )?;
    // A run whole or not at all: with a workflow moved over, both apps may have
    // one that began for the same reason.
    let runs = texts(
        tx,
        "SELECT run_id FROM stage.workflow_runs AS theirs
         WHERE json_array(run_id) NOT IN (SELECT value FROM json_each(?1))
           AND run_id NOT IN (SELECT run_id FROM main.workflow_runs)
           AND NOT EXISTS (SELECT 1 FROM main.workflow_runs AS mine
                           WHERE mine.workflow = theirs.workflow
                             AND mine.idempotency_key = theirs.idempotency_key)",
        &keys_json(before, RUNS),
    )?;
    let runs = Value::from(runs).to_string();
    for (table, goes) in TABLES {
        if *goes != Besides || REMOVABLE.contains(table) {
            continue;
        }
        let of_run = columns(tx, table)?.iter().any(|name| name == "run_id");
        let which = match of_run {
            true => "run_id IN (SELECT value FROM json_each(?1))",
            false => "?1 <> ''",
        };
        bring(tx, BESIDES, table, &[], which, [&runs])?;
    }
    let all = texts(
        tx,
        "SELECT json_array(run_id) FROM stage.workflow_runs WHERE ?1 = ''",
        "",
    )?;
    { tasks.keys.entry(RUNS.to_owned()).or_default() }.extend(all);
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
        for log in LOGS {
            assert!(TABLES.contains(&(log, Stays)), "{log}");
        }
    }
}
