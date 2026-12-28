//! The files a thread's messages, answers and tool calls hold
//! (`ProjectionStore.getThreadAttachmentIds`): what deleting it may delete,
//! and what it still refers to.

use std::collections::HashSet;

use talia_model::ThreadId;
use talia_prims::ids::{MUSE_ANSWER, attachment_thread_segment, muse_answer_file};
use talia_store::rusqlite::{Connection, params};

use crate::error::Failure;

/// `Number.MAX_SAFE_INTEGER`.
const LAST: i64 = 9_007_199_254_740_991;

/// Ids in the order found, each once.
#[derive(Default)]
struct Ids {
    ids: Vec<String>,
    seen: HashSet<String>,
}

impl Ids {
    fn extend(&mut self, ids: impl IntoIterator<Item = String>) {
        for id in ids {
            if self.seen.insert(id.clone()) {
                self.ids.push(id);
            }
        }
    }
}

/// `getThreadAttachmentIds`. A live fork shows the history of its source, so
/// the files of those runs are not the thread's to delete; deleting the last
/// fork frees what its deleted sources kept only for it. With
/// `include_shown_by_live_fork`, everything the thread's own records name.
pub(crate) fn thread_attachment_ids(
    conn: &Connection,
    thread_id: &ThreadId,
    include_shown_by_live_fork: bool,
) -> Result<Vec<String>, Failure> {
    let thread = thread_id.as_str();
    let own = last_runs_shown(conn, thread, thread)?;
    let from = if include_shown_by_live_fork {
        -1
    } else {
        after(own.with_fork)
    };
    let mut ids = Ids::default();
    ids.extend(unshown_run_ids(conn, thread, from, LAST)?);
    // A guest's waiting files are pending uploads that no message row holds yet.
    ids.extend(column(
        conn,
        "SELECT DISTINCT json_extract(attachment.value, '$.id') AS id
          FROM orchestration_v2_projection_threads AS thread,
            json_each(thread.payload_json, '$.guestShare.messages') AS message,
            json_each(message.value, '$.attachments') AS attachment
          WHERE thread.thread_id = ?1
            AND json_extract(message.value, '$.status') = 'pending'",
        params![thread],
    )?);
    if !include_shown_by_live_fork {
        for source in deleted_sources(conn, thread)? {
            let shown = last_runs_shown(conn, &source, thread)?;
            if let Some(through) = shown.with_fork {
                let from = after(shown.without_fork);
                ids.extend(unshown_run_ids(conn, &source, from, through)?);
            }
        }
    }
    Ok(ids.ids)
}

fn after(ordinal: Option<i64>) -> i64 {
    ordinal.map_or(-1, |ordinal| ordinal + 1)
}

/// The text values of the first column; a row without one names no file.
fn column(
    conn: &Connection,
    sql: &str,
    params: impl talia_store::rusqlite::Params,
) -> Result<Vec<String>, Failure> {
    let mut statement = conn.prepare_cached(sql)?;
    let rows = statement.query_map(params, |row| row.get::<_, Option<String>>(0))?;
    let mut values = Vec::new();
    for row in rows {
        values.extend(row?);
    }
    Ok(values)
}

/// The deleted threads this one forks from, directly or through deleted forks.
fn deleted_sources(conn: &Connection, thread: &str) -> Result<Vec<String>, Failure> {
    column(
        conn,
        "WITH RECURSIVE source(thread_id) AS (
            SELECT json_extract(thread.payload_json, '$.forkedFrom.threadId')
            FROM orchestration_v2_projection_threads AS thread
            WHERE thread.thread_id = ?1
              AND json_extract(thread.payload_json, '$.forkedFrom.type') = 'run'
              AND json_extract(thread.payload_json, '$.lineage.sideChat') IS NOT 1
            UNION
            SELECT json_extract(thread.payload_json, '$.forkedFrom.threadId')
            FROM orchestration_v2_projection_threads AS thread
            JOIN source USING (thread_id)
            WHERE thread.deleted_at IS NOT NULL
              AND json_extract(thread.payload_json, '$.forkedFrom.type') = 'run'
              AND json_extract(thread.payload_json, '$.lineage.sideChat') IS NOT 1
          )
          SELECT thread.thread_id
          FROM source
          JOIN orchestration_v2_projection_threads AS thread USING (thread_id)
          WHERE thread.deleted_at IS NOT NULL",
        params![thread],
    )
}

