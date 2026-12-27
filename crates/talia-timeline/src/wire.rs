//! What is cut from a projection before it goes on the wire
//! (`WireProjection.ts`): tool inputs and outputs, diffs, handoff bodies, long
//! checkpoint file lists and, for clients that ask, settled bodies.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use regex::Regex;
use serde_json::{Value, json};
use talia_contracts::OrchestrationV2CheckpointFileSummary as FileSummary;
use talia_contracts::OrchestrationV2CheckpointFileTotals as FileTotals;
use talia_contracts::OrchestrationV2NotificationSource as NotificationSource;
use talia_contracts::OrchestrationV2SubagentStatus as SubagentStatus;
use talia_contracts::OrchestrationV2TurnItemStatus as ItemStatus;
use talia_contracts::lit;
use talia_model::{Checkpoint, ContextHandoff, EventBody, Subagent, TurnItem};
use talia_prims::js::{is_js_whitespace, trim, utf16_len};

use crate::counts;
use crate::item::{self, Item};
use crate::projection::Projection;
use crate::text::{first_line_preview, single_line_preview, truncate_detail};
use crate::tool_output::{command_output_indicates_failure, compact_dynamic_output};

const MAX_CHECKPOINT_FILES: usize = 200;
const MAX_DETAIL_BYTES: usize = 32_768;
const MAX_DYNAMIC_VALUE_BYTES: usize = 16_384;
const REASONING_THRESHOLD: usize = 240;
const REASONING_PREVIEW: usize = 200;
const PROMPT_PREVIEW: usize = 280;
const RESULT_PREVIEW: usize = 320;

static MARKDOWN_LINK: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"!?\[([^\]]+)\]\((?:\\[^\n\r\x{2028}\x{2029}]|[^\\()]|\((?:\\[^\n\r\x{2028}\x{2029}]|[^\\()])*\))*\)").ok()
});

static HEADING: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(\*\*[^*\r\n]+\*\*)[ \t]*\r?\n").ok());

fn non_blank(text: &str) -> bool {
    !trim(text).is_empty()
}

/// The new value of a detail string that is over the cap.
fn cut(value: &str) -> Option<String> {
    match truncate_detail(value, MAX_DETAIL_BYTES) {
        Cow::Borrowed(_) => None,
        Cow::Owned(cut) => Some(cut),
    }
}

/// `summarizeDynamicValue`: a large tool input becomes its first line.
fn summarize_value(value: &Value) -> Option<Value> {
    let serialized: Cow<'_, str> = match value {
        Value::String(text) if utf16_len(text) > MAX_DYNAMIC_VALUE_BYTES => Cow::Borrowed(text),
        _ => {
            let written = talia_json::to_string(value).ok()?;
            if written.len() <= MAX_DYNAMIC_VALUE_BYTES {
                return None;
            }
            match value {
                Value::String(text) => Cow::Borrowed(text),
                _ => Cow::Owned(written),
            }
        }
    };
    let summary =
        first_line_preview(&serialized, 160).unwrap_or_else(|| "Large tool output".into());
    Some(json!({ "summary": summary, "truncated": true }))
}

fn has_value(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::String(text) => non_blank(text),
        Value::Array(items) => !items.is_empty(),
        Value::Object(object) => !object.is_empty(),
        Value::Bool(_) | Value::Number(_) => true,
    }
}

fn totals(files: &[FileSummary]) -> FileTotals {
    FileTotals {
        count: files.len() as u64,
        additions: files.iter().map(|file| file.additions).sum(),
        deletions: files.iter().map(|file| file.deletions).sum(),
    }
}

