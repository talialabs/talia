//! The rows of a snapshot window whose finished work is folded
//! (`retainedWindowRows`, `ProjectionStore.ts:4247`). The SQL is upstream's:
//! it measures how far down the window reaches once work is folded, and folds
//! work there. Turns are planned here, from the rows of the runs that reach
//! into the window.

use std::collections::{HashMap, HashSet};

use talia_contracts::{
    OrchestrationV2RunStatus as RunStatus, OrchestrationV2UserMessageInputIntent as Intent,
};
use talia_model::ThreadId;
use talia_store::rusqlite::types::Value;
use talia_store::rusqlite::{Connection, OptionalExtension as _};

use super::facts::{Attempt, COLUMNS, RAW_COLUMNS, latest_started_run, tool_facts};
use super::{
    DeferredWork, Facts, Fold, Group, Kind, Options, ReplyFacts, Row, WORK_TYPES, deferred_work,
    plan,
};
use crate::error::Result;
use crate::item::{self, Item};
use crate::policy::{INLINE_WORK_ITEM_LIMIT, PAGE, TURN_SNAPSHOT_ROW_LIMIT};
use crate::records::word;
use crate::rows::{bound, id_list};
use crate::window::{
    TURN_ANCHORS, Window, WindowRows, base_params, eligible, eligible_items, selected_rows,
};

type Params = Vec<(&'static str, Value)>;

/// Whether a run is one whose work folds.
fn run_can_fold(run: &str) -> String {
    format!(
        "(
        EXISTS (
          SELECT 1 FROM orchestration_v2_projection_runs
          WHERE run_id = {run} AND status = 'completed'
        ) OR EXISTS (
          SELECT 1 FROM orchestration_v2_projection_run_attempts
          WHERE run_id = {run} AND status = 'superseded'
        )
      )"
    )
}

/// Whether a run is too short to hold a fold.
fn short_run(run: &str) -> String {
    format!(
        "EXISTS (
        SELECT 1 FROM orchestration_v2_projection_turn_item_counts AS counts
        WHERE counts.thread_id = :thread AND counts.run_key = {run}
          AND counts.item_count <= {INLINE_WORK_ITEM_LIMIT}
      )"
    )
}

/// Whether `counts.run_key` has rows from `start` on.
fn run_has_items_since(start: &str) -> String {
    // Without the hint, SQLite can scan the thread's whole tail once per run.
    let items = eligible_items(
        "INDEXED BY orchestration_v2_projection_turn_items_run_ordinal_idx",
        "1",
        true,
    );
    format!(
        "EXISTS (
        SELECT 1 FROM ({items}) AS item
        WHERE item.run_id = counts.run_key AND item.ordinal >= {start}
      )"
    )
}

/// The runs with rows from `start` on.
fn runs_since(start: &str) -> String {
    // The plus keeps DISTINCT off the (thread_id, run_id) index.
    format!(
        "SELECT DISTINCT +run_id AS run_id FROM eligible_scan
        WHERE ordinal >= {start} AND +run_id IS NOT NULL"
    )
}

/// Whether nothing of the thread can fold, so that a folded window is the whole
/// one. The two then differ in one case alone: the oldest live run counts with
/// its hidden rows ([`tail`]), and it has such when it is queued.
pub(crate) fn nothing_folds(conn: &Connection, thread_id: &ThreadId) -> Result<bool> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT NOT EXISTS (
           SELECT 1 FROM orchestration_v2_projection_turn_item_counts AS counts
           WHERE counts.thread_id = ?1 AND counts.run_key <> ''
             AND counts.item_count > {INLINE_WORK_ITEM_LIMIT}
             AND {}
         ) AND NOT EXISTS (
           SELECT 1 FROM orchestration_v2_projection_runs
           WHERE thread_id = ?1 AND status = 'queued'
         )",
        run_can_fold("counts.run_key")
    ))?;
    Ok(statement.query_row([thread_id.as_str()], |row| row.get(0))?)
}

/// Where a window begins by its turns, and what it may fold.
struct Boundary {
    ordinal: i64,
    latest: Option<i64>,
    runs: i64,
    can_fold: bool,
    items: i64,
}