/// The last run of a thread that a live fork shows, with and without one fork.
struct Shown {
    with_fork: Option<i64>,
    without_fork: Option<i64>,
}

/// `lastRunsShownByLiveForks`.
fn last_runs_shown(conn: &Connection, thread: &str, leaving: &str) -> Result<Shown, Failure> {
    let mut statement = conn.prepare_cached(
        "WITH RECURSIVE showing(thread_id, deleted_at, through) AS (
          SELECT fork.thread_id, fork.deleted_at, fork_run.ordinal
          FROM orchestration_v2_projection_context_transfers AS transfer
          JOIN orchestration_v2_projection_threads AS fork
            ON fork.thread_id = transfer.target_thread_id
          JOIN orchestration_v2_projection_runs AS fork_run
            ON fork_run.run_id = json_extract(fork.payload_json, '$.forkedFrom.runId')
          WHERE transfer.source_thread_id = ?1
            AND transfer.type = 'fork'
            AND fork_run.thread_id = ?1
            AND json_extract(fork.payload_json, '$.forkedFrom.type') = 'run'
            AND json_extract(fork.payload_json, '$.forkedFrom.threadId') = ?1
            AND json_extract(fork.payload_json, '$.lineage.sideChat') IS NOT 1
          UNION
          SELECT child.thread_id, child.deleted_at, showing.through
          FROM showing
          JOIN orchestration_v2_projection_context_transfers AS transfer
            ON transfer.source_thread_id = showing.thread_id AND transfer.type = 'fork'
          JOIN orchestration_v2_projection_threads AS child
            ON child.thread_id = transfer.target_thread_id
          WHERE json_extract(child.payload_json, '$.forkedFrom.type') = 'run'
            AND json_extract(child.payload_json, '$.forkedFrom.threadId') = showing.thread_id
            AND json_extract(child.payload_json, '$.lineage.sideChat') IS NOT 1
        )
        SELECT
          MAX(through) AS with_fork,
          MAX(CASE WHEN thread_id <> ?2 THEN through END) AS without_fork
        FROM showing
        WHERE deleted_at IS NULL",
    )?;
    Ok(statement.query_row(params![thread, leaving], |row| {
        Ok(Shown {
            with_fork: row.get(0)?,
            without_fork: row.get(1)?,
        })
    })?)
}

/// The files of the runs `from..=through` that no earlier run names too.
fn unshown_run_ids(
    conn: &Connection,
    thread: &str,
    from: i64,
    through: i64,
) -> Result<Vec<String>, Failure> {
    let mut candidates = run_ids(conn, thread, from, through)?;
    if from > -1 && !candidates.is_empty() {
        let retained: HashSet<String> = run_ids(conn, thread, -1, from - 1)?.into_iter().collect();
        candidates.retain(|id| !retained.contains(id));
    }
    Ok(candidates)
}

