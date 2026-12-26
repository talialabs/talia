//! Messages, turn items and checkpoint scopes.

use std::sync::LazyLock;

use talia_model::{CheckpointScope, Message, TurnItem};
use talia_store::rusqlite::{ToSql, params};
use talia_store::{Query, WriteTx, cjk_search_pairs, readable_search_text};

use super::{payload, repeatable, text};
use crate::error::Cause;
use crate::inline;
use crate::turn_item::TurnItemFields;

/// The statements that write one row of a table whose rows are written again
/// and again as their record goes on.
pub(super) struct Upsert {
    /// Inserts or replaces the row.
    full: String,
    /// Rewrites only the columns that change, and only where every other one
    /// stays. Naming unchanged keys would rewrite their indexes.
    guarded: String,
    /// The full statement, run when the guard turned the row away.
    fallback: String,
}

impl Upsert {
    /// `changing`: what the guarded statement writes. `cleared`: columns that an
    /// update empties, and that the row has no value for.
    pub(super) fn new(
        table: &str,
        key: &str,
        columns: &[&str],
        changing: &[&str],
        cleared: &[&str],
    ) -> Self {
        let names = std::iter::once(key)
            .chain(columns.iter().copied())
            .collect::<Vec<_>>();
        let values = (1..=names.len())
            .map(|n| format!("?{n}"))
            .collect::<Vec<_>>()
            .join(", ");
        let insert = format!("INSERT INTO {table} ({})", names.join(", "));
        let set = |columns: &[&str]| {
            let kept = { columns.iter() }.map(|column| format!("{column} = excluded.{column}"));
            let cleared = cleared.iter().map(|column| format!("{column} = NULL"));
            kept.chain(cleared).collect::<Vec<_>>().join(", ")
        };
        let (all, some) = (set(columns), set(changing));
        let on_conflict = format!("ON CONFLICT({key}) DO UPDATE SET");
        let same = columns
            .iter()
            .filter(|column| !changing.contains(column))
            .map(|column| format!("{column} IS excluded.{column}"))
            .collect::<Vec<_>>()
            .join(" AND ");
        Self {
            full: format!("{insert} VALUES ({values}) {on_conflict} {all}"),
            guarded: format!("{insert} VALUES ({values}) {on_conflict} {some} WHERE {same}"),
            fallback: format!("{insert} SELECT {values} WHERE changes() = 0 {on_conflict} {all}"),
        }
    }

    pub(super) fn run(
        &self,
        tx: &WriteTx<'_>,
        repeating: bool,
        row: &[&dyn ToSql],
    ) -> Result<(), Cause> {
        if repeating {
            tx.run(&self.guarded, row)?;
            tx.run(&self.fallback, row)?;
        } else {
            tx.run(&self.full, row)?;
        }
        Ok(())
    }
}

static MESSAGES: LazyLock<Upsert> = LazyLock::new(|| {
    Upsert::new(
        "orchestration_v2_projection_messages",
        "message_id",
        &[
            "thread_id",
            "run_id",
            "node_id",
            "role",
            "streaming",
            "created_at",
            "updated_at",
            "payload_json",
            "search_text",
            "cjk_bigrams",
        ],
        &["updated_at", "payload_json"],
        &[],
    )
});

/// An active item is mostly written again with the same status.
static ACTIVE_ITEMS: LazyLock<Upsert> =
    LazyLock::new(|| turn_items(&["updated_at", "payload_json"]));
/// One that ends changes it.
static ENDED_ITEMS: LazyLock<Upsert> =
    LazyLock::new(|| turn_items(&["status", "updated_at", "payload_json", "inline_work_output"]));

fn turn_items(changing: &[&str]) -> Upsert {
    Upsert::new(
        "orchestration_v2_projection_turn_items",
        "turn_item_id",
        &[
            "thread_id",
            "run_id",
            "node_id",
            "provider_thread_id",
            "provider_turn_id",
            "parent_item_id",
            "ordinal",
            "type",
            "status",
            "updated_at",
            "payload_json",
            "inline_work_output",
        ],
        changing,
        &[],
    )
}