fn boundary(conn: &Connection, eligible: &str, params: &Params) -> Result<Boundary> {
    let runs = PAGE.max_turn_items;
    let sql = format!(
        "{eligible}, {TURN_ANCHORS}, run_sizes AS (
          SELECT run_key, item_count FROM orchestration_v2_projection_turn_item_counts
          WHERE thread_id = :thread AND EXISTS (SELECT 1 FROM user_anchors)
          LIMIT {limit}
        ), totals AS (
          SELECT COUNT(*) AS run_count, COALESCE(SUM(item_count), 0) AS item_count FROM run_sizes
        )
        SELECT ordinal, (SELECT MAX(ordinal) FROM user_anchors) AS latest, run_count, item_count,
          -- Each fold fits in one run. At the count limit, a large run may be unseen.
          CASE WHEN run_count > {runs} THEN 1 ELSE EXISTS (
            SELECT 1 FROM run_sizes WHERE run_key <> ''
              AND item_count > {INLINE_WORK_ITEM_LIMIT}
              AND {can_fold}
          ) END AS can_fold
        FROM boundary CROSS JOIN totals",
        limit = runs + 1,
        can_fold = run_can_fold("run_sizes.run_key"),
    );
    let mut statement = bound(conn, &sql, params)?;
    let mut rows = statement.raw_query();
    Ok(match rows.next()? {
        Some(row) => Boundary {
            ordinal: row.get::<_, Option<i64>>(0)?.unwrap_or(0).max(0),
            latest: row.get(1)?,
            runs: row.get(2)?,
            items: row.get(3)?,
            can_fold: row.get::<_, i64>(4)? == 1,
        },
        None => Boundary {
            ordinal: 0,
            latest: None,
            runs: 0,
            items: 0,
            can_fold: false,
        },
    })
}

/// Rows read to find out that [`tail`] has no answer.
const TAIL_CHECK_ROWS: i64 = 5_000;

/// Whether the rows from the boundary on are too few for [`tail`] to find a full
/// page among them. It counts them from the window index alone, hidden ones too;
/// `tail` asks of every row what hides it.
fn nothing_to_trim(
    conn: &Connection,
    thread_id: &ThreadId,
    boundary: &Boundary,
    tail_rows: i64,
) -> Result<bool> {
    let mut statement = conn.prepare_cached(&format!(
        "WITH by_run AS MATERIALIZED (
           SELECT run_id, COUNT(*) AS items,
             COUNT(CASE WHEN type NOT IN {WORK_TYPES} THEN 1 END) AS visible
           FROM (
             SELECT type, run_id FROM orchestration_v2_projection_turn_items
               INDEXED BY orchestration_v2_projection_turn_items_window_ordinal_idx
             WHERE thread_id = ?1 AND inline_work_output >= 0 AND ordinal >= ?2
             LIMIT {TAIL_CHECK_ROWS}
           )
           GROUP BY run_id
         )
         SELECT COALESCE(SUM(items), 0),
           COALESCE(SUM(CASE WHEN EXISTS (
             SELECT 1 FROM orchestration_v2_projection_runs AS run
             WHERE run.run_id = by_run.run_id
               AND run.status IN ('queued','preparing','starting','running','waiting')
           ) THEN items ELSE visible END), 0),
           COALESCE(SUM(CASE WHEN run_id IS NULL OR {} OR NOT {} THEN items END), 0)
         FROM by_run",
        short_run("by_run.run_id").replace(":thread", "?1"),
        run_can_fold("by_run.run_id")
    ))?;
    let (all, visible, nonfolding): (i64, i64, i64) = statement
        .query_row((thread_id.as_str(), boundary.ordinal), |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
    Ok(all < TAIL_CHECK_ROWS
        && visible < tail_rows
        && visible <= PAGE.max_turn_items
        && nonfolding < tail_rows)
}