/// `runAttachmentIds`. A record without a run counts as ordinal -1.
fn run_ids(
    conn: &Connection,
    thread: &str,
    from: i64,
    through: i64,
) -> Result<Vec<String>, Failure> {
    let mut ids = column(
        conn,
        "SELECT DISTINCT json_extract(attachment.value, '$.id') AS id
          FROM orchestration_v2_projection_messages AS message,
            json_each(message.payload_json, '$.attachments') AS attachment
          WHERE message.thread_id = ?1
            AND COALESCE((SELECT run.ordinal FROM orchestration_v2_projection_runs AS run
              WHERE run.run_id = message.run_id), -1) BETWEEN ?2 AND ?3",
        params![thread, from, through],
    )?;
    ids.extend(column(
        conn,
        "SELECT DISTINCT json_extract(attachment.value, '$.id') AS id
          FROM orchestration_v2_projection_turn_items AS item,
            json_each(item.payload_json, '$.questionAnswer.attachmentsByQuestionId') AS question,
            json_each(question.value) AS attachment
          WHERE item.thread_id = ?1
            AND item.type = 'user_input_request'
            AND COALESCE((SELECT run.ordinal FROM orchestration_v2_projection_runs AS run
              WHERE run.run_id = item.run_id), -1) BETWEEN ?2 AND ?3",
        params![thread, from, through],
    )?);
    // Not upstream's: an answer that was too long for Muse is in a file that
    // no record names.
    let answered = column(
        conn,
        "SELECT item.payload_json
          FROM orchestration_v2_projection_turn_items AS item
          WHERE item.thread_id = ?1
            AND item.type = 'user_input_request'
            AND json_extract(item.payload_json, '$.requestId') LIKE 'runtime-request:provider:muse:%'
            AND COALESCE((SELECT run.ordinal FROM orchestration_v2_projection_runs AS run
              WHERE run.run_id = item.run_id), -1) BETWEEN ?2 AND ?3",
        params![thread, from, through],
    )?;
    for item in answered {
        ids.extend(long_answers(thread, &serde_json::from_str(&item)?));
    }
    // The run is checked first, so that other runs' large outputs are not read.
    let items = column(
        conn,
        "SELECT item.payload_json
          FROM orchestration_v2_projection_turn_items AS item
          WHERE item.thread_id = ?1
            AND item.type = 'dynamic_tool'
            AND CASE WHEN COALESCE((SELECT run.ordinal
                FROM orchestration_v2_projection_runs AS run
                WHERE run.run_id = item.run_id), -1) BETWEEN ?2 AND ?3
              THEN (item.payload_json LIKE '%htmlRender%'
                OR item.payload_json LIKE '%t3McpApp%'
                OR item.payload_json LIKE '%preview_recording_stop%')
              ELSE 0 END",
        params![thread, from, through],
    )?;
    if let Some(segment) = attachment_thread_segment(thread) {
        for item in items {
            let item: serde_json::Value = serde_json::from_str(&item)?;
            let id =
                talia_timeline::tool_attachment_id(item["toolName"].as_str(), item.get("output"));
            ids.extend(id.filter(|id| is_of_segment(id, &segment)));
        }
    }
    Ok(ids)
}

/// The files of a question's answers that Muse did not take as they are.
fn long_answers(thread: &str, item: &serde_json::Value) -> Vec<String> {
    let request = item["requestId"].as_str().unwrap_or_default();
    let answers = item["questionAnswer"]["answers"].as_object();
    let is_long = |answer: &serde_json::Value| {
        let one = std::slice::from_ref(answer);
        let parts = answer.as_array().map_or(one, Vec::as_slice);
        let typed: Vec<&str> = parts.iter().filter_map(serde_json::Value::as_str).collect();
        talia_prims::js::utf16_len(&typed.join("\n")) > MUSE_ANSWER
    };
    (answers.into_iter().flatten())
        .filter(|(_, answer)| is_long(answer))
        .filter_map(|(question, _)| muse_answer_file(thread, request, question))
        .collect()
}

/// `parseThreadSegmentFromAttachmentId(id) === segment`: the id is the
/// segment, a UUID, and for a file its extension.
fn is_of_segment(id: &str, segment: &str) -> bool {
    if id.contains(['/', '\\', '.', '\0']) || !id.is_ascii() {
        return false;
    }
    let id = id.to_ascii_lowercase();
    let Some(rest) = id
        .strip_prefix(segment)
        .and_then(|rest| rest.strip_prefix('-'))
    else {
        return false;
    };
    let Some((uuid, extension)) = rest.split_at_checked(36) else {
        return false;
    };
    let is_uuid = uuid.bytes().enumerate().all(|(at, byte)| match at {
        8 | 13 | 18 | 23 => byte == b'-',
        _ => byte.is_ascii_hexdigit(),
    });
    let is_extension = extension.is_empty()
        || extension.strip_prefix('-').is_some_and(|extension| {
            (1..=10).contains(&extension.len())
                && extension.bytes().all(|byte| byte.is_ascii_alphanumeric())
        });
    is_uuid && is_extension
}
