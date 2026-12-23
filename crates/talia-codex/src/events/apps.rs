//! The apps of MCP tool calls (`captureMcpApp`): which calls have one, and the
//! row once its document has been read.

use serde_json::{Value, json};
use talia_model::Timestamp;

use super::{Events, Step, items, records};

/// `codexMcpAppResourceUri`: where the app of a call is, if it has one.
pub(super) fn resource_uri(item: &Value) -> Option<&str> {
    if item["type"] != "mcpToolCall" {
        return None;
    }
    let listed = [
        &item["mcpAppUi"]["resourceUri"],
        &item["mcpAppResourceUri"],
        &item["appContext"]["resourceUri"],
    ];
    let uri = listed.into_iter().find(|uri| !uri.is_null())?.as_str()?;
    uri.starts_with("ui://").then_some(uri)
}

impl Events {
    /// Whether the app of this call is still wanted.
    pub fn is_capturing(&self, turn: &str, item: &str) -> bool {
        let turn = self.turns.get(turn);
        turn.is_some_and(|turn| turn.captures.contains_key(item))
    }

    /// The end of a capture: the call's row, with its app if it was read.
    /// `false` when the row was settled without it, so that nothing shows the
    /// stored document.
    pub fn app_captured(
        &mut self,
        turn_id: &str,
        item_id: &str,
        reference: Option<Value>,
        now: Timestamp,
    ) -> (bool, Step) {
        let mut step = Step::default();
        let Some(turn) = self.turns.get_mut(turn_id) else {
            return (false, step);
        };
        let Some(item) = turn.captures.shift_remove(item_id) else {
            return (false, step);
        };
        let stage = records::stage_of(item["status"].as_str(), now);
        let (node, mut row) = items::show_dynamic(turn, &item, stage);
        if let Some(reference) = reference {
            let mut result = item["result"].clone();
            if item["status"] == "failed"
                && let Some(result) = result.as_object_mut()
            {
                result.insert("isError".into(), true.into());
            }
            row["output"] = json!({ "t3McpApp": reference, "result": result });
        }
        step.node(node);
        step.item(row);
        self.release(turn_id);
        (true, step)
    }
}