/// Where the rows begin that a window can still show, once enough of the later
/// ones are certain to outlast folding; and whether the newest turn alone
/// overfills it.
fn tail(
    conn: &Connection,
    eligible: &str,
    params: &Params,
    boundary: &Boundary,
    bounded_runs: bool,
    fold: Fold,
    tail_rows: i64,
) -> Result<(Option<i64>, bool)> {
    let folds_beside_work = if fold == Fold::Turns {
        format!(
            "AND NOT (
              run_id IS NOT NULL
              AND run_status = 'completed'
              AND COALESCE(attempt_status, '') <> 'superseded'
              AND type IN ('assistant_message', 'subagent', 'checkpoint')
              AND EXISTS (
                SELECT 1 FROM orchestration_v2_projection_turn_items AS work_anchor
                  -- A thread-wide lookup would rescan older runs for each row.
                  INDEXED BY orchestration_v2_projection_turn_items_run_ordinal_idx
                WHERE work_anchor.thread_id = :thread
                  AND work_anchor.run_id = eligible.run_id
                  AND work_anchor.status = 'completed'
                  AND work_anchor.inline_work_output = 0
                  AND work_anchor.type IN {WORK_TYPES}
                  AND work_anchor.ordinal < eligible.ordinal
              )
            )"
        )
    } else {
        String::new()
    };
    let does_not_fold = if bounded_runs {
        format!(
            "run_id NOT IN (
              SELECT run_key FROM orchestration_v2_projection_turn_item_counts AS counts
              WHERE counts.thread_id = :thread AND counts.run_key <> ''
                AND counts.item_count > {INLINE_WORK_ITEM_LIMIT}
                AND {}
            )",
            run_can_fold("counts.run_key")
        )
    } else {
        format!(
            "{} OR NOT {}",
            short_run("eligible_scan.run_id"),
            run_can_fold("eligible_scan.run_id")
        )
    };
    let tail_runs = if bounded_runs {
        format!(
            "SELECT counts.run_key AS run_id
             FROM orchestration_v2_projection_turn_item_counts AS counts
             WHERE counts.thread_id = :thread AND counts.run_key <> ''
               AND {}",
            run_has_items_since("(SELECT ordinal FROM tail)")
        )
    } else {
        runs_since("(SELECT ordinal FROM tail)")
    };
    let sql = format!(
        "{eligible}, live_run AS (
          -- The oldest live run is the one at work; queued runs follow it.
          SELECT live.run_id FROM orchestration_v2_projection_runs AS live
          WHERE live.thread_id = :thread
            AND live.status IN ('queued','preparing','starting','running','waiting')
            AND :required_run IS NULL
            AND NOT EXISTS (
              SELECT 1 FROM orchestration_v2_projection_run_attempts
              WHERE run_id = live.run_id AND status = 'superseded'
            )
          ORDER BY +live.ordinal ASC LIMIT 1
        ), visible_tail AS (
          SELECT ordinal FROM (
            SELECT ordinal FROM eligible
            WHERE ordinal >= :boundary
              AND type NOT IN {WORK_TYPES}
              {folds_beside_work}
            ORDER BY ordinal DESC
            LIMIT :tail_rows
          )
          UNION
          SELECT ordinal FROM (
            SELECT live_item.ordinal
            FROM orchestration_v2_projection_turn_items AS live_item
            -- The plus keeps this on the run index, whose ordinal order ends
            -- the walk at the limit.
            WHERE live_item.run_id = (SELECT run_id FROM live_run)
              AND +live_item.thread_id = :thread
              AND live_item.ordinal >= :boundary
              AND live_item.ordinal <= COALESCE(
                (
                  SELECT ordinal FROM orchestration_v2_projection_turn_items
                  WHERE thread_id = :thread
                    AND turn_item_id = :anchor
                  LIMIT 1
                ),
                9223372036854775807
              )
            ORDER BY live_item.ordinal DESC
            LIMIT :tail_rows
          )
          ORDER BY ordinal DESC
          LIMIT :tail_rows
        ), turn AS (
          SELECT (
            SELECT COUNT(*) FROM visible_tail WHERE ordinal >= :latest
          ) > :turn_rows AS long_turn
        ), conversation_tail AS (
          SELECT visible_tail.ordinal FROM visible_tail
          ORDER BY visible_tail.ordinal DESC
          LIMIT 1 OFFSET (
            SELECT MAX(CASE WHEN long_turn THEN :row_limit ELSE :tail_rows END, 1) - 1
            FROM turn
          )
        ), nonfolding_tail AS (
          -- A large folded run can hide a page of short runs behind thousands of
          -- rows. Stop at the first full page or the bound already known.
          SELECT ordinal FROM eligible_scan
          WHERE ordinal >= COALESCE((SELECT ordinal FROM conversation_tail), :boundary)
            AND (run_id IS NULL OR {does_not_fold})
          ORDER BY ordinal DESC
          LIMIT CASE WHEN (SELECT long_turn FROM turn) THEN 0 ELSE :nonfolding END
          OFFSET :tail_rows - 1
        ), tail AS (
          SELECT MAX(ordinal) AS ordinal FROM (
            SELECT ordinal FROM conversation_tail
            UNION ALL
            SELECT ordinal FROM nonfolding_tail
          )
        ), tail_runs AS (
          {tail_runs}
        )
        SELECT MIN(MIN(CASE
          -- A late reply in a short run cannot extend a page that rows which do
          -- not fold have filled.
          WHEN tail.ordinal = (SELECT ordinal FROM nonfolding_tail)
            AND {short_run} THEN tail.ordinal
          WHEN NOT {can_fold} THEN tail.ordinal
          ELSE COALESCE(
            (
              SELECT start.ordinal FROM eligible AS start
              WHERE start.run_id = tail_runs.run_id AND start.type = 'user_message'
                AND start.ordinal <= tail.ordinal
              ORDER BY start.ordinal DESC LIMIT 1
            ),
            (
              SELECT MIN(first.ordinal) FROM orchestration_v2_projection_turn_items AS first
              WHERE first.thread_id = :thread AND first.run_id = tail_runs.run_id
            ),
            tail.ordinal
          )
        END, tail.ordinal)) AS ordinal, (SELECT long_turn FROM turn) AS long_turn
        FROM tail LEFT JOIN tail_runs",
        short_run = short_run("tail_runs.run_id"),
        can_fold = run_can_fold("tail_runs.run_id"),
    );
    let mut params = params.clone();
    params.push((":tail_rows", Value::Integer(tail_rows)));
    params.push((
        ":nonfolding",
        Value::Integer(i64::from(boundary.can_fold && boundary.runs > 1)),
    ));
    let mut statement = bound(conn, &sql, &params)?;
    let mut rows = statement.raw_query();
    Ok(match rows.next()? {
        Some(row) => (row.get(0)?, row.get::<_, Option<i64>>(1)? == Some(1)),
        None => (None, false),
    })
}