pub(super) fn write_message(tx: &WriteTx<'_>, message: &Message) -> Result<(), Cause> {
    let payload_json = payload(message)?;
    // Search text and the bigrams of CJK text are written once a message is
    // whole. The triggers keep the indexes.
    let search_text = (!message.streaming)
        .then(|| readable_search_text(&message.text))
        .flatten();
    let bigrams = (!message.streaming)
        .then(|| cjk_search_pairs(search_text.as_deref().unwrap_or(&message.text)))
        .flatten();
    let repeating = message.streaming && repeatable(&payload_json);
    MESSAGES.run(
        tx,
        repeating,
        params![
            text(message.id.as_str()),
            text(message.thread_id.as_str()),
            message.run_id.as_ref().map(|id| text(id.as_str())),
            message.node_id.as_ref().map(|id| text(id.as_str())),
            message.role.as_str(),
            i64::from(message.streaming),
            message.created_at.to_string(),
            message.updated_at.to_string(),
            payload_json,
            search_text.as_deref().map(text),
            bigrams.as_deref().map(text),
        ],
    )
}

pub(super) fn write_turn_item(tx: &WriteTx<'_>, item: &TurnItem) -> Result<(), Cause> {
    let payload_json = payload(item)?;
    let fields = TurnItemFields::of(item);
    let inline = match item {
        TurnItem::DynamicTool(tool) => {
            // Code Mode widgets are `execute` items, which only the output
            // names.
            inline::in_payload(&payload_json)
                || inline::saved_widget(
                    tool.tool_name.as_ref().map(|name| name.as_str()),
                    tool.output.as_ref().and_then(Option::as_ref),
                )
        }
        _ => false,
    };
    let active = matches!(fields.status, "pending" | "running" | "waiting");
    let upsert = if active { &ACTIVE_ITEMS } else { &ENDED_ITEMS };
    upsert.run(
        tx,
        repeatable(&payload_json),
        params![
            text(fields.id.as_str()),
            text(fields.thread_id.as_str()),
            fields.run_id.map(|id| text(id.as_str())),
            fields.node_id.map(|id| text(id.as_str())),
            fields.provider_thread_id.map(|id| text(id.as_str())),
            fields.provider_turn_id.map(|id| text(id.as_str())),
            fields.parent_item_id.map(|id| text(id.as_str())),
            fields.ordinal as i64,
            fields.kind,
            fields.status,
            fields.updated_at.to_string(),
            payload_json,
            i64::from(inline),
        ],
    )
}

pub(super) fn write_checkpoint_scope(
    tx: &WriteTx<'_>,
    scope: &CheckpointScope,
) -> Result<(), Cause> {
    tx.run(
        "INSERT INTO orchestration_v2_projection_checkpoint_scopes (
           scope_id, thread_id, run_id, node_id, provider_thread_id, kind, ordinal_within_parent,
           advances_app_run_count, created_at, payload_json
         )
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT(scope_id)
         DO UPDATE SET
           thread_id = excluded.thread_id,
           run_id = excluded.run_id,
           node_id = excluded.node_id,
           provider_thread_id = excluded.provider_thread_id,
           kind = excluded.kind,
           ordinal_within_parent = excluded.ordinal_within_parent,
           advances_app_run_count = excluded.advances_app_run_count,
           created_at = excluded.created_at,
           payload_json = excluded.payload_json",
        params![
            text(scope.id.as_str()),
            text(scope.thread_id.as_str()),
            scope.run_id.as_ref().map(|id| text(id.as_str())),
            text(scope.node_id.as_str()),
            scope
                .provider_thread_id
                .as_ref()
                .map(|id| text(id.as_str())),
            scope.kind.as_str(),
            scope.ordinal_within_parent as i64,
            i64::from(scope.advances_app_run_count),
            scope.created_at.to_string(),
            payload(scope)?,
        ],
    )?;
    Ok(())
}
