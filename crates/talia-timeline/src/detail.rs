//! One item as a client reads it when it is opened: `getTurnItem`
//! (`ProjectionStore.getTurnItem` and `projectTurnItemForDetail`). The bodies a
//! snapshot cuts come back, bounded at a much higher size.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};
use talia_contracts::OrchestrationV2NotificationSource as NotificationSource;
use talia_model::{ThreadId, TurnItem, TurnItemId};
use talia_prims::js::trim;
use talia_store::rusqlite::{Connection, params};

use crate::error::Result;
use crate::item;
use crate::rows;
use crate::text::{TRUNCATION_MARKER, truncate_detail};
use crate::tool_output::{MCP_APP_OUTPUT_KEY, mcp_app_reference, omit_image_data, output_images};
use crate::wire;

const MAX_ON_DEMAND_BYTES: usize = 256 * 1024;

/// What JavaScript's `trim` removes, for SQLite's.
const SPACE: &str = " \t\n\r\u{b}\u{c}\u{a0}\u{1680}\u{2000}\u{2001}\u{2002}\u{2003}\u{2004}\u{2005}\u{2006}\u{2007}\u{2008}\u{2009}\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}";

/// The one-command summary of a background notice.
static COMMAND_SUMMARY: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r#"^Command "([^\n\r\x{2028}\x{2029}]+)" (?:finished|failed|was stopped|updated)(?: \(exit -?[0-9]+\))?$"#).ok()
});

/// What shows that a summary names more than one command.
static SEVERAL_COMMANDS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r#""(?: (?:finished|failed|was stopped|updated))?(?: \(exit -?[0-9]+\))?(?: and command "|, command(?: "|(?: (?:finished|failed|was stopped|updated))?(?: \(exit -?[0-9]+\))? and command "))"#).ok()
});

/// The stored item, or `None` where the thread has no item of that id. A
/// deleted thread still has its items.
pub fn turn_item(
    conn: &Connection,
    thread_id: &ThreadId,
    item_id: &TurnItemId,
) -> Result<Option<TurnItem>> {
    let mut items = rows::named_items(
        conn,
        "SELECT payload_json FROM orchestration_v2_projection_turn_items
         WHERE turn_item_id = :item AND thread_id = :thread",
        &[
            (":item", item_id.as_str().to_owned().into()),
            (":thread", thread_id.as_str().to_owned().into()),
        ],
    )?;
    let Some(item) = items.pop() else {
        return Ok(None);
    };
    let mut item = std::sync::Arc::unwrap_or_clone(item);
    recover_command(conn, thread_id, &mut item)?;
    Ok(Some(item))
}

/// The start of the command, when the notice's summary lost its end.
fn command_prefix(summary: &str) -> Option<&str> {
    let command = COMMAND_SUMMARY
        .as_ref()?
        .captures(summary)?
        .get(1)?
        .as_str();
    if SEVERAL_COMMANDS.as_ref()?.is_match(command) {
        return None;
    }
    command
        .strip_suffix('…')
        .filter(|prefix| !prefix.is_empty())
}

/// An old notice carries neither the command nor its id: a start that only one
/// earlier command of the same run has is enough.
fn recover_command(conn: &Connection, thread_id: &ThreadId, item: &mut TurnItem) -> Result<()> {
    let provider_thread = item::provider_thread_id(item).map(str::to_owned);
    let TurnItem::Notification(notice) = item else {
        return Ok(());
    };
    let detail = notice.detail.as_ref().and_then(Option::as_deref);
    if detail.is_some_and(|detail| !trim(detail).is_empty())
        || !matches!(notice.source, NotificationSource::BackgroundCommand(_))
    {
        return Ok(());
    }
    let (Some(run_id), Some(prefix)) = (&notice.run_id, command_prefix(&notice.summary)) else {
        return Ok(());
    };
    let mut statement = conn.prepare_cached(
        "SELECT DISTINCT trim(json_extract(payload_json, '$.input'), ?1) AS command
         FROM orchestration_v2_projection_turn_items
         WHERE thread_id = ?2 AND run_id = ?3
           AND ordinal < ?4 AND type = 'command_execution'
           AND provider_thread_id IS ?5
           AND substr(ltrim(json_extract(payload_json, '$.input'), ?1), 1, length(?6)) = ?6
         LIMIT 2",
    )?;
    let mut commands = statement
        .query_map(
            params![
                SPACE,
                thread_id.as_str(),
                run_id.as_str(),
                i64::try_from(notice.ordinal).unwrap_or(i64::MAX),
                provider_thread,
                prefix
            ],
            |row| row.get::<_, String>(0),
        )?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if commands.len() == 1 {
        notice.detail = commands.pop().map(Some);
    }
    Ok(())
}

