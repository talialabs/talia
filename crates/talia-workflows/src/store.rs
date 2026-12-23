//! What the pages read of the `workflow_*` tables. Upstream:
//! `workflows/WorkflowStore.ts`.

use std::collections::HashMap;

use talia_kernel::WorkflowFilter;
use talia_store::rusqlite::{self, Connection, Row, params, params_from_iter};
use talia_store::{FromRow, Query as _, Result};

/// The most runs waiting on a person the whole list holds, newest first.
pub(crate) const WAITING_LISTED: usize = 500;

const COLUMNS: &str = "run_id, workflow, version, engine_tag, title, status, \
     detail, parent_run_id, parent_wait, pauses, held, tags_json, subject_json, started_at, \
     updated_at, ended_at";

/// `result_json` cut down where a cut one is already kept.
const PREVIEW: &str = "COALESCE((SELECT preview_json FROM workflow_run_result_previews \
     WHERE run_id = workflow_runs.run_id), result_json) AS result_json";

const OPEN_QUESTION_RUNS: &str =
    "SELECT run_id FROM workflow_waits WHERE request_json IS NOT NULL AND signalled_at IS NULL";

#[derive(Clone, Debug)]
pub(crate) struct RunRow {
    pub(crate) run_id: String,
    pub(crate) workflow: String,
    pub(crate) version: f64,
    pub(crate) engine_tag: String,
    pub(crate) title: String,
    pub(crate) status: String,
    pub(crate) detail: Option<String>,
    pub(crate) parent_run_id: Option<String>,
    pub(crate) parent_wait: Option<String>,
    pub(crate) pauses: i64,
    pub(crate) held: i64,
    pub(crate) tags_json: String,
    pub(crate) subject_json: Option<String>,
    pub(crate) started_at: String,
    pub(crate) updated_at: String,
    pub(crate) ended_at: Option<String>,
    pub(crate) result_json: Option<String>,
}

impl FromRow for RunRow {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            run_id: row.get("run_id")?,
            workflow: row.get("workflow")?,
            version: row.get("version")?,
            engine_tag: row.get("engine_tag")?,
            title: row.get("title")?,
            status: row.get("status")?,
            detail: row.get("detail")?,
            parent_run_id: row.get("parent_run_id")?,
            parent_wait: row.get("parent_wait")?,
            pauses: row.get("pauses")?,
            held: row.get("held")?,
            tags_json: row.get("tags_json")?,
            subject_json: row.get("subject_json")?,
            started_at: row.get("started_at")?,
            updated_at: row.get("updated_at")?,
            ended_at: row.get("ended_at")?,
            result_json: row.get("result_json")?,
        })
    }
}

#[derive(Clone, Debug)]
pub(crate) struct StepRow {
    pub(crate) name: String,
    pub(crate) kind: String,
    pub(crate) status: String,
    pub(crate) attempts: i64,
    pub(crate) detail: Option<String>,
    pub(crate) thread_id: Option<String>,
    pub(crate) environment_id: Option<String>,
    pub(crate) result_json: Option<String>,
    pub(crate) said: Option<String>,
    pub(crate) started_at: String,
    pub(crate) ended_at: Option<String>,
    pub(crate) ahead: Option<i64>,
}

impl FromRow for StepRow {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            name: row.get("name")?,
            kind: row.get("kind")?,
            status: row.get("status")?,
            attempts: row.get("attempts")?,
            detail: row.get("detail")?,
            thread_id: row.get("thread_id")?,
            environment_id: row.get("environment_id")?,
            result_json: row.get("result_json")?,
            said: row.get("said")?,
            started_at: row.get("started_at")?,
            ended_at: row.get("ended_at")?,
            ahead: row.get("ahead")?,
        })
    }
}

#[derive(Debug)]
pub(crate) struct ReferenceRow {
    pub(crate) kind: String,
    pub(crate) key: String,
    pub(crate) address_json: String,
    pub(crate) title: String,
    pub(crate) url: Option<String>,
    pub(crate) state: Option<String>,
    pub(crate) steps_json: String,
    pub(crate) origin: String,
}