/// The runs that reach into the window and could fold, and whether each is
/// completed.
fn candidate_runs(
    conn: &Connection,
    eligible: &str,
    params: &Params,
    bounded_runs: bool,
) -> Result<Vec<(String, bool)>> {
    let reaches = if bounded_runs {
        run_has_items_since(":start")
    } else {
        format!("counts.run_key IN ({})", runs_since(":start"))
    };
    let sql = format!(
        "{eligible}, candidate_runs AS (
          SELECT counts.run_key AS run_id
          FROM orchestration_v2_projection_turn_item_counts AS counts
          WHERE counts.thread_id = :thread AND counts.run_key <> ''
            AND counts.item_count > {INLINE_WORK_ITEM_LIMIT}
            AND {reaches}
        )
        SELECT candidate.run_id, run.status IS 'completed' AS completed
        FROM candidate_runs AS candidate
        LEFT JOIN orchestration_v2_projection_runs AS run ON run.run_id = candidate.run_id
        WHERE (run.status = 'completed' OR EXISTS (
            SELECT 1 FROM orchestration_v2_projection_run_attempts
            WHERE run_id = candidate.run_id AND status = 'superseded'
          ))
          AND EXISTS (
            SELECT 1 FROM orchestration_v2_projection_turn_items AS anchor
              -- The type index scans other runs again for each candidate.
              INDEXED BY orchestration_v2_projection_turn_items_thread_run_idx
            WHERE anchor.thread_id = :thread
              AND anchor.run_id = candidate.run_id
              AND anchor.status = 'completed'
              AND anchor.inline_work_output = 0
              AND anchor.type IN {WORK_TYPES}
          )"
    );
    let mut statement = bound(conn, &sql, params)?;
    let mut rows = statement.raw_query();
    let mut found = Vec::new();
    while let Some(row) = rows.next()? {
        found.push((row.get(0)?, row.get::<_, i64>(1)? == 1));
    }
    Ok(found)
}

/// A row of a completed run, to plan by.
struct RunRow {
    id: String,
    ordinal: u64,
    intent: Option<Intent>,
    facts: Facts,
    reply: ReplyFacts,
}