/// The item without what a client never draws, or fetches when it needs it.
/// `None` when there is nothing to cut.
fn without_bulk(item: &TurnItem) -> Option<TurnItem> {
    match item {
        TurnItem::Notification(v) => {
            // Upstream's `command`, which talia holds in its stored spelling.
            if !matches!(v.source, NotificationSource::BackgroundCommand(_)) {
                return None;
            }
            let detail = cut(v.detail.as_ref()?.as_deref()?)?;
            let mut v = v.clone();
            v.detail = Some(Some(detail));
            v.detail_truncated = Some(Some(true));
            Some(TurnItem::Notification(v))
        }
        TurnItem::Checkpoint(v) => {
            if v.files.len() <= MAX_CHECKPOINT_FILES || v.files_total.is_some() {
                return None;
            }
            let mut v = v.clone();
            v.files_total = Some(totals(&v.files));
            v.files.truncate(MAX_CHECKPOINT_FILES);
            Some(TurnItem::Checkpoint(v))
        }
        TurnItem::Handoff(v) => {
            v.summary.as_ref()?;
            let mut v = v.clone();
            v.summary = None;
            Some(TurnItem::Handoff(v))
        }
        TurnItem::CommandExecution(v) => {
            let output = v.output.as_ref().and_then(Option::as_deref);
            // A successful search can print "ENOENT", so output decides only
            // when there is no exit code.
            let failed = match v.exit_code {
                Some(Some(code)) => code != 0,
                _ => {
                    v.output_indicates_failure == Some(Some(true))
                        || output.is_some_and(command_output_indicates_failure)
                }
            };
            if v.output.is_none() && !failed {
                return None;
            }
            let has_output = output.is_some_and(non_blank);
            // A runner's summary is at the end of the output the wire drops.
            let tests = output
                .filter(|_| failed)
                .and_then(|output| counts::failed_tests(&v.input, output));
            let mut v = v.clone();
            v.output = None;
            if failed {
                v.output_indicates_failure = Some(Some(true));
            }
            if let Some(tests) = tests {
                v.failed_test_count = Some(Some(tests));
            }
            if has_output {
                v.output_omitted = Some(Some(true));
            }
            Some(TurnItem::CommandExecution(v))
        }
        TurnItem::FileChange(v) => {
            if v.diff_str.is_none() && v.old_str.is_none() && v.new_str.is_none() {
                return None;
            }
            let diff = v
                .diff_str
                .as_ref()
                .and_then(Option::as_deref)
                .filter(|diff| v.status == ItemStatus::Failed && non_blank(diff))
                .map(|diff| truncate_detail(diff, MAX_DETAIL_BYTES).into_owned());
            let told = |count: &Option<Option<u64>>| count.flatten().is_some();
            let counted = (diff.is_none() && !told(&v.additions) && !told(&v.deletions))
                .then(|| {
                    counts::file_change(
                        v.diff_str.as_ref().and_then(Option::as_deref),
                        v.old_str.as_ref().and_then(Option::as_deref),
                        v.new_str.as_ref().and_then(Option::as_deref),
                        v.changes.as_ref().and_then(Option::as_deref),
                    )
                })
                .flatten();
            let mut v = v.clone();
            v.diff_str = diff.map(Some);
            v.old_str = None;
            v.new_str = None;
            if let Some((added, removed)) = counted {
                v.additions = Some(Some(added));
                v.deletions = Some(Some(removed));
            }
            Some(TurnItem::FileChange(v))
        }
        TurnItem::Subagent(v) => {
            let mut v = v.clone();
            if let Some(prompt) = cut(&v.prompt) {
                v.prompt = prompt;
            }
            // Upstream always sets `progress`; an absent one goes out as null.
            let progress = v.progress.take().flatten();
            v.progress = Some(progress.map(|progress| cut(&progress).unwrap_or(progress)));
            if let Some(result) = v.result.as_deref().and_then(cut) {
                v.result = Some(result);
            }
            Some(TurnItem::Subagent(v))
        }
        TurnItem::DynamicTool(v) => {
            let raw = v.output.as_ref().and_then(Option::as_ref);
            let input = summarize_value(&v.input);
            let tool_name = v.tool_name.as_ref().map(|name| name.as_str());
            let mut projected = v.clone();
            projected.output = raw
                .and_then(|raw| compact_dynamic_output(raw, tool_name))
                .map(Some);
            if let Some(input) = input {
                projected.input = input;
            }
            if raw.is_some_and(has_value) || crate::is_expired(item) {
                projected.output_omitted = Some(Some(true));
            }
            Some(TurnItem::DynamicTool(projected))
        }
        _ => None,
    }
}

