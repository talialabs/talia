//! The rows of a thread from some way below a cursor up to it, with what a
//! page asks of those further down, so that a page of a long thread reads no
//! more than that (`selectHistoryPageInWindow`). Only for a thread that shows
//! its own rows alone.

use std::collections::{HashMap, HashSet};

use talia_contracts::{
    OrchestrationV2RunAttemptStatus as AttemptStatus, OrchestrationV2RunStatus as RunStatus,
};
use talia_model::{Run, RunAttempt, RunId, ThreadId, TurnItem};
use talia_store::rusqlite::types::Value as Sql;
use talia_store::rusqlite::{Connection, OptionalExtension};

use crate::error::Result;
use crate::item::{self, Item};
use crate::paging::{Cursor, Prefix};
use crate::projection::VisibleItem;
use crate::read::visible_row;
use crate::records;
use crate::rows::{id_list, named_all, named_items};
use crate::visibility::ItemVisibility;

/// Upstream's buckets of ordinals, which count a thread's items without
/// walking them.
const FINE: u32 = 10;
const COARSE: u32 = 16;

pub(super) struct Window {
    /// Visible rows, oldest first, each at its place in the whole history.
    pub rows: Vec<VisibleItem>,
    /// Every visible interrupt request of the thread.
    pub requests: Vec<VisibleItem>,
    /// `None` when `rows` starts with the thread's first.
    pub below: Option<Below>,
}

/// What is known of the rows under a window.
pub(super) struct Below {
    pub user_turn: bool,
    human_user_message: bool,
    /// Those of the window's runs that had input further down.
    started_runs: HashSet<RunId>,
}

impl Below {
    pub fn prefix(&self) -> Prefix {
        Prefix {
            started_runs: self.started_runs.clone(),
            has_user_turn: self.user_turn,
            has_human_user_message: self.human_user_message,
        }
    }
}

impl Window {
    /// Whether the cursor's own row is here.
    pub fn holds(&self, cursor: &Cursor) -> bool {
        self.rows.iter().any(|row| cursor.names(row))
    }

    /// Whether a person's turn starts before the cursor's row, here or further
    /// down.
    pub fn has_user_turn_before(&self, cursor: &Cursor) -> bool {
        self.below.as_ref().is_some_and(|below| below.user_turn)
            || self
                .rows
                .iter()
                .take_while(|row| !cursor.names(row))
                .any(|row| item::is_user_turn(&row.item))
    }
}

