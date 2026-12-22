//! A thread as a client opens it: forks followed to their sources
//! (`ProjectionStore.ts:6752-6980`), and the snapshot reads (`9889`, `12101`).
//!
//! Every function takes a connection inside one read transaction
//! (`Store::read`), so that what it returns belongs to one moment.

use std::collections::HashSet;

use talia_model::{RecordField, RunId, ThreadId, TurnItemId};
use talia_store::rusqlite::types::Value;
use talia_store::rusqlite::{Connection, OptionalExtension, params};

use crate::error::{Error, Result};
use crate::item::{self, Item};
use crate::policy;
use crate::projection::Projection;
use crate::records;
use crate::rows::{self, column, id_list, named, named_items};
use crate::visibility::{self, Inherited, InheritedFork};
use crate::window::{self, HistoryAnchor, Window};

/// The newest event of the thread, which a snapshot stands for.
pub fn snapshot_sequence(conn: &Connection, thread_id: &ThreadId) -> Result<u64> {
    let sequence: Option<i64> = conn
        .prepare_cached(
            "SELECT MAX(sequence) AS snapshot_sequence
             FROM orchestration_events
             WHERE application_event_version = 2
               AND aggregate_kind = 'thread'
               AND stream_id = ?1",
        )?
        .query_row([thread_id.as_str()], |row| row.get(0))?;
    Ok(sequence.and_then(|s| u64::try_from(s).ok()).unwrap_or(0))
}

/// The runs a fork inherited: as recorded, or derived for older rows.
pub fn fork_source_run_ids(conn: &Connection, thread_id: &ThreadId) -> Result<Vec<RunId>> {
    let ids: Option<String> = conn
        .prepare_cached(
            "SELECT COALESCE(fork.fork_run_ids_json, (
               SELECT json_group_array(run.run_id)
               FROM orchestration_v2_projection_runs AS run
               WHERE run.thread_id = json_extract(fork.payload_json, '$.forkedFrom.threadId')
                 AND run.ordinal <= (
                   SELECT ordinal FROM orchestration_v2_projection_runs
                   WHERE run_id = json_extract(fork.payload_json, '$.forkedFrom.runId')
                 )
                 AND NOT COALESCE(
                   run.status = 'rolled_back'
                     AND julianday(run.completed_at) < julianday(fork.created_at), 0
                 )
             )) AS run_ids
             FROM orchestration_v2_projection_threads AS fork WHERE fork.thread_id = ?1",
        )?
        .query_row([thread_id.as_str()], |row| row.get(0))
        .optional()?
        .flatten();
    Ok(match ids {
        Some(ids) => talia_json::from_str(&ids).map_err(crate::error::invalid)?,
        None => Vec::new(),
    })
}

/// The newest item of the source that the fork's history reaches, no newer
/// than the history anchor when that lies in the source.
fn fork_anchor(
    conn: &Connection,
    fork: &InheritedFork,
    history_anchor: Option<&HistoryAnchor>,
) -> Result<Option<TurnItemId>> {
    let belongs = history_anchor.is_some_and(|anchor| anchor.thread_id == fork.thread_id);
    let id: Option<String> = conn
        .prepare_cached(
            "WITH fork_run AS (
               SELECT ordinal
               FROM orchestration_v2_projection_runs
               WHERE thread_id = ?1
                 AND run_id = ?2
               LIMIT 1
             ), fork_boundary AS (
               SELECT (
                 SELECT item.ordinal
                 FROM orchestration_v2_projection_turn_items AS item
                 WHERE item.run_id = run.run_id
                 ORDER BY item.ordinal DESC
                 LIMIT 1
               ) AS ordinal
               FROM orchestration_v2_projection_runs AS run
               WHERE run.thread_id = ?1
                 AND run.ordinal <= (SELECT ordinal FROM fork_run)
                 AND EXISTS (
                   SELECT 1
                   FROM orchestration_v2_projection_turn_items AS item
                   WHERE item.run_id = run.run_id
                   LIMIT 1
                 )
               ORDER BY run.ordinal DESC
               LIMIT 1
             ), effective_boundary AS (
               SELECT COALESCE(
                 (SELECT ordinal FROM fork_boundary),
                 (
                   SELECT ordinal
                   FROM orchestration_v2_projection_turn_items
                   WHERE thread_id = ?1
                     AND run_id IS NULL
                     AND json_extract(payload_json, '$.historyOrigin') = 'v1_import'
                   ORDER BY ordinal DESC, turn_item_id DESC
                   LIMIT 1
                 ),
                 -1
               ) AS ordinal
             )
             SELECT turn_item_id
             FROM orchestration_v2_projection_turn_items
             WHERE thread_id = ?1
               AND ordinal <= COALESCE(
                 (SELECT ordinal FROM effective_boundary),
                 -1
               )
               AND (
                 ?3 = 0
                 OR ordinal <= COALESCE(
                   (SELECT ordinal FROM orchestration_v2_projection_turn_items
                    WHERE thread_id = ?1
                      AND turn_item_id = ?4
                    LIMIT 1),
                   (SELECT ordinal FROM effective_boundary),
                   -1
                 )
               )
             ORDER BY ordinal DESC, turn_item_id DESC
             LIMIT 1",
        )?
        .query_row(
            params![
                fork.thread_id.as_str(),
                fork.run_id.as_str(),
                i64::from(belongs),
                history_anchor.map(|anchor| anchor.item_id.as_str()),
            ],
            |row| row.get(0),
        )
        .optional()?;
    id.map(rows::id).transpose()
}