/// `compactReasoningPreview`: a leading `**Heading**` line survives.
fn reasoning_preview(value: &str, max: usize) -> String {
    let start = value.trim_start_matches(is_js_whitespace);
    let found = HEADING.as_ref().and_then(|heading| heading.captures(start));
    let Some((whole, heading)) = found.as_ref().and_then(|c| Some((c.get(0)?, c.get(1)?))) else {
        return single_line_preview(value, max);
    };
    let heading = heading.as_str();
    let Some(left) = max.checked_sub(utf16_len(heading)) else {
        return single_line_preview(value, max);
    };
    let rest = &start[whole.end()..];
    // One unit goes to the newline.
    if left <= 2 {
        return if left == 2 && non_blank(rest) {
            format!("{heading}\n…")
        } else {
            heading.to_owned()
        };
    }
    let body = single_line_preview(rest, left - 1);
    if body.is_empty() {
        heading.to_owned()
    } else {
        format!("{heading}\n{body}")
    }
}

/// The settled bodies a client can fetch again, as `(prompt, result)`
/// replacements (`compactSettledSubagentBodies`).
fn settled_previews(
    failed: bool,
    title: Option<&str>,
    prompt: &str,
    progress: Option<&str>,
    result: Option<&str>,
) -> (Option<String>, Option<String>) {
    let has_fallback = result.is_some_and(non_blank) || progress.is_some_and(non_blank);
    let next_prompt = if title.is_some_and(non_blank) && has_fallback {
        (!prompt.is_empty()).then(String::new)
    } else {
        (utf16_len(prompt) > PROMPT_PREVIEW).then(|| single_line_preview(prompt, PROMPT_PREVIEW))
    };
    // A failed subagent carries its diagnostics in `result`.
    let next_result = result
        .filter(|result| !failed && utf16_len(result) > RESULT_PREVIEW)
        .map(|result| {
            let plain = match MARKDOWN_LINK.as_ref() {
                Some(link) => link.replace_all(result, "$1"),
                None => Cow::Borrowed(result),
            };
            single_line_preview(&plain, RESULT_PREVIEW)
        });
    (next_prompt, next_result)
}

fn item_settled(status: ItemStatus) -> bool {
    matches!(
        status,
        ItemStatus::Completed
            | ItemStatus::Failed
            | ItemStatus::Cancelled
            | ItemStatus::Interrupted
    )
}

/// A subagent record with its settled bodies shortened.
pub fn compact_subagent(subagent: &Subagent) -> Option<Subagent> {
    if !matches!(
        subagent.status,
        SubagentStatus::Completed
            | SubagentStatus::Failed
            | SubagentStatus::Cancelled
            | SubagentStatus::Interrupted
    ) {
        return None;
    }
    let (prompt, result) = settled_previews(
        subagent.status == SubagentStatus::Failed,
        subagent.title.as_deref(),
        &subagent.prompt,
        subagent.progress.as_ref().and_then(Option::as_deref),
        subagent.result.as_deref(),
    );
    if prompt.is_none() && result.is_none() {
        return None;
    }
    let mut next = subagent.clone();
    if let Some(prompt) = prompt {
        next.prompt = prompt;
        next.prompt_omitted = Some(lit::True);
    }
    if let Some(result) = result {
        next.result = Some(result);
        next.result_omitted = Some(lit::True);
    }
    Some(next)
}

