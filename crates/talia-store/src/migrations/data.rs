//! The migrations that upstream writes in JavaScript.

use rusqlite::types::ValueRef;
use rusqlite::{Connection, Row, params};

use crate::error::{Error, Result};
use crate::json::Node;
use crate::text::{cjk_search_pairs, readable_search_text, strip_item_image_bytes};

/// A text column as Node reads it: bytes that are not UTF-8, which SQLite
/// makes of a lone surrogate, read as U+FFFD.
fn text(row: &Row, column: usize) -> rusqlite::Result<Option<String>> {
    Ok(match row.get_ref(column)? {
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            Some(String::from_utf8_lossy(bytes).into_owned())
        }
        ValueRef::Integer(number) => Some(number.to_string()),
        ValueRef::Real(number) => Some(number.to_string()),
        ValueRef::Null => None,
    })
}

struct Project {
    id: String,
    title: Option<String>,
    workspace_root: Option<String>,
    model_selection: Option<String>,
    scripts: Option<String>,
    created_at: Option<String>,
    updated_at: Option<String>,
    deleted_at: Option<String>,
}

/// Migration 55: the project rows become events, so that a rebuild from the
/// shared log keeps the projects that existed before it.
pub(super) fn project_baseline(conn: &Connection) -> Result<()> {
    let projects = conn
        .prepare(
            "SELECT project_id, title, workspace_root, default_model_selection_json, \
             scripts_json, created_at, updated_at, deleted_at FROM projection_projects \
             ORDER BY created_at ASC, project_id ASC",
        )?
        .query_map([], |row| {
            Ok(Project {
                id: text(row, 0)?.unwrap_or_default(),
                title: text(row, 1)?,
                workspace_root: text(row, 2)?,
                model_selection: text(row, 3)?,
                scripts: text(row, 4)?,
                created_at: text(row, 5)?,
                updated_at: text(row, 6)?,
                deleted_at: text(row, 7)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let mut insert = conn.prepare(
        "INSERT INTO orchestration_events (event_id, aggregate_kind, stream_id, stream_version, \
         event_type, occurred_at, command_id, causation_event_id, correlation_id, actor_kind, \
         payload_json, metadata_json, application_event_version) \
         VALUES (?1, 'project', ?2, COALESCE((SELECT MAX(stream_version) + 1 FROM \
         orchestration_events WHERE aggregate_kind = 'project' AND stream_id = ?2), 0), \
         ?3, ?4, NULL, ?5, NULL, 'server', ?6, ?7, 2)",
    )?;
    let metadata = r#"{"applicationEventVersion":2,"migration":39}"#;
    for project in projects {
        let string = |value: &Option<String>| value.as_deref().map_or(Node::null(), Node::string);
        let model_selection = match &project.model_selection {
            Some(value) => parse_column(&project.id, value)?,
            None => Node::null(),
        };
        let scripts = parse_column(&project.id, project.scripts.as_deref().unwrap_or("null"))?;
        let payload = object([
            ("projectId", Node::string(&project.id)),
            ("title", string(&project.title)),
            ("workspaceRoot", string(&project.workspace_root)),
            ("defaultModelSelection", model_selection),
            ("scripts", scripts),
            ("createdAt", string(&project.created_at)),
            ("updatedAt", string(&project.updated_at)),
        ]);
        let created = format!("migration:39:project:{}:baseline", project.id);
        insert.execute(params![
            created,
            project.id,
            "project.created",
            project.updated_at,
            None::<String>,
            payload,
            metadata,
        ])?;
        if let Some(deleted_at) = &project.deleted_at {
            let payload = object([
                ("projectId", Node::string(&project.id)),
                ("deletedAt", Node::string(deleted_at)),
            ]);
            insert.execute(params![
                format!("migration:39:project:{}:deleted", project.id),
                project.id,
                "project.deleted",
                deleted_at,
                created,
                payload,
                metadata,
            ])?;
        }
    }
    Ok(())
}

fn parse_column<'a>(project: &str, value: &'a str) -> Result<Node<'a>> {
    Node::parse(value)
        .ok_or_else(|| Error::Migration(format!("project {project} holds invalid JSON")))
}

fn object<const N: usize>(entries: [(&str, Node); N]) -> String {
    Node::Object(
        entries
            .into_iter()
            .map(|(key, value)| (crate::json::quote(key).into(), value))
            .collect(),
    )
    .to_text()
}

/// Migration 81: `search_text` for the messages that quote an earlier answer.
pub(super) fn backfill_search_text(conn: &Connection) -> Result<()> {
    let mut page = conn.prepare(
        "SELECT message_id, json_extract(payload_json, '$.text') AS text \
         FROM orchestration_v2_projection_messages \
         WHERE message_id > ?1 AND payload_json LIKE '%t3-citation://%' \
         AND json_type(payload_json, '$.text') = 'text' ORDER BY message_id LIMIT 500",
    )?;
    let mut update = conn.prepare(
        "UPDATE orchestration_v2_projection_messages SET search_text = ?1 WHERE message_id = ?2",
    )?;
    let mut after = String::new();
    loop {
        let rows = page
            .query_map([&after], |row| {
                Ok((row.get::<_, String>(0)?, text(row, 1)?.unwrap_or_default()))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (message_id, body) in &rows {
            if let Some(search_text) = readable_search_text(body) {
                update.execute(params![search_text, message_id])?;
            }
        }
        match rows.last() {
            Some((last, _)) if rows.len() == 500 => after.clone_from(last),
            _ => return Ok(()),
        }
    }
}

/// Migration 133: image bytes leave stored tool results, and the events a
/// projection rebuild would restore them from.
pub(super) fn strip_image_bytes(conn: &Connection) -> Result<()> {
    strip_table(
        conn,
        "SELECT rowid FROM orchestration_v2_projection_turn_items WHERE rowid > ?1 \
         AND type = 'dynamic_tool' AND instr(payload_json, 'image') > 0 \
         AND json_valid(payload_json) ORDER BY rowid LIMIT 200",
        "SELECT payload_json FROM orchestration_v2_projection_turn_items WHERE rowid = ?1",
        "UPDATE orchestration_v2_projection_turn_items SET payload_json = ?1 WHERE rowid = ?2",
    )?;
    strip_table(
        conn,
        "SELECT sequence FROM orchestration_events WHERE sequence > ?1 \
         AND application_event_version = 2 AND aggregate_kind = 'thread' \
         AND event_type = 'turn-item.updated' AND instr(payload_json, 'image') > 0 \
         AND json_valid(payload_json) AND json_extract(payload_json, '$.type') = 'dynamic_tool' \
         ORDER BY sequence LIMIT 200",
        "SELECT payload_json FROM orchestration_events WHERE sequence = ?1",
        "UPDATE orchestration_events SET payload_json = ?1 WHERE sequence = ?2",
    )
}

/// Pages hold keys only: old payloads can carry many megabytes each, so they
/// load one at a time.
fn strip_table(conn: &Connection, page: &str, load: &str, store: &str) -> Result<()> {
    let mut page = conn.prepare(page)?;
    let mut load = conn.prepare(load)?;
    let mut store = conn.prepare(store)?;
    let mut after = 0;
    loop {
        let keys = page
            .query_map([after], |row| row.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for &key in &keys {
            let payload = load
                .query_row([key], |row| text(row, 0))?
                .unwrap_or_default();
            let item = Node::parse(&payload)
                .ok_or_else(|| Error::Migration(format!("row {key} holds invalid JSON")))?;
            if let Some(stripped) = strip_item_image_bytes(&item) {
                store.execute(params![stripped.to_text(), key])?;
            }
        }
        match keys.last() {
            Some(&last) if keys.len() == 200 => after = last,
            _ => return Ok(()),
        }
    }
}

/// Reads the message table in rowid order, 500 at a time. The first column is
/// the rowid as text, which keeps all 64 bits.
fn by_rowid<T>(
    conn: &Connection,
    select: &str,
    condition: &str,
    read: impl Fn(&Row) -> rusqlite::Result<T>,
    mut write: impl FnMut(T) -> Result<()>,
) -> Result<()> {
    let query = |cursor: &str| {
        format!(
            "SELECT CAST(rowid AS TEXT), {select} FROM orchestration_v2_projection_messages \
             WHERE message_id > '' {cursor} AND {condition} ORDER BY rowid LIMIT 500"
        )
    };
    let mut first = conn.prepare(&query(""))?;
    let mut next = conn.prepare(&query("AND rowid > ?1"))?;
    let mut after: Option<String> = None;
    loop {
        let with_cursor =
            |row: &Row| -> rusqlite::Result<(String, T)> { Ok((row.get(0)?, read(row)?)) };
        let rows = match &after {
            None => first.query_map([], with_cursor)?.collect::<Vec<_>>(),
            Some(after) => next.query_map([after], with_cursor)?.collect(),
        };
        let count = rows.len();
        for row in rows {
            let (cursor, value) = row?;
            write(value)?;
            after = Some(cursor);
        }
        if count < 500 {
            return Ok(());
        }
    }
}

/// Migration 134: link labels read with every escape decoded.
pub(super) fn refresh_link_search_text(conn: &Connection) -> Result<()> {
    let mut update = conn.prepare(
        "UPDATE orchestration_v2_projection_messages SET search_text = ?1 WHERE message_id = ?2",
    )?;
    by_rowid(
        conn,
        "message_id, json_extract(payload_json, '$.text'), search_text",
        "streaming = 0 AND payload_json LIKE '%](%' AND json_valid(payload_json) \
         AND json_type(payload_json, '$.text') = 'text'",
        |row| {
            Ok((
                row.get::<_, String>(1)?,
                text(row, 2)?.unwrap_or_default(),
                text(row, 3)?,
            ))
        },
        |(message_id, body, stored)| {
            let search_text = readable_search_text(&body);
            if search_text != stored {
                update.execute(params![search_text, message_id])?;
            }
            Ok(())
        },
    )
}

/// Migration 163: the pairs of CJK letters of the messages stored before it.
pub(super) fn backfill_cjk_pairs(conn: &Connection) -> Result<()> {
    let mut update = conn.prepare(
        "UPDATE orchestration_v2_projection_messages SET cjk_bigrams = ?1 WHERE message_id = ?2",
    )?;
    by_rowid(
        conn,
        "message_id, COALESCE(search_text, json_extract(payload_json, '$.text'))",
        "streaming = 0 AND length(CAST(COALESCE(search_text, payload_json) AS BLOB)) \
         > length(COALESCE(search_text, payload_json)) AND json_valid(payload_json) \
         AND json_type(payload_json, '$.text') = 'text'",
        |row| Ok((row.get::<_, String>(1)?, text(row, 2)?.unwrap_or_default())),
        |(message_id, body)| {
            if let Some(pairs) = cjk_search_pairs(&body) {
                update.execute(params![pairs, message_id])?;
            }
            Ok(())
        },
    )
}
