//! Which turn items a snapshot window holds (`retainedWindowRows`,
//! `ProjectionStore.ts:4247`). A window whose work is folded is chosen in
//! `fold/window.rs`.

use std::collections::HashMap;

use talia_model::{RunId, ThreadId, TurnItemId};
use talia_store::rusqlite::Connection;
use talia_store::rusqlite::types::Value;

use crate::error::Result;
use crate::fold::{self, DeferredWork, Fold};
use crate::policy;

/// Where a history read starts, in whichever thread of a fork chain.
#[derive(Clone, Debug)]
pub struct HistoryAnchor {
    pub item_id: TurnItemId,
    pub thread_id: ThreadId,
}

#[derive(Clone, Debug, Default)]
pub struct Window {
    pub row_limit: i64,
    /// Take whole turns until this many are a person's.
    pub user_turn_limit: Option<i64>,
    /// Keep only the messages the window needs.
    pub prune_off_window_messages: bool,
    /// The newest item the window may hold.
    pub anchor_item_id: Option<TurnItemId>,
    /// A fork's source is read only through this run.
    pub required_run_id: Option<RunId>,
    pub fork_run_ids_json: Option<String>,
    /// Read the thread's records but none of its items.
    pub suppress_local: bool,
    pub history_anchor: Option<HistoryAnchor>,
    /// Leave finished work behind the first row of it.
    pub fold: Option<Fold>,
}

/// The items history may show, under the column names the window queries use.
/// Folding also asks which attempt a row belongs to.
pub(crate) fn eligible_items(index: &str, index_predicate: &str, folds: bool) -> String {
    let (attempt_columns, attempt_joins) = if folds {
        (
            ",
    attempt.attempt_id, attempt.status AS attempt_status",
            "
  LEFT JOIN orchestration_v2_projection_nodes AS node ON node.node_id = item.node_id
  LEFT JOIN orchestration_v2_projection_run_attempts AS attempt ON attempt.attempt_id = (
    SELECT attempt_id FROM orchestration_v2_projection_run_attempts
    WHERE run_id = item.run_id AND root_node_id = COALESCE(node.root_node_id, item.node_id)
    ORDER BY attempt_ordinal DESC LIMIT 1
  )",
        )
    } else {
        ("", "")
    };
    format!(
        "
  SELECT item.rowid AS item_rowid, item.payload_json, item.ordinal, item.turn_item_id,
    item.run_id, item.node_id, item.type, item.status, item.inline_work_output,
    run.status AS run_status{attempt_columns}
  FROM orchestration_v2_projection_turn_items AS item {index}
  LEFT JOIN orchestration_v2_projection_runs AS run
    ON run.run_id = item.run_id{attempt_joins}
  WHERE item.thread_id = :thread
    AND {index_predicate}
    AND item.ordinal <= COALESCE(
      (
        SELECT ordinal
        FROM orchestration_v2_projection_turn_items
        WHERE thread_id = :thread
          AND turn_item_id = :anchor
        LIMIT 1
      ),
      9223372036854775807
    )
    -- The fork cutoff below filters rewound runs; undelivered queued input stays hidden.
    AND (
      :required_run IS NOT NULL
      OR run.status IS NULL
      OR run.status <> 'rolled_back'
    )
    AND NOT (
      item.type = 'user_message'
      AND (
        COALESCE(run.status IN ('queued', 'cancelled'), 0)
        OR (
          run.status = 'rolled_back'
          AND EXISTS (
            SELECT 1
            FROM orchestration_v2_projection_run_attempts AS attempt
            WHERE attempt.run_id = run.run_id
              AND attempt.status = 'cancelled'
          )
        )
      )
      -- Read the intent through a second cursor. Naming item.payload_json in this
      -- filter stops the window index of migration 139 from covering a scan.
      AND (
        SELECT json_extract(input.payload_json, '$.inputIntent')
        FROM orchestration_v2_projection_turn_items AS input
        WHERE input.rowid = item.rowid
      ) = 'queued_turn'
      AND (run.status = 'queued' OR json_extract(run.payload_json, '$.startedAt') IS NULL)
    )
    AND (
      :required_run IS NULL
      OR (
        item.run_id IS NULL
        AND EXISTS (
          SELECT 1
          FROM orchestration_v2_projection_threads AS source_thread
          WHERE source_thread.thread_id = item.thread_id
            AND json_extract(source_thread.payload_json, '$.historyOrigin') = 'v1_import'
        )
      )
      OR (
        run.ordinal <= (
          SELECT required_run.ordinal
          FROM orchestration_v2_projection_runs AS required_run
          WHERE required_run.thread_id = item.thread_id
            AND required_run.run_id = :required_run
          LIMIT 1
        )
        AND run.run_id IN (SELECT value FROM json_each(:fork_runs))
      )
    )
    AND NOT (
      item.type = 'run_interrupt_result'
      AND EXISTS (
        SELECT 1
        FROM orchestration_v2_projection_run_attempts AS attempt
        WHERE attempt.run_id = item.run_id
          AND attempt.root_node_id = item.node_id
          AND attempt.status = 'superseded'
      )
      AND NOT EXISTS (
        SELECT 1
        FROM orchestration_v2_projection_turn_items AS request
        WHERE request.thread_id = item.thread_id
          AND request.run_id = item.run_id
          AND request.type = 'run_interrupt_request' AND request.status <> 'cancelled'
      )
    )"
    )
}