impl FromRow for ReferenceRow {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            kind: row.get("kind")?,
            key: row.get("key")?,
            address_json: row.get("address_json")?,
            title: row.get("title")?,
            url: row.get("url")?,
            state: row.get("state")?,
            steps_json: row.get("steps_json")?,
            origin: row.get("origin")?,
        })
    }
}

/// A wait that is not yet past.
#[derive(Debug)]
pub(crate) struct WaitRow {
    pub(crate) token: String,
    pub(crate) request_json: Option<String>,
    pub(crate) deadline: Option<String>,
    /// What it was woken with, once something did.
    pub(crate) woke_json: Option<String>,
    /// What the engine looks at to end it.
    pub(crate) watch_json: Option<String>,
}

impl FromRow for WaitRow {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            token: row.get("token")?,
            request_json: row.get("request_json")?,
            deadline: row.get("deadline")?,
            woke_json: row.get("woke_json")?,
            watch_json: row.get("watch_json")?,
        })
    }
}

pub(crate) fn wait(conn: &Connection, run_id: &str, name: &str) -> Result<Option<WaitRow>> {
    conn.first(
        "SELECT token, request_json, deadline, woke_json, watch_json FROM workflow_waits \
         WHERE run_id = ?1 AND name = ?2",
        [run_id, name],
    )
}

/// The open waits of unfinished runs whose time is up: each run and name.
pub(crate) fn past_deadline(conn: &Connection, at: &str) -> Result<Vec<(String, String)>> {
    let found: Vec<Pair> = conn.all(
        "SELECT w.run_id, w.name FROM workflow_waits w \
         JOIN workflow_runs r ON r.run_id = w.run_id AND r.ended_at IS NULL \
         WHERE w.signalled_at IS NULL AND w.deadline IS NOT NULL AND w.deadline <= ?1",
        [at],
    )?;
    Ok(found.into_iter().map(|pair| (pair.0, pair.1)).collect())
}

/// A row of one text column.
pub(crate) struct One(pub(crate) String);

impl FromRow for One {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self(row.get(0)?))
    }
}

/// The runs `run_id` invoked that have not ended.
pub(crate) fn unfinished_children(conn: &Connection, run_id: &str) -> Result<Vec<String>> {
    let found: Vec<One> = conn.all(
        "SELECT run_id FROM workflow_runs WHERE parent_run_id = ?1 AND ended_at IS NULL",
        [run_id],
    )?;
    Ok(found.into_iter().map(|one| one.0).collect())
}

/// Runs that were not ended while the run that invoked them was cancelled.
pub(crate) fn orphans(conn: &Connection) -> Result<Vec<String>> {
    // CROSS JOIN starts from the few unfinished runs.
    let found: Vec<One> = conn.all(
        "SELECT c.run_id FROM workflow_runs c
         CROSS JOIN workflow_runs p ON p.run_id = c.parent_run_id
         WHERE c.ended_at IS NULL AND p.status = 'cancelled'",
        [],
    )?;
    Ok(found.into_iter().map(|one| one.0).collect())
}

/// The waits of runs under way that the engine itself has to end.
pub(crate) fn watched(conn: &Connection) -> Result<Vec<(String, String)>> {
    let found: Vec<Pair> = conn.all(
        "SELECT w.run_id, w.name FROM workflow_waits w
         JOIN workflow_runs r ON r.run_id = w.run_id
         WHERE w.watch_json IS NOT NULL AND w.signalled_at IS NULL AND r.ended_at IS NULL",
        [],
    )?;
    Ok(found.into_iter().map(|pair| (pair.0, pair.1)).collect())
}

/// A step, its thread, its turn and the linked environment they are in.
pub(crate) type RunningThread = (String, String, Option<String>, Option<String>);

/// The agent steps of a run that are still running.
pub(crate) fn running_threads(conn: &Connection, run_id: &str) -> Result<Vec<RunningThread>> {
    let found: Vec<Turn> = conn.all(
        "SELECT name, thread_id, turn_id, environment_id FROM workflow_steps
         WHERE run_id = ?1 AND status = 'running' AND thread_id IS NOT NULL",
        params![run_id],
    )?;
    Ok(found
        .into_iter()
        .map(|turn| (turn.0, turn.1, turn.2, turn.3))
        .collect())
}

