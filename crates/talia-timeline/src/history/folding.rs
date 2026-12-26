//! Pages whose finished work is folded, and the pages of one opened fold
//! (`selectHistoryPageRows`, `selectDeferredWorkPage`).

use std::collections::{HashMap, HashSet};

use talia_contracts::OrchestrationV2RunStatus as RunStatus;
use talia_model::{ThreadId, TurnItem};
use talia_store::rusqlite::Connection;

use crate::error::{Error, Result};
use crate::fold::{
    self, DeferredWork, Facts, FactsOf, Fold, Group, Kind, Options, ReplyFacts, Row, RunKey,
    Subagents, reply_facts, tool_facts,
};
use crate::item;
use crate::paging::{Cursor, Prefix, turn_starts};
use crate::policy::{self, PagePolicy};
use crate::projection::{Visibility, VisibleItem};
use crate::rows::id_list;

/// How the pages of one read fold.
#[derive(Clone, Copy)]
pub(super) struct Folding<'a> {
    pub fold: Fold,
    pub facts: &'a FactsOf,
    /// Work of up to this many rows stays.
    pub limit: usize,
    /// The entry that stays in sight, by its id or its message's.
    pub retain: Option<&'a str>,
    /// See [`fold::latest_started_run`].
    pub latest_run: Option<&'a str>,
}

/// A history without the rows that its folds hide.
pub(super) struct Kept {
    /// Each at its place in the whole history.
    pub rows: Vec<VisibleItem>,
    /// What stands for the hidden rows, by the place of the first of them.
    pub folds: HashMap<u64, DeferredWork>,
    /// Where the rows before the cursor end.
    pub end: usize,
}

/// Of a row that no item is behind, such as the mark of a fork.
static NOTHING: Facts = Facts {
    kind: Kind::Other,
    status: talia_contracts::OrchestrationV2TurnItemStatus::Completed,
    run_status: None,
    attempt: None,
    persistent_output: false,
    has_parent: false,
};

fn rows_of<'a>(history: &'a [VisibleItem], facts: &'a FactsOf) -> Vec<Row<'a>> {
    let rows = history.iter().map(|row| {
        let facts = facts.get(row.source_item_id.as_str()).unwrap_or(&NOTHING);
        Row {
            thread: row.source_thread_id.as_str(),
            id: row.source_item_id.as_str(),
            ordinal: item::ordinal(&row.item),
            run: item::run_id(&row.item).map(|run| run.as_str()),
            message: item::message_id(&row.item).map(|id| id.as_str()),
            intent: match &*row.item {
                TurnItem::UserMessage(message) => Some(message.input_intent),
                _ => None,
            },
            facts,
            run_status: facts.run_status,
            reply: None,
        }
    });
    rows.collect()
}

/// `selectTurnFoldCandidateRuns`: the runs near the cursor whose turns could
/// fold. What their replies say decides, and is read of no others.
fn candidate_runs<'a>(
    history: &[VisibleItem],
    rows: &[Row<'a>],
    folding: &Folding<'_>,
    cursor: &Cursor,
    policy: &PagePolicy,
    prefix: Option<&Prefix>,
) -> Vec<RunKey<'a>> {
    let end = cursor.end_index(history);
    if end == 0 {
        return Vec::new();
    }
    let mut omitted: HashSet<usize> = HashSet::new();
    let mut foldable: HashSet<RunKey<'a>> = HashSet::new();
    for group in fold::candidate_groups(rows, folding.limit) {
        let rest = &group[1..];
        omitted.extend(
            rest.iter()
                .filter(|at| !fold::is_named(&rows[**at], folding.retain)),
        );
        if rest.iter().any(|at| rows[*at].is_foldable_beside_work()) {
            foldable.extend(rows[group[0]].run_key());
        }
    }
    if foldable.is_empty() {
        return Vec::new();
    }

    let before = &history[..end];
    let starts = turn_starts(before, prefix);
    let has_user_turns = prefix.is_some_and(|prefix| prefix.has_user_turn)
        || before.iter().any(|row| item::is_user_turn(&row.item));
    let max_items = if has_user_turns {
        policy.max_turn_items
    } else {
        policy.max_items
    };
    let mut selected = Vec::new();
    let mut select = |row: Option<&Row<'a>>| {
        // Each run once, in the order they come.
        if let Some(key) = row.and_then(Row::run_key)
            && foldable.remove(&key)
        {
            selected.push(key);
        }
    };
    // The cursor's own row may be one that folds.
    select(rows.get(end));
    let (mut kept, mut user_turns, mut raw_turns) = (0, 0, 0);
    for at in (0..end).rev() {
        let turns_full = has_user_turns
            && (user_turns >= policy.max_user_turns || raw_turns >= policy.max_raw_turns);
        if kept > 0 && (kept >= max_items || turns_full) {
            break;
        }
        select(Some(&rows[at]));
        kept += i64::from(!omitted.contains(&at));
        user_turns += i64::from(item::is_user_turn(&history[at].item));
        raw_turns += i64::from(starts[at]);
    }
    selected
}

