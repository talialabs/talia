//! A snapshot as a client asked for it: cut for the wire, bounded to its
//! budget, and in the compact forms it opted into.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Map, Value};

use crate::bounded::{bounded, is_local};
use crate::error::Result;
use crate::policy;
use crate::projection::Projection;
use crate::read::Snapshot;
use crate::{dedupe, wire};

/// What a client asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WireOptions {
    /// Leave local rows out of `turnItems`; the client puts them back.
    pub compact_turn_items: bool,
    /// Blank bodies that a record already carries.
    pub dedupe_bodies: bool,
    /// Send ids once, in a table.
    pub compact_ids: bool,
    /// Shorten settled reasoning, subagent and checkpoint bodies.
    pub compact_item_bodies: bool,
    /// Keep only the messages the window needs.
    pub prune_off_window_messages: bool,
}

/// `omitLocalVisibleTurnItems`: `turnItems` without the leading items that are
/// the local rows themselves. False, and unchanged, when they are not.
fn omit_local_visible(projection: &mut Projection) -> bool {
    let mut omitted = 0;
    for row in &projection.visible_turn_items {
        if !is_local(row, projection) {
            continue;
        }
        if !projection
            .turn_items
            .get(omitted)
            .is_some_and(|item| Arc::ptr_eq(item, &row.item))
        {
            return false;
        }
        omitted += 1;
    }
    projection.turn_items.drain(..omitted);
    omitted > 0
}

/// An encoded snapshot, and the records it carries.
#[derive(Debug)]
pub struct Response {
    /// From `snapshotSequence` on, in upstream's order.
    pub fields: Map<String, Value>,
    pub projection: Projection,
}

/// A bounded snapshot.
pub fn bounded_snapshot(snapshot: Snapshot, options: WireOptions) -> Result<Response> {
    let mut projection = snapshot.projection;
    wire::projection(&mut projection, false);
    let window = bounded(
        projection,
        snapshot.snapshot_sequence,
        &policy::PAGE,
        options.prune_off_window_messages,
        snapshot.detached_prompt.as_ref(),
    );
    let mut projection = window.projection;
    wire::cap_projection_checkpoints(&mut projection);
    if options.compact_item_bodies {
        wire::compact_projection(&mut projection);
    }
    if options.dedupe_bodies {
        dedupe::snapshot(&mut projection);
    }
    let omitted = options.compact_turn_items && omit_local_visible(&mut projection);

    let mut fields = Map::new();
    fields.insert("snapshotSequence".into(), snapshot.snapshot_sequence.into());
    fields.insert("projection".into(), serde_json::to_value(&projection)?);
    fields.insert("historyCursor".into(), window.history_cursor.into());
    fields.insert("hasMoreHistory".into(), window.has_more_history.into());
    fields.insert(
        "latestLocalTurnOrdinal".into(),
        window.latest_local_turn_ordinal.into(),
    );
    if let Some(cursor) = window.history_gap_cursor {
        fields.insert("historyGapCursor".into(), cursor.into());
    }
    if omitted {
        fields.insert("turnItemsOmitLocalVisible".into(), true.into());
    }
    if options.compact_ids {
        intern_ids(&mut fields, "projection");
    }
    Ok(Response { fields, projection })
}

/// The fields of a snapshot of the whole thread.
pub fn full_snapshot(snapshot: Snapshot, options: WireOptions) -> Result<Response> {
    let mut projection = snapshot.projection;
    wire::projection(&mut projection, options.compact_item_bodies);
    if options.dedupe_bodies {
        dedupe::snapshot(&mut projection);
    }
    let mut fields = Map::new();
    fields.insert("snapshotSequence".into(), snapshot.snapshot_sequence.into());
    fields.insert("projection".into(), serde_json::to_value(&projection)?);
    Ok(Response { fields, projection })
}

fn is_id_key(key: &str) -> bool {
    key == "id" || key.ends_with("Id")
}

/// The response's table of ids.
#[derive(Default)]
struct IdTable {
    ids: Vec<Value>,
    at: HashMap<String, usize>,
}

impl IdTable {
    fn intern(&mut self, value: &mut Value) {
        // A string and a number that print alike are different ids.
        let key = match value {
            Value::String(text) => format!("s{text}"),
            Value::Number(number) => format!("n{number}"),
            _ => return,
        };
        let next = self.ids.len();
        let position = *self.at.entry(key).or_insert(next);
        if position == next {
            self.ids.push(value.take());
        }
        *value = position.into();
    }

    /// The records among the values of `container`, and in its lists.
    fn records(&mut self, container: &mut Map<String, Value>) {
        for value in container.values_mut() {
            match value {
                Value::Array(entries) => {
                    for entry in entries {
                        if let Value::Object(record) = entry {
                            self.record(record);
                        }
                    }
                }
                Value::Object(record) => self.record(record),
                _ => {}
            }
        }
    }

    fn record(&mut self, record: &mut Map<String, Value>) {
        for (key, value) in record.iter_mut() {
            if is_id_key(key) {
                self.intern(value);
            } else if key.ends_with("Ids")
                && let Value::Array(values) = value
            {
                for value in values {
                    self.intern(value);
                }
            } else if key == "item"
                && let Value::Object(item) = value
            {
                self.record(item);
            }
        }
    }
}

/// The opt-in wire form of `orchestrationV2IdTable.ts`: ids in the records of
/// `container` become indexes into `ids`, which goes last.
pub fn intern_ids(response: &mut Map<String, Value>, container: &str) {
    let mut table = IdTable::default();
    let Some(Value::Object(records)) = response.get_mut(container) else {
        return;
    };
    table.records(records);
    response.insert("ids".into(), table.ids.into());
}

/// The same for a response whose records sit at its top level.
pub fn intern_top_ids(response: &mut Map<String, Value>) {
    let mut table = IdTable::default();
    table.records(response);
    response.insert("ids".into(), table.ids.into());
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn ids_are_numbered_as_they_appear() {
        let response = json!({
            "projection": {
                "thread": {"id": "t", "projectId": "p"},
                "rows": [{"sourceThreadId": "t", "item": {"id": "i", "taskIds": ["i", null]}}],
                "updatedAt": "now",
            },
        });
        let Value::Object(mut response) = response else {
            unreachable!()
        };
        intern_ids(&mut response, "projection");
        assert_eq!(
            Value::Object(response),
            json!({
                "projection": {
                    "thread": {"id": 0, "projectId": 1},
                    "rows": [{"sourceThreadId": 0, "item": {"id": 2, "taskIds": [2, null]}}],
                    "updatedAt": "now",
                },
                "ids": ["t", "p", "i"],
            })
        );
    }
}
