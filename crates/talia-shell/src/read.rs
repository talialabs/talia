//! Reading thread rows (`ProjectionStore.ts` `readShellRows`, `decodeShells`).
//! The statements are upstream's own, as `upstream/make-fixtures.mjs` wrote
//! them down.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};
use talia_store::rusqlite::{Connection, Row, params_from_iter};
use tokio::sync::oneshot;

use crate::ReadError;
use crate::background::Item;
use crate::shell::{Shell, millis};
use crate::state::{Columns, ThreadRow, shell_from_row};

const THREADS: &str = include_str!("sql/threads.sql");
const ORDER: &str = "ORDER BY t.updated_at ASC, t.thread_id ASC";
const FORKS: &str = include_str!("sql/forks.sql");
const FORK_RUNS: &str = include_str!("sql/fork_runs.sql");
const ITEM_COUNTS: &str = include_str!("sql/item_counts.sql");
const PROVIDER_THREADS: &str = include_str!("sql/provider_threads.sql");
const PENDING_ITEMS: &str = include_str!("sql/pending_items.sql");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Location {
    Active,
    Archive,
}

/// Which threads to read. Deleted ones are never read.
#[derive(Clone, Debug, Default)]
pub(crate) struct Select {
    pub location: Option<Location>,
    pub ids: Option<Vec<String>>,
    /// Every thread with the same root as this one.
    pub family_of: Option<String>,
}

impl Select {
    pub(crate) fn active() -> Self {
        Self {
            location: Some(Location::Active),
            ..Self::default()
        }
    }

    pub(crate) fn one(id: &str) -> Self {
        Self {
            ids: Some(vec![id.to_owned()]),
            ..Self::default()
        }
    }
}

/// `MAX(sequence)` of the thread events: what a shell snapshot covers.
pub(crate) fn snapshot_sequence(conn: &Connection) -> Result<i64, ReadError> {
    sequence(
        conn,
        "SELECT MAX(sequence) FROM orchestration_events
         WHERE application_event_version = 2 AND aggregate_kind = 'thread'",
    )
}

/// The head of the log the client follows: thread and project events.
pub(crate) fn latest_sequence(conn: &Connection) -> Result<i64, ReadError> {
    sequence(
        conn,
        "SELECT MAX(sequence) FROM orchestration_events
         INDEXED BY idx_orchestration_events_application_high_water
         WHERE aggregate_kind = 'project'
           OR (application_event_version = 2 AND aggregate_kind = 'thread')",
    )
}

/// Events up to here may be deleted (`EVENT_LOG_PRUNED_THROUGH`).
pub(crate) fn pruned_through(conn: &Connection) -> Result<i64, ReadError> {
    sequence(
        conn,
        "SELECT MAX(last_sequence) FROM orchestration_v2_projection_metadata
         WHERE projection_name = 'event-log-pruned-through'",
    )
}

fn sequence(conn: &Connection, sql: &str) -> Result<i64, ReadError> {
    let found = conn
        .prepare_cached(sql)?
        .query_row([], |row| row.get::<_, Option<i64>>(0))?;
    Ok(found.unwrap_or(0))
}