/// Plans the folds of `rows` with what the replies of `runs` say, and reads of
/// their tool calls only what the plan asks for.
fn planned(
    conn: &Connection,
    rows: &[Row<'_>],
    options: &Options<'_>,
    runs: &[RunKey<'_>],
) -> Result<Vec<Group>> {
    if runs.is_empty() {
        return Ok(fold::plan(rows, options, &mut |_| {}));
    }
    let mut replies = reply_facts(conn, runs)?;
    let looked_at: HashSet<&RunKey<'_>> = runs.iter().collect();
    for row in rows {
        if matches!(row.facts.kind, Kind::Command | Kind::DynamicTool)
            && row.run_key().is_some_and(|run| looked_at.contains(&run))
        {
            let unread = ReplyFacts {
                unread: true,
                ..ReplyFacts::default()
            };
            replies.insert(row.id.to_owned(), unread);
        }
    }
    loop {
        let view = rows.iter().map(|row| Row {
            reply: replies.get(row.id),
            ..row.clone()
        });
        let view: Vec<Row<'_>> = view.collect();
        let mut unread = HashSet::new();
        let groups = fold::plan(&view, options, &mut |at| {
            unread.insert(rows[at].id);
        });
        if unread.is_empty() {
            return Ok(groups);
        }
        let mut tools = tool_facts(conn, unread.iter().copied())?;
        for id in unread {
            let (tool, prepares_workspace) = tools.remove(id).unwrap_or_default();
            let read = ReplyFacts {
                tool,
                prepares_workspace,
                ..ReplyFacts::default()
            };
            replies.insert(id.to_owned(), read);
        }
    }
}

/// Folds `history` for the page before `cursor`.
pub(super) fn kept(
    conn: &Connection,
    history: &[VisibleItem],
    folding: &Folding<'_>,
    cursor: &Cursor,
    policy: &PagePolicy,
    prefix: Option<&Prefix>,
) -> Result<Kept> {
    let rows = rows_of(history, folding.facts);
    let mut options = Options {
        limit: folding.limit,
        latest_run: folding.latest_run,
        ..Options::new(folding.fold)
    };
    let mut runs = Vec::new();
    if folding.fold == Fold::Turns {
        runs = candidate_runs(history, &rows, folding, cursor, policy, prefix);
        options.runs = Some(runs.iter().copied().collect());
    }
    let groups = planned(conn, &rows, &options, &runs)?;
    let folded = fold::fold(&rows, groups, folding.fold, folding.retain)?;

    let kept = history.iter().enumerate();
    let kept: Vec<VisibleItem> = kept
        .filter(|(at, _)| !folded.omitted.contains(at))
        .map(|(_, row)| row.clone())
        .collect();
    // Folding can hide the cursor's row: a snapshot folds no work in a thread
    // with no user turn. The page then ends at the first row kept from the
    // cursor on.
    let end = history
        .get(cursor.end_index(history))
        .map_or(kept.len(), |row| {
            kept.partition_point(|kept| kept.position < row.position)
        });
    let folds = folded.anchors.into_iter();
    Ok(Kept {
        folds: folds
            .map(|(at, work)| (history[at].position, work))
            .collect(),
        rows: kept,
        end,
    })
}

/// Names the row that says that old tool calls of a thread were deleted.
pub const DELETED_STEPS: &str = "deleted-steps:";

fn lost_steps(conn: &Connection, thread: &str) -> Result<bool> {
    let sql = "SELECT EXISTS (SELECT 1 FROM orchestration_v2_projection_metadata
        WHERE projection_name = ?1)";
    let mark = format!("{DELETED_STEPS}{thread}");
    Ok(conn.query_row(sql, [mark], |row| row.get(0))?)
}

/// The rows behind the fold whose first row is `anchor`, from there up to the
/// cursor.
pub(super) fn opened(
    conn: &Connection,
    history: &[VisibleItem],
    facts: &FactsOf,
    cursor: &Cursor,
    anchor: Option<&str>,
) -> Result<Vec<VisibleItem>> {
    let end = cursor.end_index(history);
    let anchor = anchor.ok_or(Error::InvalidCursor)?;
    let mut rows = rows_of(history, facts);
    let found = { history.iter() }.position(|row| row.source_item_id.as_str() == anchor);
    let Some(start) = found else {
        // Old tool calls are deleted without an event, so a client can still
        // show their fold. It gets the rest of the fold's run (upstream
        // 82b9c8121, after the pin, which does so for any row it cannot find).
        if !lost_steps(conn, &cursor.source_thread_id)? {
            return Err(Error::InvalidCursor);
        }
        let run = { rows[..end].iter() }
            .rfind(|row| row.thread == cursor.source_thread_id)
            .map(|row| row.run);
        let left = rows[..end].iter().zip(history).filter(|(row, _)| {
            row.thread == cursor.source_thread_id
                && Some(row.run) == run
                && (cursor.deferred_turn || row.is_finished_work())
        });
        return Ok(left.map(|(_, row)| row.clone()).collect());
    };
    if start >= end {
        return Err(Error::InvalidCursor);
    }
    if !cursor.deferred_turn {
        let anchor = &rows[start];
        let attempt = |row: &Row<'_>| row.facts.attempt.as_ref().map(|it| it.id.clone());
        let among = rows[start..end].iter().zip(&history[start..end]);
        return Ok(among
            .filter(|(row, _)| {
                row.thread == anchor.thread
                    && row.run == anchor.run
                    && attempt(row) == attempt(anchor)
                    && row.is_finished_work()
            })
            .map(|(_, row)| row.clone())
            .collect());
    }

    let run = rows[start].run_key().ok_or(Error::InvalidCursor)?;
    // Undo on a fork's source rolls back a run that the fork still inherits.
    // Only a completed one was ever folded, so here it is completed again.
    if history[start].visibility == Visibility::Inherited
        && rows[start].run_status == Some(RunStatus::RolledBack)
    {
        for (row, shown) in rows.iter_mut().zip(history) {
            if shown.visibility == Visibility::Inherited && row.run_key() == Some(run) {
                row.run_status = Some(RunStatus::Completed);
            }
        }
    }
    let options = Options {
        // What was folded opens, however few of its rows are left.
        limit: 0,
        // As the cursor says, and not as the newest run would now: undoing that
        // one must not lose the subagents hidden when this fold was made.
        subagents: if cursor.deferred_subagents == Some(false) {
            Subagents::Excluded
        } else {
            Subagents::Included
        },
        runs: Some(HashSet::from([run])),
        ..Options::new(Fold::Turns)
    };
    let group = planned(conn, &rows, &options, &[run])?
        .into_iter()
        .find(|group| group.rows.first() == Some(&start))
        .ok_or(Error::InvalidCursor)?;
    let behind = group.rows.into_iter().filter(|at| *at < end);
    Ok(behind.map(|at| history[at].clone()).collect())
}

/// From the first to the last ordinal of the runs with rows between `lower` and
/// `higher` that are long enough to fold: folding needs every row of a run, its
/// stops and failures as well as the size of its groups.
pub(super) fn whole_runs(
    conn: &Connection,
    thread_id: &ThreadId,
    lower: i64,
    higher: i64,
) -> Result<Option<(i64, i64)>> {
    let limit = policy::INLINE_WORK_ITEM_LIMIT;
    let mut statement = conn.prepare_cached(&format!(
        "WITH near AS MATERIALIZED (
           -- The plus keeps DISTINCT off the index of runs.
           SELECT DISTINCT +item.run_id AS run_id
           FROM orchestration_v2_projection_turn_items AS item
             INDEXED BY orchestration_v2_projection_turn_items_window_ordinal_idx
           WHERE item.thread_id = ?1 AND item.inline_work_output >= 0
             AND item.ordinal >= ?2 AND item.ordinal <= ?3 AND item.run_id IS NOT NULL
         ), long AS MATERIALIZED (
           SELECT near.run_id FROM near
           WHERE EXISTS (
             SELECT 1 FROM orchestration_v2_projection_turn_item_counts AS counts
             WHERE counts.thread_id = ?1 AND counts.run_key = near.run_id
               AND counts.item_count > {limit}
           ) AND (
             EXISTS (
               SELECT 1 FROM orchestration_v2_projection_runs
               WHERE run_id = near.run_id AND status = 'completed'
             ) OR EXISTS (
               SELECT 1 FROM orchestration_v2_projection_run_attempts
               WHERE run_id = near.run_id AND status = 'superseded'
             )
           )
         )
         SELECT
           MIN((SELECT MIN(ordinal) FROM orchestration_v2_projection_turn_items
             WHERE run_id = long.run_id)),
           MAX((SELECT MAX(ordinal) FROM orchestration_v2_projection_turn_items
             WHERE run_id = long.run_id))
         FROM long"
    ))?;
    let extent = statement.query_row((thread_id.as_str(), lower, higher), extent)?;
    Ok(extent)
}