/// The `WITH` clause that ends in `retained(item_rowid, ordinal, turn_item_id)`,
/// and the values it names.
pub struct WindowRows {
    pub cte: String,
    pub params: Vec<(&'static str, Value)>,
    /// Of a folded window, the folds that hold more than work by the id of
    /// their first row. The others are the clause's `deferred_work`.
    pub folds: Option<HashMap<String, DeferredWork>>,
}

pub(crate) fn optional(value: Option<&str>) -> Value {
    value.map_or(Value::Null, |text| Value::Text(text.to_owned()))
}

/// `eligible`, and `eligible_scan`: the same read from migration 139's window
/// index, which holds every column a scan by ordinal reads.
pub(crate) fn eligible(folds: bool) -> String {
    format!(
        "WITH eligible AS NOT MATERIALIZED ({}),
        eligible_scan AS NOT MATERIALIZED ({})",
        eligible_items("", "1", folds),
        eligible_items(
            "INDEXED BY orchestration_v2_projection_turn_items_window_ordinal_idx",
            "item.inline_work_output >= 0",
            folds,
        ),
    )
}

pub(crate) fn base_params(thread_id: &ThreadId, window: &Window) -> Vec<(&'static str, Value)> {
    vec![
        (":thread", Value::Text(thread_id.as_str().to_owned())),
        (
            ":anchor",
            optional(window.anchor_item_id.as_ref().map(TurnItemId::as_str)),
        ),
        (
            ":required_run",
            optional(window.required_run_id.as_ref().map(RunId::as_str)),
        ),
        (
            ":fork_runs",
            Value::Text(
                window
                    .fork_run_ids_json
                    .clone()
                    .unwrap_or_else(|| "[]".to_owned()),
            ),
        ),
        (
            ":user_turn_limit",
            window.user_turn_limit.map_or(Value::Null, Value::Integer),
        ),
        (
            ":user_anchor_limit",
            Value::Integer(window.user_turn_limit.unwrap_or(0) + 2),
        ),
        (":raw_limit", Value::Integer(policy::MAX_RAW_TURNS + 2)),
        (":row_limit", Value::Integer(window.row_limit)),
        (":turn_rows", Value::Integer(policy::PAGE.max_turn_items)),
        (
            ":turn_row_limit",
            Value::Integer(policy::TURN_SNAPSHOT_ROW_LIMIT),
        ),
    ]
}

/// The turn starts the window is measured by, up to `boundary(ordinal)`, where
/// its rows begin, and `user_anchors(ordinal)`.
pub(crate) const TURN_ANCHORS: &str = "run_starts AS (
          -- A wake (PR watch, task completion) starts its run with a notification
          -- instead of a user message. Read the first input of each run, newest
          -- run first, and add the notifications to the user-message turn starts.
          -- A run without an eligible first input is skipped, so it cannot hide
          -- older turns.
          SELECT start.ordinal, start.type
          FROM orchestration_v2_projection_runs AS recent_run
          CROSS JOIN eligible AS start ON start.item_rowid = (
            SELECT first_input.rowid
            FROM orchestration_v2_projection_turn_items AS first_input
            WHERE first_input.run_id = recent_run.run_id
              AND first_input.type IN ('user_message', 'notification')
            ORDER BY first_input.ordinal
            LIMIT 1
          )
          WHERE recent_run.thread_id = :thread
            AND recent_run.ordinal <= COALESCE(
              (
                SELECT anchor_run.ordinal
                FROM orchestration_v2_projection_turn_items AS anchor_item
                JOIN orchestration_v2_projection_runs AS anchor_run
                  ON anchor_run.run_id = anchor_item.run_id
                WHERE anchor_item.thread_id = :thread
                  AND anchor_item.turn_item_id = :anchor
                LIMIT 1
              ),
              9223372036854775807
            )
            AND :user_turn_limit IS NOT NULL
          ORDER BY recent_run.ordinal DESC
          LIMIT :raw_limit
        ), turn_anchors AS (
          SELECT ordinal, payload_json
          FROM (
            SELECT ordinal, payload_json
            FROM eligible
            WHERE type = 'user_message'
              AND json_extract(payload_json, '$.inputIntent') IN ('turn_start', 'queued_turn')
              AND :user_turn_limit IS NOT NULL
            ORDER BY ordinal DESC
            LIMIT :raw_limit
          )
          UNION ALL
          SELECT ordinal, NULL FROM run_starts WHERE type = 'notification'
          ORDER BY ordinal DESC
          LIMIT :raw_limit
        ), user_anchors AS (
          SELECT ordinal
          FROM turn_anchors
          WHERE json_extract(payload_json, '$.createdBy') = 'user'
          ORDER BY ordinal DESC
          LIMIT :user_anchor_limit
        ), boundary AS (
          SELECT CASE
            WHEN COUNT(*) >= :user_anchor_limit THEN MIN(ordinal)
            WHEN (SELECT COUNT(*) FROM turn_anchors) >= :raw_limit
              THEN (SELECT MIN(ordinal) FROM turn_anchors)
            ELSE 0
          END AS ordinal
          FROM user_anchors
        )";

