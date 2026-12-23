//! Notes that Codex forgot, which it gets back without a turn.

use std::sync::Arc;

use serde_json::{Value, json};

use super::Shared;

const INJECT: &str = "thread/inject_items";

impl Shared {
    /// `restoreAdditionalContext`: an older Codex drops the notes of a turn
    /// when it compacts, and takes them again only once they change. They go in
    /// after the turn, which would go on for them.
    pub(super) fn keep_context(self: &Arc<Self>, method: &str, thread: &str, params: &Value) {
        let notes = {
            let mut state = self.lock();
            match method {
                "item/completed" if params["item"]["type"] == "contextCompaction" => {
                    state.compacted.insert(thread.to_owned());
                    None
                }
                "turn/completed" => {
                    let is_compacted = state.compacted.remove(thread);
                    let notes = state.context.get(thread);
                    notes.filter(|_| is_compacted).cloned()
                }
                _ => None,
            }
        };
        let Some(notes) = notes.filter(|_| !self.version().keeps_context) else {
            return;
        };
        let items = notes.iter().map(|(key, note)| {
            let text = note["value"].as_str().unwrap_or_default();
            let (role, tag) = match note["kind"] == "untrusted" {
                true => ("user", format!("external_{key}")),
                false => ("developer", key.clone()),
            };
            let text = format!("<{tag}>{text}</{tag}>");
            let content = json!([{ "type": "input_text", "text": text }]);
            json!({ "type": "message", "role": role, "content": content })
        });
        let params = json!({ "threadId": thread, "items": items.collect::<Vec<_>>() });
        let shared = Arc::clone(self);
        tokio::spawn(async move {
            if let Err(error) = shared.ask(INJECT, Some(params)).await {
                tracing::warn!(%error, "Codex did not take the notes it dropped when it compacted");
            }
        });
    }
}