/// Cancelled runs with a step still running, other than the cleanup `except`.
pub(crate) fn cancels_cut_short(conn: &Connection, except: &str) -> Result<Vec<String>> {
    let found: Vec<One> = conn.all(
        "SELECT r.run_id FROM (
           SELECT DISTINCT run_id FROM workflow_steps WHERE status = 'running' AND name != ?1
         ) s
         CROSS JOIN workflow_runs r ON r.run_id = s.run_id
         WHERE r.status = 'cancelled'",
        params![except],
    )?;
    Ok(found.into_iter().map(|one| one.0).collect())
}

struct Turn(String, String, Option<String>, Option<String>);

impl FromRow for Turn {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self(row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
    }
}

/// Whether a cancelled run's cleanup may begin: its agents were once asked to
/// stop, or none is running (`cancelStopReady`).
pub(crate) fn cancel_stop_ready(conn: &Connection, run_id: &str) -> Result<bool> {
    let found: Option<One> = conn.first(
        "SELECT ?1 WHERE EXISTS (
           SELECT 1 FROM workflow_marks
           WHERE run_id = ?1 AND name = 'engine/cancel-stop-pass'
         ) OR NOT EXISTS (
           SELECT 1 FROM workflow_steps
           WHERE run_id = ?1 AND kind = 'agent' AND status = 'running'
         )",
        [run_id],
    )?;
    Ok(found.is_some())
}

/// What a step's `runs` asks for.
pub(crate) struct StepFilter {
    pub(crate) workflow: Option<String>,
    pub(crate) status: Option<String>,
    pub(crate) key_prefix: Option<String>,
    /// The kind of a question the run has open.
    pub(crate) kind: Option<String>,
    pub(crate) tag: Option<String>,
    /// A subject's web address or key.
    pub(crate) subject: Option<String>,
    /// A subject given as the thing itself: its kind and key, as JSON.
    pub(crate) named: Option<String>,
    pub(crate) before: Option<String>,
    pub(crate) limit: u64,
}

struct Keyed(RunRow, String);

impl FromRow for Keyed {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self(RunRow::from_row(row)?, row.get("idempotency_key")?))
    }
}

/// The runs `filter` asks for, newest first, each with its key. Skipped runs
/// are among them (`runsWhere`).
pub(crate) fn matching(conn: &Connection, filter: &StepFilter) -> Result<Vec<(RunRow, String)>> {
    // The smallest text above every key that starts with the prefix.
    let above = filter.key_prefix.as_deref().and_then(prefix_end);
    let conditions = [
        ("r.workflow = ?", filter.workflow.as_deref()),
        ("r.status = ?", filter.status.as_deref()),
        ("r.idempotency_key >= ?", filter.key_prefix.as_deref()),
        ("r.idempotency_key < ?", above.as_deref()),
        (
            "EXISTS (SELECT 1 FROM json_each(r.tags_json) WHERE json_each.value = ?)",
            filter.tag.as_deref(),
        ),
        (
            "(subject_url = ? OR subject_key = ? OR run_id IN (
                SELECT run_id FROM workflow_run_references
                WHERE kind IN ('issue', 'pullRequest') AND (url = ? OR key = ?)))",
            filter.subject.as_deref(),
        ),
        (
            "((subject_kind = json_extract(?, '$[0]') AND subject_key = json_extract(?, '$[1]')) \
              OR run_id IN (SELECT run_id FROM workflow_run_references \
                WHERE kind = json_extract(?, '$[0]') AND key = json_extract(?, '$[1]')))",
            filter.named.as_deref(),
        ),
        (
            "EXISTS (SELECT 1 FROM workflow_waits w WHERE w.run_id = r.run_id
                AND w.signalled_at IS NULL AND w.request_json IS NOT NULL
                AND json_extract(w.request_json, '$.kind') = ?)",
            filter.kind.as_deref(),
        ),
        (
            "(r.started_at, r.rowid) < (
                SELECT b.started_at, b.rowid FROM workflow_runs b WHERE b.run_id = ?)",
            filter.before.as_deref(),
        ),
    ];
    let mut wanted = vec!["1".to_owned()];
    let mut given: Vec<&str> = Vec::new();
    for (condition, value) in conditions {
        if let Some(value) = value {
            given.push(value);
            wanted.push(condition.replace('?', &format!("?{}", given.len())));
        }
    }
    let found: Vec<Keyed> = conn.all(
        &format!(
            "SELECT {COLUMNS}, NULL AS result_json, idempotency_key FROM workflow_runs r
             WHERE {} ORDER BY started_at DESC, rowid DESC LIMIT {}",
            wanted.join(" AND "),
            filter.limit
        ),
        params_from_iter(given),
    )?;
    Ok(found.into_iter().map(|found| (found.0, found.1)).collect())
}