/// How many rows the window of a source would retain, or `None` when the
/// source is itself a fork and has to be read.
fn inherited_row_count(
    conn: &Connection,
    fork: &InheritedFork,
    window: &Window,
) -> Result<Option<usize>> {
    let mut window = window.clone();
    if window.suppress_local {
        window.row_limit = 0;
    }
    let mut rows = window::retained_rows(conn, &fork.thread_id, &window)?;
    rows.params
        .push((":fork_run", Value::Text(fork.run_id.as_str().to_owned())));
    let count: Vec<Option<i64>> = named(
        conn,
        &format!(
            "{} SELECT CASE
               WHEN json_extract(source.payload_json, '$.forkedFrom.type') = 'run' THEN NULL
               WHEN NOT EXISTS (
                 SELECT 1 FROM orchestration_v2_projection_runs
                 WHERE thread_id = source.thread_id AND run_id = :fork_run
               ) THEN 0
               ELSE (SELECT COUNT(*) FROM retained)
             END AS inherited_rows
             FROM orchestration_v2_projection_threads AS source
             WHERE source.thread_id = :thread",
            rows.cte
        ),
        &rows.params,
    )?;
    Ok(count
        .into_iter()
        .next()
        .flatten()
        .and_then(|count| usize::try_from(count).ok()))
}

