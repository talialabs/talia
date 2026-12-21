//! Messages come in the order of their turn items
//! (`sortMessagesByTurnItemOrder`, `ProjectionStore.ts:2047-2078`), which is
//! not the order they were created in.

use std::collections::HashMap;

use talia_model::{Message, TurnItem};
use talia_prims::collate::locale_compare;
use talia_store::rusqlite::Connection;

use crate::error::Failure;
use crate::query::Sql;

/// The first ordinal of each message's items anywhere in the thread, for
/// the messages in `only` or for every one.
pub(crate) fn message_ordinals(
    conn: &Connection,
    thread_id: &str,
    only: Option<&[&str]>,
) -> Result<HashMap<String, u64>, Failure> {
    // Migration 94 indexes exactly this expression, type list and `json_valid`
    // term: changing any, even the order of the list, drops the index.
    let mut sql = Sql::new(
        "SELECT json_extract(payload_json, '$.messageId') AS message_id, MIN(ordinal) AS ordinal
        FROM orchestration_v2_projection_turn_items
        WHERE thread_id =",
    );
    sql.bind(thread_id)
        .push("AND type IN ('user_message', 'assistant_message') AND json_valid(payload_json)");
    if let Some(only) = only {
        sql.push("AND json_extract(payload_json, '$.messageId') IN")
            .each(only)?;
    }
    sql.push("GROUP BY json_extract(payload_json, '$.messageId')");
    Ok(sql
        .rows::<Ordinal>(conn)?
        .into_iter()
        .flat_map(|row| row.0)
        .collect())
}

struct Ordinal(Option<(String, u64)>);

impl talia_store::FromRow for Ordinal {
    fn from_row(row: &talia_store::rusqlite::Row<'_>) -> talia_store::rusqlite::Result<Self> {
        // An item without a message id names no message.
        Ok(Self(match row.get::<_, Option<String>>(0)? {
            Some(id) => Some((id, u64::try_from(row.get::<_, i64>(1)?).unwrap_or(0))),
            None => None,
        }))
    }
}

/// Orders by the first turn item of each message, then by creation time and
/// id. `ordinals` holds what [`message_ordinals`] found; `turn_items` adds
/// the items already loaded.
pub(crate) fn sort_messages(
    messages: &mut [Message],
    turn_items: &[TurnItem],
    mut ordinals: HashMap<String, u64>,
) {
    for item in turn_items {
        let (message_id, ordinal) = match item {
            TurnItem::UserMessage(item) => (&item.message_id, item.ordinal),
            TurnItem::AssistantMessage(item) => (&item.message_id, item.ordinal),
            _ => continue,
        };
        ordinals
            .entry(message_id.as_str().to_owned())
            .and_modify(|first| *first = (*first).min(ordinal))
            .or_insert(ordinal);
    }
    let first = |message: &Message| {
        ordinals
            .get(message.id.as_str())
            .copied()
            .unwrap_or(u64::MAX)
    };
    messages.sort_by(|left, right| {
        first(left)
            .cmp(&first(right))
            .then_with(|| left.created_at.cmp(&right.created_at))
            .then_with(|| locale_compare(left.id.as_str(), right.id.as_str()))
    });
}