/// Every row of the completed runs `runs`, by run: also those after the
/// window's end, so that a snapshot that ends inside a turn and the page that
/// opens its fold agree on which replies stay.
fn rows_of_runs(
    conn: &Connection,
    thread_id: &ThreadId,
    runs: &[&str],
) -> Result<HashMap<String, Vec<RunRow>>> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT base.turn_item_id, base.run_id, base.has_parent, base.type, base.status,
           base.ordinal, base.persistent_output, base.attempt_id, base.attempt_status,
           base.input_intent, {}
         FROM (
           SELECT item.turn_item_id, item.run_id, item.parent_item_id IS NOT NULL AS has_parent,
             item.type, item.status, item.ordinal, item.inline_work_output AS persistent_output,
             attempt.attempt_id, attempt.status AS attempt_status,
             CASE WHEN item.type = 'user_message' THEN json_extract(item.payload_json, '$.inputIntent') END AS input_intent,
             {RAW_COLUMNS}
           FROM json_each(?2) AS wanted
           -- Work rows come from the fold index alone, so what tools printed
           -- stays on disk.
           CROSS JOIN orchestration_v2_projection_turn_items AS item
             INDEXED BY orchestration_v2_projection_turn_items_fold_run_idx
             ON item.run_id = wanted.value AND +item.thread_id = ?1
               AND item.inline_work_output >= 0
           LEFT JOIN orchestration_v2_projection_nodes AS node
             -- Through the primary key, each item would read its node's row.
             INDEXED BY orchestration_v2_projection_nodes_root_idx
             ON node.node_id = item.node_id AND node.root_node_id IS NOT NULL
           LEFT JOIN orchestration_v2_projection_run_attempts AS attempt ON attempt.attempt_id = (
             SELECT attempt_id FROM orchestration_v2_projection_run_attempts
             WHERE run_id = item.run_id AND root_node_id = COALESCE(node.root_node_id, item.node_id)
             ORDER BY attempt_ordinal DESC LIMIT 1
           )
           WHERE NOT (
             item.type = 'run_interrupt_result'
             AND attempt.status = 'superseded'
             AND NOT EXISTS (
               SELECT 1 FROM orchestration_v2_projection_turn_items AS request
               WHERE request.thread_id = item.thread_id
                 AND request.run_id = item.run_id
                 AND request.type = 'run_interrupt_request'
                 AND request.status <> 'cancelled'
             )
           )
         ) AS base
         ORDER BY base.ordinal ASC, base.turn_item_id ASC",
        *COLUMNS
    ))?;
    let mut rows = statement.query((thread_id.as_str(), id_list(runs.iter().copied())))?;
    let mut found: HashMap<String, Vec<RunRow>> = HashMap::new();
    while let Some(row) = rows.next()? {
        let kind = Kind::of(row.get_ref(3)?.as_str().unwrap_or_default());
        let attempt: Option<std::sync::Arc<str>> = row.get(7)?;
        let superseded = row.get::<_, Option<String>>(8)?.as_deref() == Some("superseded");
        let facts = Facts {
            kind,
            status: word(row.get_ref(4)?.as_str().unwrap_or_default())?,
            run_status: Some(RunStatus::Completed),
            attempt: attempt.map(|id| Attempt { id, superseded }),
            persistent_output: row.get::<_, i64>(6)? == 1,
            has_parent: row.get(2)?,
        };
        let intent: Option<String> = row.get(9)?;
        found.entry(row.get(1)?).or_default().push(RunRow {
            id: row.get(0)?,
            ordinal: u64::try_from(row.get::<_, i64>(5)?).unwrap_or(0),
            intent: intent.and_then(|intent| word(&intent).ok()),
            facts,
            reply: ReplyFacts {
                unread: matches!(kind, Kind::Command | Kind::DynamicTool),
                ..ReplyFacts::of(row, 10)?
            },
        });
    }
    Ok(found)
}

fn planned(
    conn: &Connection,
    thread_id: &ThreadId,
    run: &str,
    rows: &mut [RunRow],
    options: &Options<'_>,
) -> Result<Vec<Group>> {
    loop {
        let view: Vec<Row<'_>> = rows
            .iter()
            .map(|row| Row {
                thread: thread_id.as_str(),
                id: &row.id,
                ordinal: row.ordinal,
                run: Some(run),
                message: None,
                intent: row.intent,
                facts: &row.facts,
                run_status: row.facts.run_status,
                reply: Some(&row.reply),
            })
            .collect();
        let mut unread = HashSet::new();
        let groups = plan(&view, options, &mut |at| {
            unread.insert(at);
        });
        if unread.is_empty() {
            return Ok(groups);
        }
        let asked = unread.iter().map(|at| rows[*at].id.as_str());
        let mut tools = tool_facts(conn, asked)?;
        for at in unread {
            let row = &mut rows[at];
            row.reply.unread = false;
            if let Some((tool, prepares)) = tools.remove(&row.id) {
                row.reply.tool = tool;
                row.reply.prepares_workspace = prepares;
            }
        }
    }
}