/// `prefixUpperBound`: none when every text that could follow starts with it.
fn prefix_end(prefix: &str) -> Option<String> {
    let mut characters: Vec<char> = prefix.chars().collect();
    while let Some(last) = characters.pop() {
        // The surrogates hold no character.
        let next = match u32::from(last) {
            0xd7ff => Some('\u{e000}'),
            code => char::from_u32(code + 1),
        };
        if let Some(next) = next {
            characters.push(next);
            return Some(characters.into_iter().collect());
        }
    }
    None
}

/// What is kept under `key`.
pub(crate) fn kept(conn: &Connection, key: &str) -> Result<Option<String>> {
    let held: Option<One> = conn.first(
        "SELECT value_json FROM workflow_store WHERE key = ?1",
        [key],
    )?;
    Ok(held.map(|held| held.0))
}

/// An open question: a wait with a request and no signal yet.
#[derive(Debug)]
pub(crate) struct QuestionRow {
    pub(crate) run_id: String,
    pub(crate) name: String,
    pub(crate) request_json: String,
    pub(crate) opened_at: String,
}

impl FromRow for QuestionRow {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            run_id: row.get("run_id")?,
            name: row.get("name")?,
            request_json: row.get("request_json")?,
            opened_at: row.get("opened_at")?,
        })
    }
}

/// Where a run is, for a list.
#[derive(Debug)]
pub(crate) struct ProgressRow {
    pub(crate) run_id: String,
    pub(crate) name: String,
    pub(crate) kind: String,
    pub(crate) status: String,
    pub(crate) started_at: String,
    pub(crate) done: i64,
    pub(crate) failed: i64,
}

impl FromRow for ProgressRow {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            run_id: row.get("run_id")?,
            name: row.get("name")?,
            kind: row.get("kind")?,
            status: row.get("status")?,
            started_at: row.get("started_at")?,
            done: row.get("done")?,
            failed: row.get("failed")?,
        })
    }
}

struct Thread(String, String, Option<String>);

impl FromRow for Thread {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self(row.get(0)?, row.get(1)?, row.get(2)?))
    }
}

fn json_ids(ids: &[String]) -> String {
    let mut distinct: Vec<&String> = Vec::new();
    for id in ids {
        if !distinct.contains(&id) {
            distinct.push(id);
        }
    }
    talia_json::stringify(&distinct.iter().map(|id| id.as_str()).collect())
}

pub(crate) fn run(conn: &Connection, run_id: &str) -> Result<Option<RunRow>> {
    conn.first(
        &format!("SELECT {COLUMNS}, result_json FROM workflow_runs WHERE run_id = ?1"),
        [run_id],
    )
}

struct Value1(String);

impl FromRow for Value1 {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self(row.get::<_, Option<String>>(0)?.unwrap_or_default()))
    }
}

/// The run started under `key`, which names one run of the workflow.
pub(crate) fn by_key(conn: &Connection, workflow: &str, key: &str) -> Result<Option<RunRow>> {
    conn.first(
        &format!(
            "SELECT {COLUMNS}, result_json FROM workflow_runs \
             WHERE workflow = ?1 AND idempotency_key = ?2 ORDER BY started_at LIMIT 1"
        ),
        [workflow, key],
    )
}