/// `readProjection`: the thread with its visible rows.
fn thread_with_history(
    conn: &Connection,
    thread_id: &ThreadId,
    seen: &HashSet<ThreadId>,
    window: Option<&Window>,
    rows_only: bool,
) -> Result<Projection> {
    let local_window = window.map(|window| {
        let mut local = window.clone();
        if window.suppress_local
            || window
                .history_anchor
                .as_ref()
                .is_some_and(|anchor| anchor.thread_id != *thread_id)
        {
            local.row_limit = 0;
            local.anchor_item_id = None;
        }
        local
    });
    let mut projection = match &local_window {
        None if rows_only => {
            let mut projection = records::selected(conn, thread_id, |field| {
                use RecordField::{Attempts, Runs};
                matches!(field, Runs | Attempts)
            })?;
            projection.turn_items = records::item_index(conn, thread_id)?;
            projection
        }
        None => records::all(conn, thread_id)?,
        Some(window) if seen.is_empty() => records::windowed(conn, thread_id, window)?,
        Some(window) => records::window_source(conn, thread_id, window)?,
    };
    let Some(fork) = visibility::inherited_fork(&projection.thread)
        .filter(|fork| !seen.contains(&fork.thread_id))
    else {
        projection.visible_turn_items = visibility::local_rows(&projection);
        return Ok(projection);
    };
    let user_turn_limit = window.and_then(|window| window.user_turn_limit);

    // An unanchored local segment without a user turn is paged by itself first.
    if user_turn_limit.is_some()
        && let Some(local) = &local_window
        && local.row_limit > 0
        && i64::try_from(projection.turn_items.len()).is_ok_and(|len| len >= local.row_limit)
        && !projection
            .turn_items
            .iter()
            .any(|item| item::is_user_turn(item))
    {
        projection.visible_turn_items = visibility::local_rows(&projection);
        return Ok(projection);
    }

    // A spare visible row proves the first page has older history, and its
    // cursor needs no offset into the source.
    let local_rows = visibility::local_rows(&projection);
    let local_user_turns = local_rows
        .iter()
        .filter(|row| item::is_user_turn(&row.item))
        .count() as i64;
    let anchorless = window.is_some_and(|window| window.history_anchor.is_none());
    if user_turn_limit.is_some()
        && anchorless
        && seen.is_empty()
        && local_user_turns > 0
        && local_rows.len() as i64 > policy::PAGE.max_turn_items
    {
        projection.visible_turn_items = local_rows;
        return Ok(projection);
    }

    let inherited_runs = fork_source_run_ids(conn, thread_id)?;
    let source_window = match window {
        None => None,
        Some(window) => {
            let history_anchor = window.history_anchor.as_ref();
            let anchor = fork_anchor(conn, &fork, history_anchor)?;
            let in_descendant = history_anchor.is_some_and(|anchor| {
                anchor.thread_id != *thread_id && anchor.thread_id != fork.thread_id
            });
            Some(Window {
                row_limit: window.row_limit,
                user_turn_limit: window.user_turn_limit,
                prune_off_window_messages: false,
                required_run_id: Some(fork.run_id.clone()),
                fork_run_ids_json: Some(id_list(inherited_runs.iter().map(|id| id.as_str()))),
                suppress_local: anchor.is_none() || in_descendant,
                anchor_item_id: anchor.filter(|_| !in_descendant),
                history_anchor: history_anchor
                    .filter(|anchor| anchor.thread_id != *thread_id)
                    .cloned(),
            })
        }
    };

    // Filled local pages need only the inherited count for cursor positions.
    if let (Some(limit), Some(source_window)) = (user_turn_limit, &source_window)
        && anchorless
        && seen.is_empty()
        && local_user_turns >= limit.max(policy::PAGE.max_user_turns)
        && let Some(count) = inherited_row_count(conn, &fork, source_window)?
    {
        projection.visible_turn_items =
            visibility::visible_rows(&projection, Some(Inherited::Counted(count)))?;
        return Ok(projection);
    }

    // A local user turn makes the page take whole turns up to the turn row
    // limit; read the source until both together reach it.
    let source_window = source_window.map(|mut window| {
        if window.user_turn_limit.is_some() && window.row_limit > 0 && local_user_turns > 0 {
            window.row_limit = window
                .row_limit
                .max(policy::TURN_SNAPSHOT_ROW_LIMIT - local_rows.len() as i64);
        }
        window
    });
    let mut seen = seen.clone();
    seen.insert(thread_id.clone());
    let source = thread_with_history(
        conn,
        &fork.thread_id,
        &seen,
        source_window.as_ref(),
        rows_only,
    )?;
    projection.visible_turn_items = visibility::visible_rows(
        &projection,
        Some(Inherited::Source {
            projection: &source,
            run_ids: &inherited_runs,
        }),
    )?;
    Ok(projection)
}

/// A prompt that starts the turn a window is inside, from before the window.
#[derive(Clone, Debug)]
pub struct DetachedPrompt {
    pub item: Item,
    pub has_earlier: bool,
}

/// History hides rolled-back runs and queued input that never ran.
fn visible_row(row: &str, run: &str) -> String {
    format!(
        "({run}.status IS NULL OR {run}.status <> 'rolled_back')
        AND NOT (
          {row}.type = 'user_message'
          AND COALESCE({run}.status IN ('queued', 'cancelled'), 0)
          AND json_extract({row}.payload_json, '$.inputIntent') = 'queued_turn'
          AND ({run}.status = 'queued' OR json_extract({run}.payload_json, '$.startedAt') IS NULL)
        )"
    )
}