fn bounded(text: &str) -> String {
    truncate_detail(text, MAX_ON_DEMAND_BYTES).into_owned()
}

/// Replaces a string that is over the bound.
fn cut(text: &mut String) {
    if text.len() > MAX_ON_DEMAND_BYTES {
        *text = bounded(text);
    }
}

fn cut_present(text: &mut Option<Option<String>>) {
    if let Some(Some(text)) = text {
        cut(text);
    }
}

fn json_bytes(value: &Value) -> usize {
    talia_json::to_string(value).map_or(usize::MAX, |json| json.len())
}

/// `boundDynamicValue`: a value too large becomes its JSON, cut.
fn bound_value(value: Value) -> Value {
    match value {
        Value::String(mut text) => {
            cut(&mut text);
            Value::String(text)
        }
        value => match talia_json::to_string(&value) {
            Ok(json) if json.len() <= MAX_ON_DEMAND_BYTES => value,
            Ok(json) => Value::String(bounded(&json)),
            Err(_) => Value::String("Unserializable tool value".into()),
        },
    }
}

/// `boundToolResult`. A cut output keeps a marker for each image, in order, so
/// that a client can ask for an image by its index.
fn bound_result(output: Value) -> Value {
    let omitted = omit_image_data(output);
    if omitted.is_string() {
        return bound_value(omitted);
    }
    let images = output_images(&omitted);
    match bound_value(omitted) {
        Value::String(text) if !images.is_empty() => {
            let mut blocks = vec![json!({ "type": "text", "text": text })];
            blocks.extend(
                images
                    .into_iter()
                    .map(|mime_type| json!({ "type": "image", "mimeType": mime_type })),
            );
            Value::Array(blocks)
        }
        value => value,
    }
}

/// `boundToolOutput`: the result of an MCP app stays an object.
fn bound_output(output: Value) -> Value {
    let app = output
        .as_object()
        .filter(|output| output.contains_key("result"))
        .and_then(|output| output.get(MCP_APP_OUTPUT_KEY))
        .and_then(mcp_app_reference);
    let Some(app) = app else {
        return bound_result(output);
    };
    let mut output = match output {
        Value::Object(output) => output,
        other => return bound_result(other),
    };
    let result = output.remove("result").unwrap_or_default();
    let mut bounded = Map::new();
    bounded.insert(MCP_APP_OUTPUT_KEY.into(), app);
    bounded.insert("result".into(), bound_app_result(result));
    Value::Object(bounded)
}

/// Whether `boundDynamicValue` leaves the value as it is.
fn fits(value: &Value) -> bool {
    match value {
        Value::String(text) => text.len() <= MAX_ON_DEMAND_BYTES,
        value => json_bytes(value) <= MAX_ON_DEMAND_BYTES,
    }
}

/// `boundMcpAppResult`: the app is given this result, so only the text the
/// model reads is cut.
fn bound_app_result(result: Value) -> Value {
    if fits(&result) {
        return result;
    }
    let mut rest = match result {
        Value::Object(result) if result.get("content").is_some_and(Value::is_array) => result,
        other => return bound_result(other),
    };
    // Its place is kept: upstream takes it out and puts it back last.
    let content = match rest.shift_remove("content") {
        Some(Value::Array(content)) => content,
        _ => Vec::new(),
    };
    rest.insert("content".into(), Value::Array(Vec::new()));
    let Some(mut remaining) =
        MAX_ON_DEMAND_BYTES.checked_sub(json_bytes(&Value::Object(rest.clone())))
    else {
        return json!({
            "content": [{
                "type": "text",
                "text": format!(
                    "Tool result is too large to show here (over {MAX_ON_DEMAND_BYTES} bytes)."
                ),
            }],
            "isError": true,
        });
    };
    let content = match omit_image_data(Value::Array(content)) {
        Value::Array(content) => content,
        _ => Vec::new(),
    };
    let mut kept = Vec::new();
    for block in content {
        // A comma separates every block after the first.
        if !kept.is_empty() {
            remaining = match remaining.checked_sub(1) {
                Some(remaining) => remaining,
                None => break,
            };
        }
        let bytes = json_bytes(&block);
        if bytes <= remaining {
            kept.push(block);
            remaining -= bytes;
            continue;
        }
        kept.extend(cut_block(block, remaining));
        break;
    }
    rest.insert("content".into(), Value::Array(kept));
    Value::Object(rest)
}