/// Whether a run was started under `key`, or one that was and has been deleted.
pub(crate) fn seen(conn: &Connection, workflow: &str, key: &str) -> Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM workflow_runs WHERE workflow = ?1 AND idempotency_key = ?2) \
         OR EXISTS (SELECT 1 FROM workflow_opened_run_receipts \
         WHERE workflow = ?1 AND idempotency_key = ?2)",
        [workflow, key],
        |row| row.get(0),
    )
    .map_err(Into::into)
}

/// Every run that has not ended.
pub(crate) fn unfinished(conn: &Connection) -> Result<Vec<RunRow>> {
    conn.all(
        &format!(
            "SELECT {COLUMNS}, result_json FROM workflow_runs WHERE ended_at IS NULL \
             ORDER BY started_at, rowid"
        ),
        [],
    )
}

/// The payload a run was started with, as it is kept.
pub(crate) fn input(conn: &Connection, run_id: &str) -> Result<Option<String>> {
    let held: Option<Value1> = conn.first(
        "SELECT input_json FROM workflow_runs WHERE run_id = ?1",
        [run_id],
    )?;
    Ok(held.map(|held| held.0))
}

pub(crate) fn step_status(conn: &Connection, run_id: &str, name: &str) -> Result<Option<String>> {
    let held: Option<Value1> = conn.first(
        "SELECT status FROM workflow_steps WHERE run_id = ?1 AND name = ?2",
        [run_id, name],
    )?;
    Ok(held.map(|held| held.0))
}

/// A cancelled run whose cleanup is still to be done, with how many tries it
/// had and when the last one failed.
pub(crate) type ToEnd = (String, i64, Option<String>);

struct Ending(ToEnd);

impl FromRow for Ending {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self((row.get(0)?, row.get(1)?, row.get(2)?)))
    }
}

/// The cancelled runs of `tags` whose step `step` has not completed in fewer
/// than `tries` tries.
pub(crate) fn to_end(
    conn: &Connection,
    step: &str,
    tries: i64,
    tags: &[String],
) -> Result<Vec<ToEnd>> {
    if tags.is_empty() {
        return Ok(Vec::new());
    }
    let found: Vec<Ending> = conn.all(
        "SELECT r.run_id, COALESCE(s.attempts, 0), s.ended_at FROM workflow_runs r \
         LEFT JOIN workflow_steps s ON s.run_id = r.run_id AND s.name = ?1 \
         WHERE r.status = 'cancelled' AND r.engine_tag IN (SELECT value FROM json_each(?2)) \
         AND (s.status IS NULL OR (s.status != 'completed' AND s.attempts < ?3))",
        params![step, json_ids(tags), tries],
    )?;
    Ok(found.into_iter().map(|found| found.0).collect())
}

/// The newest runs: skipped ones are counted apart, and runs waiting on a
/// person are listed however old, up to their own limit.
pub(crate) fn newest(conn: &Connection) -> Result<Vec<RunRow>> {
    let preview = format!("{COLUMNS}, {PREVIEW}, rowid AS start_order");
    conn.all(
        &format!(
            "SELECT {COLUMNS}, result_json FROM (
               SELECT * FROM (
                 SELECT {preview} FROM workflow_runs
                 WHERE NOT (status = 'skipped' AND parent_run_id IS NULL)
                 ORDER BY started_at DESC, rowid DESC LIMIT 500
               )
               UNION ALL
               SELECT * FROM (
                 SELECT {preview} FROM workflow_runs
                 WHERE status = 'skipped' AND parent_run_id IS NULL
                 ORDER BY started_at DESC, rowid DESC LIMIT 500
               )
               UNION
               SELECT * FROM (
                 SELECT {preview} FROM workflow_runs
                 WHERE status = 'paused' OR run_id IN ({OPEN_QUESTION_RUNS})
                 ORDER BY started_at DESC, rowid DESC LIMIT {WAITING_LISTED}
               )
             ) ORDER BY started_at DESC, start_order DESC"
        ),
        [],
    )
}

/// Those of `ids` that still wait on a person.
pub(crate) fn waiting_among(conn: &Connection, ids: &[String]) -> Result<Vec<RunRow>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    conn.all(
        &format!(
            "SELECT {COLUMNS}, {PREVIEW} FROM workflow_runs
             WHERE run_id IN (SELECT value FROM json_each(?1))
               AND (status = 'paused' OR run_id IN ({OPEN_QUESTION_RUNS}))
             ORDER BY started_at DESC, rowid DESC"
        ),
        [json_ids(ids)],
    )
}