/// The folds of whole turns: what stands for each by its first row's id, and
/// the ids of the rows left out.
#[derive(Default)]
struct Turns {
    folds: HashMap<String, DeferredWork>,
    omitted: Vec<String>,
}

fn fold_turns(
    conn: &Connection,
    thread_id: &ThreadId,
    window: &Window,
    runs: &[&str],
) -> Result<Turns> {
    let latest_run = latest_started_run(conn, thread_id)?;
    let cutoff: Option<i64> = match &window.anchor_item_id {
        None => None,
        Some(anchor) => conn
            .prepare_cached(
                "SELECT ordinal FROM orchestration_v2_projection_turn_items
                 WHERE thread_id = ?1 AND turn_item_id = ?2 LIMIT 1",
            )?
            .query_row([thread_id.as_str(), anchor.as_str()], |row| row.get(0))
            .optional()?,
    };
    let cutoff = cutoff.map_or(u64::MAX, |cutoff| u64::try_from(cutoff).unwrap_or(0));
    let options = Options {
        latest_run: latest_run.as_deref(),
        ..Options::new(Fold::Turns)
    };
    let mut turns = Turns::default();
    for (run, mut rows) in rows_of_runs(conn, thread_id, runs)? {
        for group in planned(conn, thread_id, &run, &mut rows, &options)? {
            let shown = group.rows.iter().map(|at| &rows[*at]);
            let shown: Vec<&RunRow> = shown.filter(|row| row.ordinal <= cutoff).collect();
            // Its first row is the group's, as rows go by ordinal.
            let (Some(anchor), Some(last)) = (shown.first(), shown.last()) else {
                continue;
            };
            if shown.len() <= options.limit {
                continue;
            }
            let has = |kinds: &[Kind]| shown[1..].iter().any(|row| kinds.contains(&row.facts.kind));
            let turn = has(&[Kind::Assistant, Kind::Subagent, Kind::Checkpoint]);
            let last = Row {
                thread: thread_id.as_str(),
                id: &last.id,
                ordinal: last.ordinal,
                run: None,
                message: None,
                intent: None,
                facts: &last.facts,
                run_status: None,
                reply: None,
            };
            let work = deferred_work(
                &last,
                shown.len(),
                turn.then(|| has(&[Kind::Subagent])),
                has(&[Kind::Assistant, Kind::Subagent]),
            )?;
            turns.folds.insert(anchor.id.clone(), work);
            turns
                .omitted
                .extend(shown[1..].iter().map(|row| row.id.clone()));
        }
    }
    Ok(turns)
}

/// `retained(item_rowid, ordinal, turn_item_id)` of a folded window, after
/// `deferred_work(run_id, first_ordinal, last_ordinal, item_count)`, the folds
/// of work alone.
pub(crate) fn retained_rows(
    conn: &Connection,
    thread_id: &ThreadId,
    window: &Window,
    fold: Fold,
) -> Result<WindowRows> {
    rows_by(conn, thread_id, window, fold, true)
}

