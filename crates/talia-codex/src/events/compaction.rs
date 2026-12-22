//! The row of a context compaction.

use serde_json::{Value, json};
use talia_model::*;

use super::Step;
use super::records;
use super::turn::Turn;
use crate::adapter::DRIVER;

/// `emitCompactionItem`.
pub(super) fn show(turn: &mut Turn, id: &str, status: &str, now: Timestamp, step: &mut Step) {
    let at = turn.position(id, now);
    let latest = turn.context_used;
    let running = status == "running";
    let mut counts: Option<(u64, u64)> = None;
    if running {
        let known = { turn.provider_thread.context_usage.as_ref() }
            .and_then(Option::as_ref)
            .map(|usage| usage.used_tokens);
        turn.compactions.insert(id.to_owned(), latest.or(known));
    } else {
        // Codex reports the new size just before the end of the compaction.
        let before = turn.compactions.shift_remove(id).flatten();
        counts = before
            .zip(latest)
            .filter(|(before, after)| status == "completed" && before != after);
    }
    let title = match status {
        "running" => "Compacting context",
        "completed" => "Context compacted",
        "failed" => "Context compaction failed",
        _ => "Context compaction stopped",
    };
    let mut item: Value = json!({
        "id": records::item_id(id),
        "threadId": turn.thread,
        "runId": turn.run,
        "nodeId": turn.node,
        "providerThreadId": turn.provider_thread.id,
        "providerTurnId": turn.id,
        "nativeItemRef": records::native_ref(id),
        "parentItemId": null,
        "ordinal": at.ordinal,
        "type": "compaction",
        "driver": DRIVER,
        "status": status,
        "title": title,
        "startedAt": at.started_at,
        "completedAt": (!running).then_some(now),
        "updatedAt": now,
    });
    if let Some((before, after)) = counts {
        item["beforeTokenCount"] = json!(before);
        item["afterTokenCount"] = json!(after);
    }
    step.item(item);
}