/// The runs `filter` asks for, newest first (`runsWhere`). `top` asks only for
/// the skipped runs no other run invoked, or only for the rest.
pub(crate) fn listed(
    conn: &Connection,
    filter: &WorkflowFilter,
    top: Option<bool>,
) -> Result<Vec<RunRow>> {
    let conditions = [
        ("status = ?", &filter.status),
        (
            "EXISTS (SELECT 1 FROM json_each(r.tags_json) WHERE json_each.value = ?)",
            &filter.tag,
        ),
        (
            "(subject_url = ? OR subject_key = ? OR run_id IN (
                SELECT run_id FROM workflow_run_references
                WHERE kind IN ('issue', 'pullRequest') AND (url = ? OR key = ?)))",
            &filter.subject,
        ),
        (
            "(r.started_at, r.rowid) < (
                SELECT b.started_at, b.rowid FROM workflow_runs b WHERE b.run_id = ?)",
            &filter.before,
        ),
    ];
    let mut wanted = vec!["1".to_owned()];
    let mut given: Vec<&str> = Vec::new();
    for (condition, value) in conditions {
        if let Some(value) = value {
            given.push(value);
            wanted.push(condition.replace('?', &format!("?{}", given.len())));
        }
    }
    match top {
        Some(true) => wanted.push("status = 'skipped' AND parent_run_id IS NULL".to_owned()),
        Some(false) => {
            wanted.push("NOT (status = 'skipped' AND parent_run_id IS NULL)".to_owned());
        }
        None => {}
    }
    let limit = filter.limit.unwrap_or(500);
    conn.all(
        &format!(
            "SELECT {COLUMNS}, result_json FROM workflow_runs r WHERE {}
             ORDER BY started_at DESC, rowid DESC LIMIT {limit}",
            wanted.join(" AND ")
        ),
        params_from_iter(given),
    )
}

/// [`newest`] with every result whole.
pub(crate) fn newest_whole(conn: &Connection) -> Result<Vec<RunRow>> {
    let mut rows = newest(conn)?;
    for row in &mut rows {
        if let Some(whole) = run(conn, &row.run_id)? {
            row.result_json = whole.result_json;
        }
    }
    Ok(rows)
}

pub(crate) fn hook_tokens(conn: &Connection) -> Result<HashMap<String, String>> {
    let found: Vec<Pair> = conn.all("SELECT hook_id, token FROM workflow_hooks", [])?;
    Ok(found.into_iter().map(|pair| (pair.0, pair.1)).collect())
}

/// What workflows keep under keys that start with `prefix`, by key.
pub(crate) fn stored(conn: &Connection, prefix: &str) -> Result<Vec<(String, String)>> {
    let found: Vec<Pair> = conn.all(
        "SELECT key, value_json FROM workflow_store
         WHERE substr(key, 1, length(?1)) = ?1 ORDER BY key",
        [prefix],
    )?;
    Ok(found.into_iter().map(|pair| (pair.0, pair.1)).collect())
}

/// Keeps `value` under `key`; `None` removes it.
pub(crate) fn keep(conn: &Connection, key: &str, value: Option<&str>, at: &str) -> Result<()> {
    match value {
        Some(value) => conn.run(
            "INSERT INTO workflow_store (key, value_json, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (key) DO UPDATE
             SET value_json = excluded.value_json, updated_at = excluded.updated_at",
            params![key, value, at],
        )?,
        None => conn.run("DELETE FROM workflow_store WHERE key = ?1", [key])?,
    };
    Ok(())
}

struct Pair(String, String);

impl FromRow for Pair {
    fn from_row(row: &talia_store::rusqlite::Row<'_>) -> talia_store::rusqlite::Result<Self> {
        Ok(Self(row.get(0)?, row.get(1)?))
    }
}

pub(crate) fn children(conn: &Connection, run_id: &str) -> Result<Vec<RunRow>> {
    conn.all(
        &format!("SELECT {COLUMNS}, {PREVIEW} FROM workflow_runs WHERE parent_run_id = ?1"),
        [run_id],
    )
}