/// `readDetachedPrompt`.
fn detached_prompt(
    conn: &Connection,
    thread_id: &ThreadId,
    projection: &Projection,
    options: &SnapshotOptions,
) -> Result<Option<DetachedPrompt>> {
    let visible = &projection.visible_turn_items;
    let Some(first) = visible.first() else {
        return Ok(None);
    };
    if !options.detach_prompt
        || visibility::inherited_fork(&projection.thread).is_some()
        || visible.iter().any(|row| {
            row.visibility != talia_contracts::OrchestrationV2ThreadProjectionVisibleTurnItemsItemVisibility::Local
                || item::is_user_turn(&row.item)
        })
    {
        return Ok(None);
    }
    // The prompt must start the turn the window is inside: a later turn start
    // means the window belongs to a different turn.
    let sql = format!(
        "SELECT CASE
            WHEN length(CAST(item.payload_json AS BLOB)) <= :max_bytes
            THEN item.payload_json
          END AS payload_json,
          length(CAST(item.payload_json AS BLOB)) AS payload_length, EXISTS (
          SELECT 1 FROM orchestration_v2_projection_turn_items AS earlier
          LEFT JOIN orchestration_v2_projection_runs AS earlier_run
            ON earlier_run.run_id = earlier.run_id
          WHERE earlier.thread_id = :thread AND earlier.ordinal < item.ordinal
            AND {earlier}
        ) AS has_earlier, CASE
          -- The nearest turn start decides. One an agent sent is a later turn
          -- than any user prompt below it.
          WHEN json_extract(item.payload_json, '$.createdBy') IS NOT 'user' THEN 1
          ELSE EXISTS (
            -- A notification starts a turn only as its run's first input.
            SELECT 1 FROM orchestration_v2_projection_turn_items AS boundary
              INDEXED BY orchestration_v2_projection_turn_items_thread_type_idx
            JOIN orchestration_v2_projection_runs AS boundary_run
              ON boundary_run.run_id = boundary.run_id
            WHERE boundary.thread_id = :thread AND boundary.type = 'notification'
              AND boundary.ordinal > item.ordinal AND boundary.ordinal <= :first
              AND boundary_run.status NOT IN ('rolled_back', 'queued')
              AND NOT EXISTS (
                SELECT 1 FROM orchestration_v2_projection_turn_items AS prior_input
                WHERE prior_input.run_id = boundary.run_id
                  AND prior_input.type IN ('user_message', 'notification')
                  AND prior_input.ordinal < boundary.ordinal
              )
          ) OR EXISTS (
            SELECT 1 FROM orchestration_v2_projection_turn_items AS boundary
              INDEXED BY orchestration_v2_projection_turn_items_user_message_idx
            LEFT JOIN orchestration_v2_projection_runs AS boundary_run
              ON boundary_run.run_id = boundary.run_id
            WHERE boundary.thread_id = :thread AND boundary.type = 'user_message'
              AND boundary.ordinal > item.ordinal AND boundary.ordinal <= :first
              AND json_extract(boundary.payload_json, '$.inputIntent')
                IN ('turn_start', 'queued_turn')
              AND {boundary}
          )
        END AS crosses_turn
        FROM orchestration_v2_projection_turn_items AS item
          INDEXED BY orchestration_v2_projection_turn_items_user_message_idx
        LEFT JOIN orchestration_v2_projection_runs AS run ON run.run_id = item.run_id
        WHERE item.thread_id = :thread AND item.type = 'user_message'
          AND item.ordinal < :first
          AND json_extract(item.payload_json, '$.inputIntent') IN ('turn_start', 'queued_turn')
          AND {own}
        ORDER BY item.ordinal DESC
        LIMIT 1",
        earlier = visible_row("earlier", "earlier_run"),
        boundary = visible_row("boundary", "boundary_run"),
        own = visible_row("item", "run"),
    );
    let mut statement = conn.prepare_cached(&sql)?;
    let first_ordinal = i64::try_from(item::ordinal(&first.item)).unwrap_or(i64::MAX);
    let row = statement
        .query_row(
            talia_store::rusqlite::named_params! {
                ":thread": thread_id.as_str(),
                ":first": first_ordinal,
                ":max_bytes": policy::DETACHED_PROMPT_MAX_BYTES,
            },
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            },
        )
        .optional()?;
    // A prompt too large to share the window's budget stays behind the cursor.
    let Some((Some(payload), length, has_earlier, 0)) = row else {
        return Ok(None);
    };
    if length > policy::DETACHED_PROMPT_MAX_BYTES {
        return Ok(None);
    }
    let item = talia_json::from_str(&payload).map_err(crate::error::invalid)?;
    Ok(Some(DetachedPrompt {
        item: Item::new(item),
        has_earlier: has_earlier == 1,
    }))
}

/// What a client asked of a snapshot window.
#[derive(Clone, Debug)]
pub struct SnapshotOptions {
    pub row_limit: i64,
    pub user_turn_limit: Option<i64>,
    pub prune_off_window_messages: bool,
    /// Give a window inside a long turn the prompt that started it.
    pub detach_prompt: bool,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub snapshot_sequence: u64,
    pub projection: Projection,
    pub detached_prompt: Option<DetachedPrompt>,
}