/// From the first to the last ordinal of the run of `item_id`.
pub(super) fn whole_run_of(conn: &Connection, item_id: &str) -> Result<Option<(i64, i64)>> {
    let mut statement = conn.prepare_cached(
        "SELECT
           (SELECT MIN(ordinal) FROM orchestration_v2_projection_turn_items
             WHERE run_id = anchor.run_id),
           (SELECT MAX(ordinal) FROM orchestration_v2_projection_turn_items
             WHERE run_id = anchor.run_id)
         FROM (SELECT (
           SELECT run_id FROM orchestration_v2_projection_turn_items WHERE turn_item_id = ?1
         ) AS run_id) AS anchor",
    )?;
    let extent = statement.query_row([item_id], extent)?;
    Ok(extent)
}

fn extent(
    row: &talia_store::rusqlite::Row<'_>,
) -> talia_store::rusqlite::Result<Option<(i64, i64)>> {
    let lower: Option<i64> = row.get(0)?;
    Ok(lower.zip(row.get(1)?))
}

/// What the records of the messages in `ids` cost, as stored.
pub(super) fn message_sizes(
    conn: &Connection,
    thread_id: &ThreadId,
    ids: &[&str],
) -> Result<HashMap<String, usize>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let mut statement = conn.prepare_cached(
        "SELECT message.message_id, octet_length(message.payload_json)
         FROM json_each(?2) AS wanted
         CROSS JOIN orchestration_v2_projection_messages AS message
           ON message.message_id = wanted.value
         WHERE message.thread_id = ?1",
    )?;
    let ids = id_list(ids.iter().copied());
    let mut found = statement.query([thread_id.as_str(), &ids])?;
    let mut sizes = HashMap::new();
    while let Some(row) = found.next()? {
        let bytes: i64 = row.get(1)?;
        sizes.insert(row.get(0)?, usize::try_from(bytes).unwrap_or(0));
    }
    Ok(sizes)
}