/// Runs about something, by its web address or key (`about`), newest first.
pub(crate) fn about(
    conn: &Connection,
    address: &str,
    identity: Option<(&str, &str)>,
    skipped: bool,
) -> Result<Vec<RunRow>> {
    let top = if skipped {
        "status = 'skipped' AND parent_run_id IS NULL"
    } else {
        "NOT (status = 'skipped' AND parent_run_id IS NULL)"
    };
    let touched =
        "SELECT run_id FROM workflow_run_references WHERE kind IN ('issue', 'pullRequest')";
    let query = |matching: &str| {
        format!(
            "SELECT {COLUMNS}, result_json FROM workflow_runs
             WHERE {top} AND {matching}
             ORDER BY started_at DESC, rowid DESC LIMIT 500"
        )
    };
    let mut rows: Vec<RunRow> = conn.all(
        &query(&format!(
            "(subject_url = ?1 OR subject_key = ?1 OR run_id IN ({touched} AND (url = ?1 OR key = ?1)))"
        )),
        [address],
    )?;
    if let Some((kind, key)) = identity {
        rows.extend(conn.all::<RunRow>(
            &query(&format!(
                "((subject_kind = ?1 AND subject_key = ?2) OR run_id IN ({touched} AND kind = ?1 AND key = ?2))"
            )),
            params![kind, key],
        )?);
    }
    Ok(rows)
}

pub(crate) fn steps(conn: &Connection, run_id: &str) -> Result<Vec<StepRow>> {
    // A resumed run waiting to take back a held place is queued at that step
    // again; places taken back together do not queue behind each other.
    conn.all(
        "SELECT s.name, s.kind,
                CASE WHEN back.seq IS NULL THEN s.status ELSE 'running' END AS status,
                s.attempts, s.detail, s.thread_id, s.environment_id, s.result_json, s.said,
                s.started_at, CASE WHEN back.seq IS NULL THEN s.ended_at END AS ended_at,
                CASE WHEN s.kind = 'queue' AND (s.status = 'running' OR back.seq IS NOT NULL) THEN (
                  SELECT COUNT(*) FROM workflow_pool_places me
                  JOIN workflow_pool_places other
                    ON other.pool = me.pool
                    AND ((other.state = 'returning' AND (me.state = 'queued'
                      OR (me.state = 'returning' AND other.run_id != me.run_id
                        AND (SELECT MIN(seq) FROM workflow_pool_places
                             WHERE run_id = other.run_id AND state = 'returning')
                          < (SELECT MIN(seq) FROM workflow_pool_places
                             WHERE run_id = me.run_id AND state = 'returning'))))
                      OR (other.state = 'queued' AND me.state = 'queued' AND other.seq < me.seq))
                  JOIN workflow_runs r ON r.run_id = other.run_id AND r.status != 'paused'
                  WHERE me.run_id = s.run_id AND me.name = s.name
                ) END AS ahead
         FROM workflow_steps s
         LEFT JOIN workflow_pool_places back
           ON s.kind = 'queue' AND back.run_id = s.run_id AND back.name = s.name
           AND back.state IN ('returning', 'back')
         WHERE s.run_id = ?1 ORDER BY s.started_at, s.rowid",
        [run_id],
    )
}

pub(crate) fn references(conn: &Connection, run_id: &str) -> Result<Vec<ReferenceRow>> {
    conn.all(
        "SELECT kind, key, address_json, title, url, state, steps_json, origin
         FROM workflow_run_references WHERE run_id = ?1 ORDER BY rowid",
        [run_id],
    )
}

/// The open questions of `ids`, oldest first.
pub(crate) fn questions_of(conn: &Connection, ids: &[String]) -> Result<Vec<QuestionRow>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    conn.all(
        "SELECT run_id, name, request_json, opened_at FROM workflow_waits
         WHERE run_id IN (SELECT value FROM json_each(?1))
           AND request_json IS NOT NULL AND signalled_at IS NULL
         ORDER BY opened_at, run_id, name",
        [json_ids(ids)],
    )
}