/// From `window_items` to `retained`. A `long_turn` takes the row limit
/// whatever fits.
pub(crate) fn selected_rows(long_turn: bool) -> String {
    let long_turn = if long_turn {
        "\n            WHEN 1 THEN :row_limit"
    } else {
        ""
    };
    format!(
        "latest_user_turn AS (
          -- Mirrors selectOlderTimelinePage: whole turns while the newest user
          -- turn fits the turn row budget, otherwise the window pages from inside
          -- that turn with the row limit.
          SELECT COUNT(*) AS row_count
          FROM (
            SELECT 1
            FROM window_items
            WHERE ordinal >= :latest
            LIMIT :turn_rows + 1
          )
        ), selected AS (
          -- Choose and sort rows by id, then fetch payloads in that order.
          SELECT item_rowid, ordinal, turn_item_id, run_id, type
          FROM window_items
          WHERE ordinal >= :start
          ORDER BY ordinal DESC, turn_item_id DESC
          LIMIT CASE
            WHEN :row_limit = 0 THEN 0{long_turn}
            WHEN (SELECT row_count FROM latest_user_turn) BETWEEN 1 AND :turn_rows
              THEN :turn_row_limit
            ELSE :row_limit
          END
        ), retained AS MATERIALIZED (
          SELECT item_rowid, ordinal, turn_item_id FROM selected
          UNION
          SELECT request.rowid AS item_rowid, request.ordinal, request.turn_item_id
          FROM orchestration_v2_projection_turn_items AS request
          WHERE request.run_id IN (
              SELECT run_id FROM selected
              WHERE type = 'run_interrupt_result' AND run_id IS NOT NULL
            )
            AND request.type = 'run_interrupt_request' AND request.status <> 'cancelled'
          UNION
          SELECT latest.item_rowid, latest.ordinal, latest.turn_item_id
          FROM (
            SELECT rowid AS item_rowid, ordinal, turn_item_id
            FROM orchestration_v2_projection_turn_items
            WHERE thread_id = :thread
              AND :anchor IS NULL
              AND :required_run IS NULL
            ORDER BY ordinal DESC, turn_item_id DESC
            LIMIT 1
          ) AS latest
          ORDER BY ordinal ASC, turn_item_id ASC
        )"
    )
}

pub fn retained_rows(
    conn: &Connection,
    thread_id: &ThreadId,
    window: &Window,
) -> Result<WindowRows> {
    if let Some(fold) = window.fold
        && !fold::window::nothing_folds(conn, thread_id)?
    {
        return fold::window::retained_rows(conn, thread_id, window, fold);
    }
    let eligible = eligible(false);
    let mut params = base_params(thread_id, window);
    // Resolved apart from the rows: repeating the clause exceeds SQLite's
    // subquery limit.
    let anchors = format!(
        "{eligible}, {TURN_ANCHORS}
        SELECT ordinal, (SELECT MAX(ordinal) FROM user_anchors) AS latest FROM boundary"
    );
    let mut statement = conn.prepare_cached(&anchors)?;
    for (name, value) in &params {
        if let Some(index) = statement.parameter_index(name)? {
            statement.raw_bind_parameter(index, value)?;
        }
    }
    let mut rows = statement.raw_query();
    let (start, latest): (Option<i64>, Option<i64>) = match rows.next()? {
        Some(row) => (row.get(0)?, row.get(1)?),
        None => (None, None),
    };
    params.push((":start", Value::Integer(start.unwrap_or(0).max(0))));
    params.push((":latest", latest.map_or(Value::Null, Value::Integer)));

    let cte = format!(
        "{eligible}, window_items AS NOT MATERIALIZED (
          SELECT item_rowid, ordinal, turn_item_id, run_id, type
          FROM eligible_scan
        ), {}",
        selected_rows(false)
    );
    Ok(WindowRows {
        cte,
        params,
        folds: None,
    })
}

/// The payloads of the retained rows, oldest first.
pub const RETAINED_ITEMS: &str = "
    SELECT item.payload_json
    FROM retained
    CROSS JOIN orchestration_v2_projection_turn_items AS item
      ON item.rowid = retained.item_rowid
    ORDER BY retained.ordinal ASC, retained.turn_item_id ASC";