/// The text block with the longest cut of its text whose encoding fits:
/// escaping can grow text up to sixfold.
fn cut_block(block: Value, room: usize) -> Option<Value> {
    let Value::Object(mut block) = block else {
        return None;
    };
    if block.get("type").and_then(Value::as_str) != Some("text") {
        return None;
    }
    let text = block.get("text")?.as_str()?.to_owned();
    let mut low = TRUNCATION_MARKER.len();
    let mut high = room.min(text.len());
    let mut fitting = None;
    while low <= high {
        let middle = low + (high - low) / 2;
        block.insert(
            "text".into(),
            truncate_detail(&text, middle).into_owned().into(),
        );
        let candidate = Value::Object(block.clone());
        if json_bytes(&candidate) <= room {
            fitting = Some(candidate);
            low = middle + 1;
        } else {
            high = middle - 1;
        }
    }
    fitting
}

/// `projectTurnItemForDetail`.
pub fn detail(item: TurnItem) -> TurnItem {
    match item {
        TurnItem::Notification(mut v) => {
            if matches!(v.source, NotificationSource::BackgroundCommand(_)) {
                cut_present(&mut v.detail);
            }
            TurnItem::Notification(v)
        }
        TurnItem::CommandExecution(mut v) => {
            cut(&mut v.input);
            cut_present(&mut v.output);
            // Upstream always sets `output`; an absent one goes out as null.
            v.output.get_or_insert(None);
            TurnItem::CommandExecution(v)
        }
        TurnItem::DynamicTool(mut v) => {
            v.input = bound_value(v.input);
            v.output = Some(v.output.flatten().map(bound_output));
            TurnItem::DynamicTool(v)
        }
        TurnItem::Reasoning(mut v) => {
            v.text_omitted = None;
            TurnItem::Reasoning(v)
        }
        TurnItem::Checkpoint(mut v) => {
            v.files_omitted = None;
            TurnItem::Checkpoint(v)
        }
        TurnItem::Subagent(mut v) => {
            v.prompt_omitted = None;
            v.result_omitted = None;
            cut(&mut v.prompt);
            cut_present(&mut v.progress);
            v.progress.get_or_insert(None);
            if let Some(result) = &mut v.result {
                cut(result);
            }
            TurnItem::Subagent(v)
        }
        TurnItem::FileChange(original) => {
            let has_diff = original
                .diff_str
                .as_ref()
                .and_then(Option::as_deref)
                .is_some_and(|diff| !trim(diff).is_empty());
            let projected = wire::turn_item(
                &std::sync::Arc::new(TurnItem::FileChange(original.clone())),
                false,
            );
            let mut projected = std::sync::Arc::unwrap_or_clone(projected);
            if let TurnItem::FileChange(v) = &mut projected {
                if original.diff_str.is_some() {
                    v.diff_str = original.diff_str;
                    cut_present(&mut v.diff_str);
                }
                if !has_diff {
                    if original.old_str.is_some() {
                        v.old_str = original.old_str;
                        cut_present(&mut v.old_str);
                    }
                    if original.new_str.is_some() {
                        v.new_str = original.new_str;
                        cut_present(&mut v.new_str);
                    }
                }
            }
            projected
        }
        item @ TurnItem::Handoff(_) => {
            std::sync::Arc::unwrap_or_clone(wire::turn_item(&std::sync::Arc::new(item), false))
        }
        item => item,
    }
}