/// The body compaction clients opt into (`compactTurnItemBodyForWire`).
pub fn compact_item(item: &TurnItem) -> Option<TurnItem> {
    match item {
        TurnItem::Reasoning(v) => {
            if v.streaming || !item_settled(v.status) || utf16_len(&v.text) <= REASONING_THRESHOLD {
                return None;
            }
            let preview = reasoning_preview(&v.text, REASONING_PREVIEW);
            let mut v = v.clone();
            if !preview.is_empty() {
                v.text_omitted = Some(lit::True);
            }
            v.text = preview;
            Some(TurnItem::Reasoning(v))
        }
        TurnItem::Subagent(v) => {
            if !item_settled(v.status) {
                return None;
            }
            let (prompt, result) = settled_previews(
                v.status == ItemStatus::Failed,
                v.title.as_deref(),
                &v.prompt,
                v.progress.as_ref().and_then(Option::as_deref),
                v.result.as_deref(),
            );
            if prompt.is_none() && result.is_none() {
                return None;
            }
            let mut v = v.clone();
            if let Some(prompt) = prompt {
                v.prompt = prompt;
                v.prompt_omitted = Some(lit::True);
            }
            if let Some(result) = result {
                v.result = Some(result);
                v.result_omitted = Some(lit::True);
            }
            Some(TurnItem::Subagent(v))
        }
        TurnItem::Checkpoint(v) => {
            if v.files.is_empty() {
                return None;
            }
            let mut v = v.clone();
            v.files_total = v.files_total.or_else(|| Some(totals(&v.files)));
            v.files = Vec::new();
            v.files_omitted = Some(lit::True);
            Some(TurnItem::Checkpoint(v))
        }
        _ => None,
    }
}

/// `projectTurnItemForWire`.
pub fn turn_item(item: &Item, compact: bool) -> Item {
    let projected = without_bulk(item);
    let compacted = compact
        .then(|| compact_item(projected.as_ref().unwrap_or(item)))
        .flatten();
    match compacted.or(projected) {
        Some(next) => Arc::new(next),
        None => Arc::clone(item),
    }
}

/// `capCheckpointFiles`.
fn cap_checkpoint(checkpoint: &mut Checkpoint) {
    if checkpoint.files.len() <= MAX_CHECKPOINT_FILES || checkpoint.files_total.is_some() {
        return;
    }
    checkpoint.files_total = Some(totals(&checkpoint.files));
    checkpoint.files.truncate(MAX_CHECKPOINT_FILES);
}

/// Also marks a mid-thread baseline, which restores the conversation only
/// (`projectRewindCheckpoint`).
pub fn rewind_checkpoint(checkpoint: &mut Checkpoint) {
    cap_checkpoint(checkpoint);
    if checkpoint.app_run_ordinal.is_none()
        && checkpoint.run_id.is_none()
        && checkpoint.ordinal_within_scope > 0
    {
        checkpoint.conversation_only = Some(Some(lit::True));
    }
}

/// A handoff without the history it delivered (`projectContextHandoffForWire`).
pub fn context_handoff(handoff: &mut ContextHandoff) {
    handoff.history = None;
    handoff.summary_text = String::new();
    if let Some(Some(delivery)) = handoff.delivery.as_mut() {
        delivery.item_ids = Vec::new();
        delivery.omitted_item_ids = None;
        delivery.run_id = None;
    }
}

/// Applies `map` to every item, once for each `key`, so that the rows that
/// shared an item still do. `None` leaves the item as it is.
pub(crate) fn map_items<K: std::hash::Hash + Eq>(
    projection: &mut Projection,
    local_only: bool,
    key: impl Fn(&Item) -> K,
    map: impl Fn(&Item) -> Item,
) {
    // The old item is kept so that its address is not reused during the walk.
    let mut mapped: HashMap<K, (Item, Item)> = HashMap::new();
    let mut once = |item: &mut Item| {
        let next = &mapped
            .entry(key(item))
            .or_insert_with(|| (Arc::clone(item), map(item)))
            .1;
        *item = Arc::clone(next);
    };
    for item in &mut projection.turn_items {
        once(item);
    }
    let thread_id = &projection.thread.id;
    for row in &mut projection.visible_turn_items {
        if local_only
            && row.visibility != crate::projection::Visibility::Local
            && row.source_thread_id != *thread_id
        {
            continue;
        }
        once(&mut row.item);
    }
}