/// The whole thread, without the window (`getThreadProjection`). A deleted
/// thread is still readable here.
pub fn projection(conn: &Connection, thread_id: &ThreadId) -> Result<Projection> {
    thread_with_history(conn, thread_id, &HashSet::new(), None, false)
}

/// What a history page reads of a thread: its items, the inherited ones
/// included, and what decides which of them show.
pub fn history_projection(conn: &Connection, thread_id: &ThreadId) -> Result<Projection> {
    thread_with_history(conn, thread_id, &HashSet::new(), None, true)
}

/// The thread's own record and the named lists of it (`getThreadRecords`): no
/// inherited history and no visible rows. A deleted thread is gone here.
pub fn thread_records(
    conn: &Connection,
    thread_id: &ThreadId,
    fields: &[RecordField],
) -> Result<Projection> {
    let projection = records::selected(conn, thread_id, |field| fields.contains(&field))?;
    not_deleted(projection, thread_id)
}

/// Deletion keeps the rows for surviving forks; a client reads the thread as
/// gone.
fn not_deleted(projection: Projection, thread_id: &ThreadId) -> Result<Projection> {
    match projection.thread.deleted_at {
        None => Ok(projection),
        Some(_) => Err(Error::NotFound(thread_id.clone())),
    }
}

/// `getThreadSnapshot`.
pub fn snapshot(conn: &Connection, thread_id: &ThreadId) -> Result<Snapshot> {
    let projection = not_deleted(projection(conn, thread_id)?, thread_id)?;
    Ok(Snapshot {
        snapshot_sequence: snapshot_sequence(conn, thread_id)?,
        projection,
        detached_prompt: None,
    })
}

/// The cards of requests still waiting, which outlive their turn's window.
fn pending_cards(conn: &Connection, thread_id: &ThreadId) -> Result<Vec<Item>> {
    named_items(
        conn,
        "SELECT item.payload_json
         FROM orchestration_v2_projection_runtime_requests AS request
         CROSS JOIN orchestration_v2_projection_turn_items AS item
           ON item.node_id = request.node_id
           AND item.type IN ('approval_request', 'user_input_request')
           AND json_extract(item.payload_json, '$.requestId') = request.runtime_request_id
         WHERE request.thread_id = :thread AND request.status = 'pending'
           AND item.thread_id = :thread",
        &[(":thread", Value::Text(thread_id.as_str().to_owned()))],
    )
}

/// `getThreadSnapshotWindow`.
pub fn snapshot_window(
    conn: &Connection,
    thread_id: &ThreadId,
    options: &SnapshotOptions,
) -> Result<Snapshot> {
    let window = Window {
        row_limit: options.row_limit,
        user_turn_limit: options.user_turn_limit,
        prune_off_window_messages: options.prune_off_window_messages,
        ..Window::default()
    };
    let projection = thread_with_history(conn, thread_id, &HashSet::new(), Some(&window), false)?;
    let mut projection = not_deleted(projection, thread_id)?;
    let detached_prompt = detached_prompt(conn, thread_id, &projection, options)?;
    let retained: HashSet<&str> = projection
        .turn_items
        .iter()
        .map(|item| item::id(item).as_str())
        .collect();
    let cards: Vec<Item> = pending_cards(conn, thread_id)?
        .into_iter()
        .filter(|card| !retained.contains(item::id(card).as_str()))
        .collect();
    if !cards.is_empty() {
        projection.turn_items.extend(cards);
        projection
            .turn_items
            .sort_by(|left, right| item::by_ordinal_then_id(left, right));
    }
    Ok(Snapshot {
        snapshot_sequence: snapshot_sequence(conn, thread_id)?,
        projection,
        detached_prompt,
    })
}

/// The threads of items by id, for an anchor whose thread is not named.
pub fn item_thread(conn: &Connection, item_id: &TurnItemId) -> Result<Option<ThreadId>> {
    column::<String>(
        conn,
        "SELECT thread_id
         FROM orchestration_v2_projection_turn_items
         WHERE turn_item_id = ?1
         LIMIT 1",
        [item_id.as_str()],
    )?
    .into_iter()
    .next()
    .map(rows::id)
    .transpose()
}