/// The ordinal of the row the cursor names, when the thread has it.
pub(super) fn cursor_ordinal(
    conn: &Connection,
    thread_id: &ThreadId,
    cursor: &Cursor,
) -> Result<Option<i64>> {
    // By its key alone: with the thread in the query SQLite walks the
    // thread's index.
    let found: Option<(String, i64)> = conn
        .prepare_cached(
            "SELECT thread_id, ordinal FROM orchestration_v2_projection_turn_items
             WHERE turn_item_id = ?1",
        )?
        .query_row([cursor.source_item_id.as_str()], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()?;
    Ok(found
        .filter(|(thread, _)| thread == thread_id.as_str())
        .map(|(_, ordinal)| ordinal))
}

/// The ordinal of the row `count` rows under `upper`, when there are so many.
pub(super) fn rows_below(
    conn: &Connection,
    thread_id: &ThreadId,
    upper: i64,
    count: i64,
) -> Result<Option<i64>> {
    Ok(conn
        .prepare_cached(
            "SELECT ordinal FROM orchestration_v2_projection_turn_items
             WHERE thread_id = ?1 AND ordinal < ?2
             ORDER BY ordinal DESC LIMIT 1 OFFSET ?3",
        )?
        .query_row((thread_id.as_str(), upper, count - 1), |row| row.get(0))
        .optional()?)
}

/// The rows from `lower` on, or from the thread's first, up to `upper`.
pub(super) fn read(
    conn: &Connection,
    thread_id: &ThreadId,
    lower: Option<i64>,
    upper: i64,
) -> Result<Window> {
    let params = [(":thread", Sql::Text(thread_id.as_str().to_owned()))];
    let runs: Vec<Run> = named_all(
        conn,
        "SELECT payload_json FROM orchestration_v2_projection_runs
         WHERE thread_id = :thread AND status IN ('rolled_back', 'queued', 'cancelled')",
        &params,
    )?;
    let attempts: Vec<RunAttempt> = named_all(
        conn,
        "SELECT payload_json FROM orchestration_v2_projection_run_attempts
         WHERE thread_id = :thread AND status = 'superseded'
         ORDER BY run_id ASC, attempt_ordinal ASC",
        &params,
    )?;
    let requests = named_items(
        conn,
        "SELECT payload_json FROM orchestration_v2_projection_turn_items
           INDEXED BY orchestration_v2_projection_turn_items_stop_request_idx
         WHERE thread_id = :thread AND type = 'run_interrupt_request'
         ORDER BY ordinal ASC, turn_item_id ASC",
        &params,
    )?;
    let visibility = ItemVisibility::new(
        runs.iter().map(|run| (run, run.status)),
        &attempts,
        &requests,
    );
    let shown = |items: Vec<Item>| items.into_iter().filter(|item| visibility.shows(item));

    let (base, below) = match lower {
        None => (0, None),
        Some(lower) => {
            // The runs whose rows may be hidden.
            let hiding = runs
                .iter()
                .filter(|run| {
                    matches!(
                        run.status,
                        RunStatus::RolledBack | RunStatus::Queued | RunStatus::Cancelled
                    )
                })
                .map(|run| run.id.as_str())
                .chain(
                    attempts
                        .iter()
                        .filter(|attempt| attempt.status == AttemptStatus::Superseded)
                        .map(|attempt| attempt.run_id.as_str()),
                );
            let hiding: HashSet<&str> = hiding.collect();
            let mut hidden = 0;
            if !hiding.is_empty() {
                let ids = id_list(hiding);
                let under = records::item_index_of(conn, thread_id, 0..lower, Some(&ids))?;
                hidden = under.iter().filter(|item| !visibility.shows(item)).count();
            }
            let base = count_below(conn, thread_id, lower)?.saturating_sub(hidden);
            (base, Some(lower))
        }
    };

    let items = records::item_index_of(
        conn,
        thread_id,
        below.unwrap_or(0)..upper.saturating_add(1),
        None,
    )?;
    let rows: Vec<VisibleItem> = shown(items)
        .enumerate()
        .map(|(position, item)| VisibleItem::local(base + position, item))
        .collect();
    let below = match below {
        None => None,
        Some(lower) => Some(facts_below(conn, thread_id, lower, &rows)?),
    };
    let requests = shown(requests.clone())
        .map(|item| VisibleItem::local(0, item))
        .collect();
    Ok(Window {
        rows,
        requests,
        below,
    })
}

/// How many items the thread has under `ordinal`, hidden ones too.
fn count_below(conn: &Connection, thread_id: &ThreadId, ordinal: i64) -> Result<usize> {
    let fine = ordinal >> FINE;
    let coarse = fine >> COARSE;
    let count: i64 = conn
        .prepare_cached(
            "SELECT
               COALESCE((
                 SELECT SUM(item_count) FROM orchestration_v2_projection_turn_item_ordinal_buckets
                 WHERE thread_id = ?1 AND level = 1 AND bucket < ?2
               ), 0)
               + COALESCE((
                 SELECT SUM(item_count) FROM orchestration_v2_projection_turn_item_ordinal_buckets
                 WHERE thread_id = ?1 AND level = 2 AND bucket >= ?3 AND bucket < ?4
               ), 0)
               + (
                 SELECT COUNT(*) FROM orchestration_v2_projection_turn_items
                 WHERE thread_id = ?1 AND ordinal >= ?5 AND ordinal < ?6
               )",
        )?
        .query_row(
            (
                thread_id.as_str(),
                coarse,
                coarse << COARSE,
                fine,
                fine << FINE,
                ordinal,
            ),
            |row| row.get(0),
        )?;
    Ok(usize::try_from(count).unwrap_or(0))
}

/// What a page asks of the rows under `lower`.
fn facts_below(
    conn: &Connection,
    thread_id: &ThreadId,
    lower: i64,
    rows: &[VisibleItem],
) -> Result<Below> {
    let visible = visible_row("item", "run");
    let any = |of: &str| -> Result<bool> {
        let found = conn
            .prepare_cached(&format!(
                "SELECT 1 FROM orchestration_v2_projection_turn_items AS item
                   INDEXED BY orchestration_v2_projection_turn_items_user_message_idx
                 LEFT JOIN orchestration_v2_projection_runs AS run ON run.run_id = item.run_id
                 WHERE item.thread_id = ?1 AND item.type = 'user_message' AND item.ordinal < ?2
                   AND json_extract(item.payload_json, '$.createdBy') = 'user'
                   {of} AND {visible}
                 ORDER BY item.ordinal DESC LIMIT 1"
            ))?
            .query_row((thread_id.as_str(), lower), |_| Ok(()))
            .optional()?;
        Ok(found.is_some())
    };
    let user_turn = any(
        "AND json_extract(item.payload_json, '$.inputIntent') IN ('turn_start', 'queued_turn')",
    )?;
    let human_user_message = user_turn || any("")?;

    let input = rows
        .iter()
        .filter(|row| {
            matches!(
                *row.item,
                TurnItem::UserMessage(_) | TurnItem::Notification(_)
            )
        })
        .filter_map(|row| item::run_id(&row.item));
    let runs: HashMap<&str, &RunId> = input.map(|run| (run.as_str(), run)).collect();
    let mut started_runs = HashSet::new();
    if !runs.is_empty() {
        let ids = id_list(runs.keys().copied());
        let mut statement = conn.prepare_cached(&format!(
            "SELECT DISTINCT item.run_id FROM orchestration_v2_projection_turn_items AS item
               INDEXED BY orchestration_v2_projection_turn_items_run_ordinal_idx
             LEFT JOIN orchestration_v2_projection_runs AS run ON run.run_id = item.run_id
             WHERE item.run_id IN (SELECT value FROM json_each(?1))
               AND item.thread_id = ?2 AND item.ordinal < ?3
               AND item.type IN ('user_message', 'notification') AND {visible}"
        ))?;
        let found = statement.query_map((ids, thread_id.as_str(), lower), |row| {
            row.get::<_, String>(0)
        })?;
        for run in found {
            if let Some(run) = runs.get(run?.as_str()) {
                started_runs.insert((*run).clone());
            }
        }
    }
    Ok(Below {
        user_turn,
        human_user_message,
        started_runs,
    })
}