/// [`retained_rows`]. Without `checks` it asks [`tail`] always, as upstream does.
fn rows_by(
    conn: &Connection,
    thread_id: &ThreadId,
    window: &Window,
    fold: Fold,
    checks: bool,
) -> Result<WindowRows> {
    let eligible = eligible(true);
    let mut params = base_params(thread_id, window);
    let boundary = boundary(conn, &eligible, &params)?;
    // Each run is asked only when the counts showed them all.
    let bounded_runs = boundary.can_fold && boundary.runs <= PAGE.max_turn_items;
    params.push((":boundary", Value::Integer(boundary.ordinal)));
    params.push((
        ":latest",
        boundary.latest.map_or(Value::Null, Value::Integer),
    ));
    let tail_rows = window.row_limit.max(TURN_SNAPSHOT_ROW_LIMIT);
    let (tail_start, long_turn) = if boundary.items > PAGE.max_turn_items
        && window.row_limit >= 0
        && !(checks && nothing_to_trim(conn, thread_id, &boundary, tail_rows)?)
    {
        tail(
            conn,
            &eligible,
            &params,
            &boundary,
            bounded_runs,
            fold,
            tail_rows,
        )?
    } else {
        (None, false)
    };
    params.push((
        ":start",
        Value::Integer(boundary.ordinal.max(tail_start.unwrap_or(0))),
    ));

    let mut turns = Turns::default();
    let plans_turns =
        fold == Fold::Turns && boundary.can_fold && !long_turn && window.row_limit != 0;
    let mut folds_in_sql = boundary.can_fold;
    if plans_turns {
        let runs = candidate_runs(conn, &eligible, &params, bounded_runs)?;
        // Only superseded attempts of unfinished runs are left to SQL.
        folds_in_sql = runs.iter().any(|(_, completed)| !completed);
        let completed: Vec<&str> = runs
            .iter()
            .filter(|(_, completed)| *completed)
            .map(|(run, _)| run.as_str())
            .collect();
        if !completed.is_empty() {
            turns = fold_turns(conn, thread_id, window, &completed)?;
        }
    }
    let keeps = if turns.omitted.is_empty() {
        "1"
    } else {
        params.push((
            ":omitted",
            Value::Text(id_list(turns.omitted.iter().map(String::as_str))),
        ));
        "turn_item_id NOT IN (SELECT value FROM json_each(:omitted))"
    };
    let window_rows = if folds_in_sql {
        let foldable = if plans_turns {
            "(run_status IS NOT 'completed' AND attempt_status = 'superseded')"
        } else {
            "(run_status = 'completed' OR attempt_status = 'superseded')"
        };
        let can_fold = run_can_fold("item.run_id");
        format!(
            "{eligible}, window_runs AS MATERIALIZED (
              -- The plus keeps DISTINCT off the index of runs.
              SELECT DISTINCT +run_id AS run_id FROM orchestration_v2_projection_turn_items
                INDEXED BY orchestration_v2_projection_turn_items_window_ordinal_idx
              WHERE thread_id = :thread AND inline_work_output >= 0 AND ordinal >= :start
                AND run_id IS NOT NULL
            ), blocked_runs AS MATERIALIZED (
              SELECT DISTINCT item.run_id
              FROM window_runs
              -- From the fold index, so that what tools printed stays on disk.
              CROSS JOIN orchestration_v2_projection_turn_items AS item
                INDEXED BY orchestration_v2_projection_turn_items_fold_run_idx
                ON item.run_id = window_runs.run_id AND item.inline_work_output >= 0
              WHERE +item.thread_id = :thread
                -- Only a run that can fold asks whether it is blocked: for a live
                -- run this would read every row it ever wrote.
                AND {can_fold}
                AND ((type IN ('run_interrupt_request', 'run_interrupt_result') AND status <> 'cancelled')
                  OR (type = 'error' AND status = 'failed' AND parent_item_id IS NULL))
            ), work_segments AS (
              SELECT item_rowid, ordinal, turn_item_id, run_id, type, attempt_id,
                MAX(CASE WHEN type = 'user_message' THEN ordinal ELSE 0 END)
                  OVER (PARTITION BY run_id ORDER BY ordinal) AS segment,
                CASE WHEN status = 'completed' AND {foldable}
                  AND type IN {WORK_TYPES}
                  AND inline_work_output = 0
                  AND run_id NOT IN (SELECT run_id FROM blocked_runs)
                  THEN 1 ELSE 0 END AS can_defer
              FROM eligible_scan AS item
              WHERE ordinal >= :start AND {keeps}
            ), deferred_work AS (
              SELECT run_id, segment, attempt_id, MIN(ordinal) AS first_ordinal,
                MAX(ordinal) AS last_ordinal, COUNT(*) AS item_count
              FROM work_segments WHERE can_defer = 1
              GROUP BY run_id, segment, attempt_id HAVING COUNT(*) > {INLINE_WORK_ITEM_LIMIT}
            ), window_items AS NOT MATERIALIZED (
              SELECT item.item_rowid, item.ordinal, item.turn_item_id, item.run_id, item.type
              FROM work_segments item LEFT JOIN deferred_work deferred
                ON deferred.run_id = item.run_id AND deferred.segment = item.segment
                AND deferred.attempt_id IS item.attempt_id
              WHERE (item.can_defer = 0 OR deferred.run_id IS NULL OR item.ordinal = deferred.first_ordinal)
            )"
        )
    } else {
        format!(
            "{eligible}, deferred_work(run_id, first_ordinal, last_ordinal, item_count) AS (
              SELECT NULL, NULL, NULL, NULL WHERE 0
            ), window_items AS NOT MATERIALIZED (
              SELECT item_rowid, ordinal, turn_item_id, run_id, type
              FROM eligible_scan
              WHERE {keeps}
            )"
        )
    };
    Ok(WindowRows {
        cte: format!("{window_rows}, {}", selected_rows(long_turn)),
        params,
        folds: Some(turns.folds),
    })
}