fn all<T>(
    conn: &Connection,
    sql: &str,
    params: &[&str],
    row: impl Fn(&Row<'_>) -> talia_store::rusqlite::Result<T>,
) -> Result<Vec<T>, ReadError> {
    let mut statement = conn.prepare_cached(sql)?;
    let rows = statement.query_map(params_from_iter(params), row)?;
    Ok(rows.collect::<talia_store::rusqlite::Result<_>>()?)
}

pub(crate) fn json(text: &str) -> Result<Value, ReadError> {
    Ok(talia_json::from_str(text)?)
}

fn id_list<S: serde::Serialize>(ids: &[S]) -> Result<String, ReadError> {
    Ok(talia_json::to_string(ids)?)
}

/// [`shells`] of a whole list. Its threads are told before their rows are read.
pub(crate) fn whole(
    conn: &Connection,
    select: &Select,
    order: oneshot::Sender<Vec<String>>,
) -> Result<Vec<Shell>, ReadError> {
    let archived = match select.location {
        Some(Location::Active) => " AND t.archived_at IS NULL",
        Some(Location::Archive) => " AND t.archived_at IS NOT NULL",
        None => "",
    };
    let sql = format!(
        "SELECT t.thread_id FROM orchestration_v2_projection_threads t
         WHERE t.deleted_at IS NULL{archived} {ORDER}"
    );
    let mut threads: Vec<String> = all(conn, &sql, &[], |row| row.get(0))?;
    if let Some(ids) = &select.ids {
        let ids: HashSet<&String> = ids.iter().collect();
        threads.retain(|id| ids.contains(id));
    }
    // Nobody listens any more where the list is not waited for.
    let _ = order.send(threads);
    shells(conn, select)
}

/// The rows of `select`, in upstream's order: oldest change first.
pub(crate) fn shells(conn: &Connection, select: &Select) -> Result<Vec<Shell>, ReadError> {
    let rows = thread_rows(conn, select)?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<&str> = rows.iter().map(|row| row.thread_id.as_str()).collect();
    let id_json = id_list(&ids)?;
    let active_runs: Vec<&str> = rows
        .iter()
        .filter(|row| row.active_run_status.as_deref() == Some("running"))
        .filter_map(|row| row.active_run_id.as_deref())
        .collect();
    let forked: Vec<&str> = rows
        .iter()
        .filter(|row| row.inherits_history)
        .map(|row| row.thread_id.as_str())
        .collect();
    let forks = fork_counts(conn, &forked)?;
    let item_counts: HashMap<String, i64> = all(conn, ITEM_COUNTS, &[&id_json], |row| {
        Ok((row.get(0)?, row.get(1)?))
    })?
    .into_iter()
    .collect();

    let mut provider_threads: HashMap<String, Vec<Value>> = HashMap::new();
    let stored = all(conn, PROVIDER_THREADS, &[&id_json], |row| {
        Ok((row.get::<_, Option<String>>(0)?, row.get::<_, String>(1)?))
    })?;
    for (thread_id, payload) in stored {
        let provider_thread = json(&payload)?;
        let thread_id = thread_id.filter(|id| !id.is_empty()).or_else(|| {
            let owner = provider_thread.get("appThreadId")?;
            owner.as_str().map(str::to_owned)
        });
        if let Some(thread_id) = thread_id {
            provider_threads
                .entry(thread_id)
                .or_default()
                .push(provider_thread);
        }
    }

    let mut items: HashMap<String, Vec<Item>> = HashMap::new();
    let run_json = id_list(&active_runs)?;
    let pending = all(
        conn,
        PENDING_ITEMS,
        &[&id_json, &id_json, &run_json],
        |row| {
            Ok((
                row.get::<_, String>("thread_id")?,
                row.get::<_, String>("payload_json")?,
                row.get::<_, Option<String>>("owning_provider_instance_id")?,
                row.get::<_, i64>("owed_delivery")?,
            ))
        },
    )?;
    for (thread_id, payload, provider_instance, owed) in pending {
        items.entry(thread_id).or_default().push(Item {
            value: json(&payload)?,
            provider_instance,
            owed_delivery: owed == 1,
        });
    }

    let empty_threads = Vec::new();
    let empty_items = Vec::new();
    rows.iter()
        .map(|row| {
            let item_count = item_counts.get(&row.thread_id).copied().unwrap_or(0);
            let mut visible = item_count;
            if row.inherits_history {
                let mut seen = HashSet::new();
                let mut id = row.thread_id.as_str();
                while seen.insert(id) {
                    let Some((source, count)) = forks.get(id) else {
                        break;
                    };
                    visible += count;
                    id = source;
                }
            }
            shell_from_row(
                row,
                provider_threads
                    .get(&row.thread_id)
                    .unwrap_or(&empty_threads),
                items.get(&row.thread_id).unwrap_or(&empty_items),
                item_count,
                visible,
            )
        })
        .collect()
}

fn thread_rows(conn: &Connection, select: &Select) -> Result<Vec<ThreadRow>, ReadError> {
    let (head, _) = THREADS
        .rsplit_once(ORDER)
        .ok_or(ReadError::Statement("threads.sql"))?;
    let mut sql = head.to_owned();
    let mut filters: Vec<String> = Vec::new();
    match select.location {
        Some(Location::Active) => sql.push_str(" AND t.archived_at IS NULL"),
        Some(Location::Archive) => sql.push_str(" AND t.archived_at IS NOT NULL"),
        None => {}
    }
    if let Some(member) = &select.family_of {
        sql.push_str(
            " AND CASE WHEN json_valid(t.payload_json)
                THEN json_extract(t.payload_json, '$.lineage.rootThreadId') END = (
                SELECT json_extract(member.payload_json, '$.lineage.rootThreadId')
                FROM orchestration_v2_projection_threads member
                WHERE member.thread_id = ?)",
        );
        filters.push(member.clone());
    }
    if let Some(ids) = &select.ids {
        sql.push_str(" AND t.thread_id IN (SELECT value FROM json_each(?))");
        filters.push(id_list(ids)?);
    }
    sql.push('\n');
    sql.push_str(ORDER);

    let mut statement = conn.prepare_cached(&sql)?;
    // Every parameter of upstream's own text is the idle compaction command.
    let fixed = statement.parameter_count().saturating_sub(filters.len());
    let mut params = vec!["/compact".to_owned(); fixed];
    params.append(&mut filters);
    let columns = Columns::of(&statement)?;
    let rows = statement.query_map(params_from_iter(&params), |row| {
        ThreadRow::read(row, &columns)
    })?;
    Ok(rows.collect::<talia_store::rusqlite::Result<_>>()?)
}

struct Fork {
    thread_id: String,
    run_ids: Option<String>,
    created_at: Option<String>,
    source: String,
    source_ordinal: Option<i64>,
    runless_items: i64,
}

struct ForkRun {
    run_id: String,
    ordinal: i64,
    rolled_back_at: Option<String>,
    items: i64,
}

/// `shellForkCounts`: for each fork of a chain, its source and how many of the
/// source's items it shows, the fork marker included.
fn fork_counts(
    conn: &Connection,
    forked: &[&str],
) -> Result<HashMap<String, (String, i64)>, ReadError> {
    if forked.is_empty() {
        return Ok(HashMap::new());
    }
    let forks = all(conn, FORKS, &[&id_list(forked)?], |row| {
        Ok(Fork {
            thread_id: row.get("thread_id")?,
            run_ids: row.get("fork_run_ids_json")?,
            created_at: row.get("created_at")?,
            source: row.get("source_thread_id")?,
            source_ordinal: row.get("source_ordinal")?,
            runless_items: row.get("runless_item_count")?,
        })
    })?;
    // Siblings share one read, through the last run any of them inherits.
    let mut limits = Map::new();
    for fork in &forks {
        if let Some(ordinal) = fork.source_ordinal {
            let known = limits.get(&fork.source).and_then(Value::as_i64);
            limits.insert(fork.source.clone(), known.unwrap_or(0).max(ordinal).into());
        }
    }
    let mut runs: HashMap<String, Vec<ForkRun>> = HashMap::new();
    if !limits.is_empty() {
        let limits = talia_json::to_string(&limits)?;
        let found = all(conn, FORK_RUNS, &[&limits], |row| {
            Ok((
                row.get::<_, String>("thread_id")?,
                ForkRun {
                    run_id: row.get("run_id")?,
                    ordinal: row.get("ordinal")?,
                    rolled_back_at: row.get("rolled_back_at")?,
                    items: row.get("item_count")?,
                },
            ))
        })?;
        for (thread_id, run) in found {
            runs.entry(thread_id).or_default().push(run);
        }
    }
    let mut counts = HashMap::new();
    for fork in forks {
        // A fork has its marker even if the chosen run is empty or missing.
        let mut count = 1;
        if let Some(limit) = fork.source_ordinal {
            count += fork.runless_items;
            let created = fork.created_at.as_deref().and_then(millis);
            let members: Option<HashSet<String>> = match &fork.run_ids {
                Some(text) => Some(talia_json::from_str(text)?),
                None => None,
            };
            for run in runs.get(&fork.source).into_iter().flatten() {
                if run.ordinal > limit {
                    continue;
                }
                let inherited = match &members {
                    Some(members) => members.contains(&run.run_id),
                    None => {
                        let rolled_back = run.rolled_back_at.as_deref().and_then(millis);
                        !rolled_back.zip(created).is_some_and(|(at, fork)| at < fork)
                    }
                };
                if inherited {
                    count += run.items;
                }
            }
        }
        counts.insert(fork.thread_id, (fork.source, count));
    }
    Ok(counts)
}

/// The titles of the threads that exist.
pub(crate) fn titles(conn: &Connection, ids: &[String]) -> Result<Map<String, Value>, ReadError> {
    let rows = all(
        conn,
        "SELECT thread_id, title FROM orchestration_v2_projection_threads
         WHERE deleted_at IS NULL AND thread_id IN (SELECT value FROM json_each(?))",
        &[&id_list(ids)?],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    )?;
    Ok(rows.into_iter().map(|(id, t)| (id, t.into())).collect())
}

/// Title and project of the threads that exist.
pub(crate) fn link_metadata(
    conn: &Connection,
    ids: &[String],
) -> Result<Map<String, Value>, ReadError> {
    let rows = all(
        conn,
        "SELECT thread_id, title, project_id FROM orchestration_v2_projection_threads
         WHERE deleted_at IS NULL AND thread_id IN (SELECT value FROM json_each(?))",
        &[&id_list(ids)?],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        },
    )?;
    Ok(rows
        .into_iter()
        .map(|(id, title, project)| {
            (
                id,
                serde_json::json!({ "title": title, "projectId": project }),
            )
        })
        .collect())
}
