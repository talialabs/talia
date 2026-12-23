//! A tool call whose output comes piece by piece (`tool_call_content_chunk` of
//! version 2), as `adapter.ts` puts it together.

use serde_json::{Value, json};

use crate::item::any_text;
use crate::js::Object;
use crate::model::{CallStatus, ToolCall, content_text};
use crate::policy::{ChangedPaths, changed_paths, merge_changed_paths};

/// The call as it stands with one more piece of content. `None` where the piece
/// has nothing to add.
pub(crate) fn appended(known: Option<&ToolCall>, id: &str, content: &Value) -> Option<ToolCall> {
    let kind = content.get("type").and_then(Value::as_str);
    let text = match kind {
        Some("content") => content.get("content").and_then(content_text),
        Some("diff") => match content.get("changes") {
            Some(_) => content["patch"]["text"].as_str().map(str::to_owned),
            None => content["newText"].as_str().map(str::to_owned),
        },
        _ => None,
    };
    // A diff names files the call changes, which the thread's permissions ask.
    let mut named = Object::new();
    named.insert("content".to_owned(), json!([content]));
    let paths = changed_paths(&named);
    let names = paths != ChangedPaths::default();
    if text.is_none() && !names {
        return None;
    }
    let mut call = known.cloned().unwrap_or_else(|| {
        let mut data = Object::new();
        data.insert("toolCallId".to_owned(), json!(id));
        ToolCall {
            id: id.to_owned(),
            status: Some(CallStatus::InProgress),
            data,
            ..ToolCall::default()
        }
    });
    id.clone_into(&mut call.id);
    if names {
        let all = merge_changed_paths(call.changed_paths.as_ref(), Some(&paths));
        call.changed_paths = Some(all);
    }
    let Some(text) = text else {
        return Some(call);
    };
    let raw = call.data.get("rawOutput");
    if kind == Some("content") && raw.is_none() {
        let content = extended(call.data.get("content"), &text);
        call.data.insert("content".to_owned(), content);
    } else {
        let before = match raw {
            None => call.data.get("content").and_then(any_text),
            Some(Value::String(written)) => Some(written.clone()),
            Some(raw) => raw["text"]
                .as_str()
                .map(str::to_owned)
                .or_else(|| any_text(raw)),
        };
        let text = format!("{}{text}", before.unwrap_or_default());
        let output = json!({"type": "Text", "text": text});
        call.data.insert("rawOutput".to_owned(), output);
    }
    Some(call)
}

/// `appendToolContentText`
fn extended(content: Option<&Value>, text: &str) -> Value {
    let mut entries = content
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let last = entries
        .last_mut()
        .filter(|entry| entry["type"] == "content");
    let written = last
        .map(|entry| &mut entry["content"])
        .filter(|content| content["type"] == "text");
    match written {
        Some(written) if written["text"].is_string() => {
            let so_far = written["text"].as_str().unwrap_or_default();
            written["text"] = json!(format!("{so_far}{text}"));
        }
        _ => entries.push(json!({"type": "content", "content": {"type": "text", "text": text}})),
    }
    Value::Array(entries)
}