/// Every open question, oldest first.
pub(crate) fn questions(conn: &Connection) -> Result<Vec<QuestionRow>> {
    conn.all(
        "SELECT run_id, name, request_json, opened_at FROM workflow_waits
         WHERE request_json IS NOT NULL AND signalled_at IS NULL
         ORDER BY opened_at, run_id, name",
        [],
    )
}

/// The newest agent thread of each run, with the environment it is in.
pub(crate) fn latest_threads(
    conn: &Connection,
    ids: &[String],
) -> Result<std::collections::HashMap<String, (String, Option<String>)>> {
    if ids.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    let rows: Vec<Thread> = conn.all(
        "SELECT wanted.value AS run_id, step.thread_id, step.environment_id
         FROM json_each(?1) AS wanted
         JOIN workflow_steps AS step ON step.rowid = (
           SELECT rowid FROM workflow_steps
           WHERE run_id = wanted.value AND thread_id IS NOT NULL
           ORDER BY started_at DESC, rowid DESC LIMIT 1
         )",
        [json_ids(ids)],
    )?;
    Ok(rows
        .into_iter()
        .map(|Thread(run, thread, environment)| (run, (thread, environment)))
        .collect())
}

pub(crate) fn progress(conn: &Connection, ids: &[String]) -> Result<Vec<ProgressRow>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    conn.all(
        "WITH counts AS (
           SELECT run_id, SUM(status = 'completed') AS done, SUM(status = 'failed') AS failed
           FROM workflow_steps
           WHERE run_id IN (SELECT value FROM json_each(?1))
             AND kind != 'queue'
           GROUP BY run_id
         )
         SELECT s.run_id, s.name, s.kind, s.status, s.started_at, counts.done, counts.failed
         FROM counts CROSS JOIN workflow_steps s
         WHERE s.rowid = COALESCE(
           -- With steps in parallel, one still running is the current one.
           (SELECT rowid FROM workflow_steps
             WHERE run_id = counts.run_id AND kind != 'queue' AND status = 'running'
             ORDER BY started_at DESC, rowid DESC LIMIT 1),
           (SELECT rowid FROM workflow_steps
             WHERE run_id = counts.run_id AND kind != 'queue'
             ORDER BY started_at DESC, rowid DESC LIMIT 1)
         )",
        [json_ids(ids)],
    )
}

/// How many runs and questions wait on a person, listed or not.
pub(crate) fn waiting_on_person(conn: &Connection) -> Result<(usize, usize)> {
    let counted = conn.query_row(
        &format!(
            "SELECT
               (SELECT COUNT(*) FROM workflow_runs
                 WHERE status = 'paused' OR run_id IN ({OPEN_QUESTION_RUNS})),
               (SELECT COUNT(*) FROM workflow_waits
                 WHERE request_json IS NOT NULL AND signalled_at IS NULL)"
        ),
        [],
        |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
    )?;
    Ok((
        usize::try_from(counted.0).unwrap_or_default(),
        usize::try_from(counted.1).unwrap_or_default(),
    ))
}

/// What waits on a person, what has not ended and what there ever was.
pub(crate) fn counts(conn: &Connection) -> Result<(i64, i64, i64)> {
    Ok(conn.query_row(
        "SELECT
           (SELECT COUNT(*) FROM workflow_waits
             WHERE request_json IS NOT NULL AND signalled_at IS NULL)
             + (SELECT COUNT(*) FROM workflow_runs WHERE status = 'paused'),
           (SELECT COUNT(*) FROM workflow_runs WHERE ended_at IS NULL),
           (SELECT COUNT(*) FROM workflow_runs)",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?)
}

/// Keeps cut results of ended runs, so that a list reads them once.
pub(crate) fn keep_previews(conn: &Connection, previews: &[(String, String)]) -> Result<()> {
    for (run_id, preview) in previews {
        conn.run(
            "INSERT INTO workflow_run_result_previews (run_id, preview_json)
             SELECT run_id, ?2 FROM workflow_runs WHERE run_id = ?1 AND ended_at IS NOT NULL
             ON CONFLICT (run_id) DO NOTHING",
            params![run_id, preview],
        )?;
    }
    Ok(())
}