/// The retained items, oldest first, each fold's first row saying so.
pub(crate) fn items(
    conn: &Connection,
    thread_id: &ThreadId,
    rows: &WindowRows,
    turns: &HashMap<String, DeferredWork>,
) -> Result<Vec<Item>> {
    let sql = format!(
        "{}
        SELECT item.payload_json, tail.turn_item_id, deferred.last_ordinal, deferred.item_count
        FROM retained
        CROSS JOIN orchestration_v2_projection_turn_items AS item
          ON item.rowid = retained.item_rowid
        LEFT JOIN deferred_work deferred ON deferred.run_id = item.run_id
          AND deferred.first_ordinal = item.ordinal
        LEFT JOIN orchestration_v2_projection_turn_items tail
          ON tail.turn_item_id = (
            SELECT turn_item_id FROM orchestration_v2_projection_turn_items
            WHERE thread_id = item.thread_id AND ordinal = deferred.last_ordinal
            ORDER BY turn_item_id DESC LIMIT 1
          )
        ORDER BY retained.ordinal ASC, retained.turn_item_id ASC",
        rows.cte
    );
    let mut statement = bound(conn, &sql, &rows.params)?;
    let mut found = statement.raw_query();
    let mut items = Vec::new();
    while let Some(row) = found.next()? {
        let talia_store::Json(mut item) =
            row.get::<_, talia_store::Json<talia_model::TurnItem>>(0)?;
        if let Some(work) = turns.get(item::id(&item).as_str()) {
            item::set_deferred_work(&mut item, work.clone());
        } else if let (Some(last), Some(ordinal), Some(count)) = (
            row.get::<_, Option<String>>(1)?,
            row.get::<_, Option<i64>>(2)?,
            row.get::<_, Option<i64>>(3)?,
        ) {
            let facts = Facts {
                kind: Kind::Other,
                status: item::status(&item),
                run_status: None,
                attempt: None,
                persistent_output: false,
                has_parent: false,
            };
            let last = Row {
                thread: thread_id.as_str(),
                id: &last,
                ordinal: u64::try_from(ordinal).unwrap_or(0),
                run: None,
                message: None,
                intent: None,
                facts: &facts,
                run_status: None,
                reply: None,
            };
            let count = usize::try_from(count).unwrap_or(0);
            let work = deferred_work(&last, count, None, false)?;
            item::set_deferred_work(&mut item, work);
        }
        items.push(Item::new(item));
    }
    Ok(items)
}

/// What a window of the thread keeps, folded and by the ways around it: with
/// [`tail`] asked always, and unfolded when [`nothing_folds`].
#[cfg(test)]
pub(crate) fn ways(
    conn: &Connection,
    thread_id: &ThreadId,
    window: &Window,
    fold: Fold,
) -> Result<(Vec<String>, Vec<Vec<String>>)> {
    let kept = |rows: &WindowRows| -> Result<Vec<String>> {
        let items = items(
            conn,
            thread_id,
            rows,
            rows.folds.as_ref().unwrap_or(&HashMap::new()),
        )?;
        let items = items.iter().map(|item| talia_json::to_string(&**item));
        Ok(items.collect::<std::result::Result<_, _>>()?)
    };
    let slow = kept(&rows_by(conn, thread_id, window, fold, false)?)?;
    let mut ways = vec![kept(&rows_by(conn, thread_id, window, fold, true)?)?];
    if nothing_folds(conn, thread_id)? {
        let whole = crate::window::retained_rows(conn, thread_id, window)?;
        let sql = format!("{} {}", whole.cte, crate::window::RETAINED_ITEMS);
        let items: Vec<talia_model::TurnItem> = crate::rows::named_all(conn, &sql, &whole.params)?;
        let items = items.iter().map(talia_json::to_string);
        ways.push(items.collect::<std::result::Result<_, _>>()?);
    }
    Ok((slow, ways))
}
