//! What the rules of folding ask of a row, read from the columns of its item,
//! its run and its attempt (`hydrateTimelineIndexItems`), and of the replies
//! of the few runs whose turns are looked at (`readTurnFoldItemMeta`).

use std::collections::{HashMap, HashSet};
use std::ops::RangeInclusive;
use std::sync::{Arc, LazyLock};

use serde_json::Value;
use talia_contracts::{
    OrchestrationV2RunAttemptStatus as AttemptStatus, OrchestrationV2RunStatus as RunStatus,
    OrchestrationV2TurnItemAssistantMessagePhase as Phase,
    OrchestrationV2TurnItemStatus as ItemStatus,
};
use talia_model::ThreadId;
use talia_store::rusqlite::{Connection, OptionalExtension as _, Row};

use super::replies::TEXT_MAX_CHARS;
use super::{Kind, RunKey};
use crate::error::Result;
use crate::records::word;
use crate::rows::id_list;

/// The newest attempt that a row's node belongs to.
#[derive(Clone, Debug)]
pub(crate) struct Attempt {
    pub id: Arc<str>,
    pub superseded: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Facts {
    pub kind: Kind,
    pub status: ItemStatus,
    pub run_status: Option<RunStatus>,
    pub attempt: Option<Attempt>,
    /// Its output is part of what the thread shows, so it never folds.
    pub persistent_output: bool,
    /// Asked of failed errors alone.
    pub has_parent: bool,
}

/// The facts of a thread's items by their ids.
pub(crate) type FactsOf = HashMap<String, Facts>;

/// The columns of one row, before its run and attempt.
struct Columns {
    id: String,
    run: Option<String>,
    node: Option<String>,
    kind: Kind,
    status: ItemStatus,
    persistent_output: bool,
    rowid: i64,
}

impl Facts {
    /// Those of the thread's items with these ordinals.
    pub fn read(
        conn: &Connection,
        thread_id: &ThreadId,
        ordinals: RangeInclusive<i64>,
    ) -> Result<FactsOf> {
        let mut statement = conn.prepare_cached(
            "SELECT turn_item_id, run_id, node_id, type, status, inline_work_output, rowid
             FROM orchestration_v2_projection_turn_items
               INDEXED BY orchestration_v2_projection_turn_items_window_ordinal_idx
             WHERE thread_id = ?1 AND inline_work_output >= 0
               AND ordinal >= ?2 AND ordinal <= ?3",
        )?;
        let mut rows = statement.query((thread_id.as_str(), ordinals.start(), ordinals.end()))?;
        let mut found = Vec::new();
        while let Some(row) = rows.next()? {
            found.push(Columns {
                id: row.get(0)?,
                run: row.get(1)?,
                node: row.get(2)?,
                kind: Kind::of(row.get_ref(3)?.as_str().unwrap_or_default()),
                status: word(row.get_ref(4)?.as_str().unwrap_or_default())?,
                persistent_output: row.get::<_, i64>(5)? == 1,
                rowid: row.get(6)?,
            });
        }

        let runs: HashSet<&str> = found.iter().filter_map(|row| row.run.as_deref()).collect();
        let runs = id_list(runs);
        let statuses = run_statuses(conn, &runs)?;
        let attempts = newest_attempts(conn, &runs)?;
        let mut nodes = HashSet::new();
        for row in &found {
            if let (Some(run), Some(node)) = (&row.run, &row.node)
                && attempts.contains_key(run)
            {
                nodes.insert(node.as_str());
            }
        }
        let roots = root_nodes(conn, &id_list(nodes))?;
        let mut errors: HashSet<i64> = HashSet::new();
        for row in &found {
            if row.kind == Kind::Error && row.status == ItemStatus::Failed {
                errors.insert(row.rowid);
            }
        }
        let errors = with_parent(conn, errors)?;

        let facts = found.into_iter().map(|row| {
            let attempt = row.run.as_ref().zip(row.node.as_ref());
            let attempt = attempt.and_then(|(run, node)| {
                let root = roots.get(node).unwrap_or(node);
                attempts.get(run)?.get(root).cloned()
            });
            let facts = Facts {
                kind: row.kind,
                status: row.status,
                run_status: row.run.and_then(|run| statuses.get(&run).copied()),
                attempt,
                persistent_output: row.persistent_output,
                has_parent: errors.contains(&row.rowid),
            };
            (row.id, facts)
        });
        Ok(facts.collect())
    }
}

fn run_statuses(conn: &Connection, runs: &str) -> Result<HashMap<String, RunStatus>> {
    let mut statement = conn.prepare_cached(
        "SELECT run.run_id, run.status
         FROM json_each(?1) AS wanted
         CROSS JOIN orchestration_v2_projection_runs AS run
           INDEXED BY orchestration_v2_projection_runs_run_status_idx
           ON run.run_id = wanted.value",
    )?;
    let mut rows = statement.query([runs])?;
    let mut found = HashMap::new();
    while let Some(row) = rows.next()? {
        found.insert(
            row.get(0)?,
            word(row.get_ref(1)?.as_str().unwrap_or_default())?,
        );
    }
    Ok(found)
}

/// Of each run the newest attempt from each root node.
fn newest_attempts(
    conn: &Connection,
    runs: &str,
) -> Result<HashMap<String, HashMap<String, Attempt>>> {
    let mut statement = conn.prepare_cached(
        "SELECT attempt.run_id, attempt.root_node_id, attempt.attempt_id, attempt.status
         FROM json_each(?1) AS wanted
         CROSS JOIN orchestration_v2_projection_run_attempts AS attempt
           INDEXED BY orchestration_v2_projection_run_attempts_root_latest_idx
           ON attempt.run_id = wanted.value
         ORDER BY attempt.attempt_ordinal ASC",
    )?;
    let mut rows = statement.query([runs])?;
    let mut found: HashMap<String, HashMap<String, Attempt>> = HashMap::new();
    while let Some(row) = rows.next()? {
        let status: AttemptStatus = word(row.get_ref(3)?.as_str().unwrap_or_default())?;
        let attempt = Attempt {
            id: row.get(2)?,
            superseded: status == AttemptStatus::Superseded,
        };
        found
            .entry(row.get(0)?)
            .or_default()
            .insert(row.get(1)?, attempt);
    }
    Ok(found)
}

fn root_nodes(conn: &Connection, nodes: &str) -> Result<HashMap<String, String>> {
    // A LEFT JOIN keeps json_each outermost: a CROSS JOIN with this partial
    // index lets SQLite scan the index instead of seeking each id.
    let mut statement = conn.prepare_cached(
        "SELECT node.node_id, node.root_node_id
         FROM json_each(?1) AS wanted
         LEFT JOIN orchestration_v2_projection_nodes AS node
           INDEXED BY orchestration_v2_projection_nodes_root_idx
           ON node.node_id = wanted.value AND node.root_node_id IS NOT NULL",
    )?;
    let mut rows = statement.query([nodes])?;
    let mut found = HashMap::new();
    while let Some(row) = rows.next()? {
        if let (Some(node), Some(root)) = (row.get(0)?, row.get(1)?) {
            found.insert(node, root);
        }
    }
    Ok(found)
}

/// Those of the items that belong to another one.
fn with_parent(conn: &Connection, rowids: HashSet<i64>) -> Result<HashSet<i64>> {
    if rowids.is_empty() {
        return Ok(rowids);
    }
    let wanted = talia_json::stringify(&rowids.into_iter().collect::<Vec<_>>().into());
    let mut statement = conn.prepare_cached(
        "SELECT item.rowid
         FROM json_each(?1) AS wanted
         CROSS JOIN orchestration_v2_projection_turn_items AS item ON item.rowid = wanted.value
         WHERE item.parent_item_id IS NOT NULL",
    )?;
    let found = statement.query_map([wanted], |row| row.get(0))?;
    Ok(found.collect::<std::result::Result<_, _>>()?)
}

/// What a reply, a subagent, a question or a tool call says to the rules.
#[derive(Clone, Debug, Default)]
pub(crate) struct ReplyFacts {
    /// At most [`TEXT_MAX_CHARS`] of it, or as many of a letter.
    pub text: Option<String>,
    pub phase: Option<Phase>,
    pub asynchronous: bool,
    pub streaming: bool,
    pub attachments: bool,
    pub workflow: bool,
    pub answered: bool,
    pub tool: Option<String>,
    pub prepares_workspace: bool,
    /// `tool` and `prepares_workspace` were not read.
    pub unread: bool,
}

/// What JavaScript's `trim` takes off, for SQLite's.
const TRIMMED: &str = "char(32, 9, 10, 13, 11, 12, 160, 5760, 8192, 8193, 8194, 8195, 8196, 8197, \
     8198, 8199, 8200, 8201, 8202, 8232, 8233, 8239, 8287, 12288, 65279)";

/// The columns of a [`ReplyFacts`] about replies, of the item `item`, from an
/// outer select over [`RAW_COLUMNS`].
pub(super) static COLUMNS: LazyLock<String> = LazyLock::new(|| {
    let raw = "base.assistant_text";
    let long = "x".repeat(TEXT_MAX_CHARS);
    format!(
        "CASE
           WHEN {raw} IS NULL THEN NULL
           WHEN {raw} = '' THEN ''
           WHEN length({raw}) <= {TEXT_MAX_CHARS} THEN {raw}
           WHEN trim({raw}, {TRIMMED}) = '' THEN ' '
           WHEN length(trim({raw}, {TRIMMED})) <= {TEXT_MAX_CHARS} THEN trim({raw}, {TRIMMED})
           ELSE '{long}'
         END AS text,
         base.phase, base.delivery, base.streaming, base.attachments, base.workflow,
         base.answered"
    )
});

pub(super) const RAW_COLUMNS: &str = "
    CASE WHEN item.type = 'assistant_message' THEN json_extract(item.payload_json, '$.text') END AS assistant_text,
    CASE WHEN item.type = 'assistant_message' THEN json_extract(item.payload_json, '$.phase') END AS phase,
    CASE WHEN item.type = 'assistant_message' THEN json_extract(item.payload_json, '$.delivery') END AS delivery,
    CASE WHEN item.type = 'assistant_message' THEN json_extract(item.payload_json, '$.streaming') END AS streaming,
    CASE WHEN item.type = 'assistant_message' AND (
      (json_type(item.payload_json, '$.attachments') = 'array'
        AND json_array_length(item.payload_json, '$.attachments') > 0)
      OR EXISTS (
        SELECT 1 FROM orchestration_v2_projection_messages AS msg
        WHERE msg.message_id = json_extract(item.payload_json, '$.messageId')
          AND msg.thread_id = item.thread_id
          AND json_type(msg.payload_json, '$.attachments') = 'array'
          AND json_array_length(msg.payload_json, '$.attachments') > 0
      )
    ) THEN 1 ELSE 0 END AS attachments,
    CASE WHEN item.type = 'subagent' AND EXISTS (
      SELECT 1 FROM orchestration_v2_projection_subagents AS sub
      WHERE sub.subagent_id = json_extract(item.payload_json, '$.subagentId')
        AND sub.thread_id = item.thread_id
        AND json_extract(sub.payload_json, '$.workflow') IS NOT NULL
    ) THEN 1 ELSE 0 END AS workflow,
    CASE WHEN item.type = 'user_input_request'
      AND json_type(item.payload_json, '$.questionAnswer') IS NOT NULL THEN 1 ELSE 0 END AS answered";

impl ReplyFacts {
    /// From [`COLUMNS`], the first of them at `at`.
    pub(super) fn of(row: &Row<'_>, at: usize) -> Result<Self> {
        let flag = |column: usize| -> Result<bool> {
            Ok(row.get::<_, Option<i64>>(at + column)? == Some(1))
        };
        let text = |column: usize| -> Result<Option<String>> { Ok(row.get(at + column)?) };
        Ok(Self {
            text: text(0)?,
            // A word that upstream does not know counts for none.
            phase: text(1)?.and_then(|phase| word(&phase).ok()),
            asynchronous: text(2)?.as_deref() == Some("async"),
            streaming: flag(3)?,
            attachments: flag(4)?,
            workflow: flag(5)?,
            answered: flag(6)?,
            tool: None,
            prepares_workspace: false,
            unread: false,
        })
    }
}

/// What the replies, subagents and questions of `runs` say, by their items' ids.
/// Of tool calls see [`tool_facts`].
pub(crate) fn reply_facts(
    conn: &Connection,
    runs: &[RunKey<'_>],
) -> Result<HashMap<String, ReplyFacts>> {
    if runs.is_empty() {
        return Ok(HashMap::new());
    }
    let wanted: Vec<Value> = runs
        .iter()
        .map(|(thread, run)| serde_json::json!([thread, run]))
        .collect();
    let mut statement = conn.prepare_cached(&format!(
        "SELECT base.turn_item_id, {}
         FROM (
           SELECT item.turn_item_id, {RAW_COLUMNS}
           FROM json_each(?1) AS wanted
           -- Types come from the fold index, so what tools printed stays on disk.
           CROSS JOIN orchestration_v2_projection_turn_items AS item
             INDEXED BY orchestration_v2_projection_turn_items_fold_run_idx
             ON item.run_id = json_extract(wanted.value, '$[1]')
               AND +item.thread_id = json_extract(wanted.value, '$[0]')
               AND item.inline_work_output >= 0
           WHERE item.type IN ('assistant_message', 'subagent', 'user_input_request')
         ) AS base",
        *COLUMNS
    ))?;
    let mut rows = statement.query([talia_json::stringify(&wanted.into())])?;
    let mut found = HashMap::new();
    while let Some(row) = rows.next()? {
        found.insert(row.get(0)?, ReplyFacts::of(row, 1)?);
    }
    Ok(found)
}

/// The tool that each of the items calls, and whether it prepares a workspace.
/// They lie in the payload beside what the tool printed, and the rules ask for
/// few.
pub(crate) fn tool_facts<'a>(
    conn: &Connection,
    items: impl IntoIterator<Item = &'a str>,
) -> Result<HashMap<String, (Option<String>, bool)>> {
    let mut statement = conn.prepare_cached(
        "SELECT item.turn_item_id,
           CASE WHEN item.type = 'dynamic_tool' THEN json_extract(item.payload_json, '$.toolName') END,
           item.type = 'command_execution'
             AND json_extract(item.payload_json, '$.input') = 'Preparing workspace'
         FROM json_each(?1) AS wanted
         -- By key alone: through a thread's index this reads every payload.
         CROSS JOIN orchestration_v2_projection_turn_items AS item
           ON item.turn_item_id = wanted.value",
    )?;
    let mut rows = statement.query([id_list(items)])?;
    let mut found = HashMap::new();
    while let Some(row) = rows.next()? {
        let prepares = row.get::<_, Option<i64>>(2)? == Some(1);
        found.insert(row.get(0)?, (row.get(1)?, prepares));
    }
    Ok(found)
}

/// The newest run that ever started: its subagents stay in sight
/// (`readLatestStartedRunId`).
pub(crate) fn latest_started_run(
    conn: &Connection,
    thread_id: &ThreadId,
) -> Result<Option<String>> {
    Ok(conn
        .prepare_cached(
            "SELECT run_id FROM orchestration_v2_projection_runs
             WHERE thread_id = ?1 AND status <> 'rolled_back'
               AND json_extract(payload_json, '$.startedAt') IS NOT NULL
             ORDER BY ordinal DESC LIMIT 1",
        )?
        .query_row([thread_id.as_str()], |row| row.get(0))
        .optional()?)
}