pub(crate) fn address(item: &Item) -> usize {
    Arc::as_ptr(item) as usize
}

/// `capProjectionCheckpointFilesForWire`.
pub fn cap_projection_checkpoints(projection: &mut Projection) {
    for checkpoint in &mut projection.checkpoints {
        rewind_checkpoint(checkpoint);
    }
    map_items(projection, false, address, |item| {
        if matches!(**item, TurnItem::Checkpoint(_))
            && let Some(capped) = without_bulk(item)
        {
            return Arc::new(capped);
        }
        Arc::clone(item)
    });
}

/// `projectThreadProjectionForWire`.
pub fn projection(projection: &mut Projection, compact: bool) {
    for checkpoint in &mut projection.checkpoints {
        rewind_checkpoint(checkpoint);
    }
    for handoff in &mut projection.context_handoffs {
        context_handoff(handoff);
    }
    if compact {
        compact_subagents(&mut projection.subagents);
    }
    map_items(
        projection,
        false,
        |item| (item::thread_id(item).clone(), item::id(item).clone()),
        |item| turn_item(item, compact),
    );
}

fn compact_subagents(subagents: &mut [Subagent]) {
    for subagent in subagents {
        if let Some(next) = compact_subagent(subagent) {
            *subagent = next;
        }
    }
}

/// `omitProjectionCheckpointFilesForWire`: checkpoints keep their totals.
pub fn omit_checkpoint_files(projection: &mut Projection) {
    for checkpoint in &mut projection.checkpoints {
        if !checkpoint.files.is_empty() {
            let total = totals(&checkpoint.files);
            checkpoint.files_total.get_or_insert(total);
            checkpoint.files = Vec::new();
        }
    }
    map_items(projection, false, address, |item| {
        if matches!(**item, TurnItem::Checkpoint(_))
            && let Some(omitted) = compact_item(item)
        {
            return Arc::new(omitted);
        }
        Arc::clone(item)
    });
}

/// `compactProjectionItemBodiesForWire`.
pub fn compact_projection(projection: &mut Projection) {
    compact_subagents(&mut projection.subagents);
    map_items(projection, false, address, |item| {
        match compact_item(item) {
            Some(next) => Arc::new(next),
            None => Arc::clone(item),
        }
    });
}

/// `projectDomainEventForWire`.
pub fn event(body: &mut EventBody) {
    match body {
        EventBody::TurnItemUpdated(item) => {
            if let Some(next) = without_bulk(item) {
                **item = next;
            }
        }
        EventBody::ContextHandoffUpdated(handoff) => context_handoff(handoff),
        EventBody::CheckpointCaptured(checkpoint) => rewind_checkpoint(checkpoint),
        _ => {}
    }
}

/// The compaction clients opt into, for a live event
/// (`compactThreadStreamItemForWire`).
pub fn compact_event(body: &mut EventBody) {
    match body {
        EventBody::TurnItemUpdated(item) => {
            if let Some(next) = compact_item(item) {
                **item = next;
            }
        }
        EventBody::SubagentUpdated(subagent) => {
            if let Some(next) = compact_subagent(subagent) {
                **subagent = next;
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_heading_survives_compaction() {
        assert_eq!(
            reasoning_preview(" \n**Plan**\r\nfirst\n\nsecond", 200),
            "**Plan**\nfirst second"
        );
        assert_eq!(reasoning_preview("**Plan**\nbody", 9), "**Plan**");
        assert_eq!(reasoning_preview("**Plan**\nbody", 10), "**Plan**\n…");
    }
}
