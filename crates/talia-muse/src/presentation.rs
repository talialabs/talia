//! How a tool call of Muse's is shown (`itemPresentation.ts`).

use serde_json::{Map, Value, json};
use talia_agent_names::stored_label;
use url::Url;

use crate::protocol::Item;

/// `museItemStatus`.
pub fn item_status(item: &Item) -> &'static str {
    match item.status.as_str() {
        "inProgress" => "running",
        "cancelled" => "cancelled",
        "completed"
            if !(item.kind == "compaction"
                && item
                    .outcome
                    .as_deref()
                    .is_some_and(|it| !it.is_empty() && it != "compacted")) =>
        {
            "completed"
        }
        _ => "failed",
    }
}

/// `isMuseCommand`.
pub fn is_command(item: &Item) -> bool {
    let tool = item
        .tool
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase();
    item.kind == "userShell"
        || ["shell", "bash", "exec_command"]
            .iter()
            .any(|it| tool.contains(it))
}

fn filled(text: Option<&str>) -> Option<&str> {
    text.filter(|it| !it.is_empty())
}

/// The fields of the turn item of a tool call, `status` and `title` with them.
pub fn tool_presentation(item: &Item, status: &str) -> Map<String, Value> {
    // Arguments a model is still writing may not be JSON yet.
    let args = filled(item.args.as_deref())
        .and_then(|args| talia_json::parse(args).ok())
        .filter(Value::is_object);
    let string_arg = |keys: &[&str]| {
        let args = args.as_ref()?;
        keys.iter().find_map(|key| args[*key].as_str())
    };
    let tool_name = stored_label(item.tool.as_deref().unwrap_or(&item.kind));
    let tool_name = &*tool_name;
    let title = match item.kind.as_str() {
        "subagent" => filled(item.objective.as_deref())
            .or_else(|| filled(item.role.as_deref()))
            .unwrap_or("Muse agent"),
        "workflow" => filled(item.entry_id.as_deref()).unwrap_or("Workflow"),
        _ => tool_name,
    };
    let detail = (status == "failed").then(|| {
        filled(item.failure_reason.as_deref())
            .map_or_else(|| format!("Muse reported {}.", item.status), str::to_owned)
    });
    let summary = item.summary.as_ref().map(|it| it.join("\n"));
    let text = item
        .visible_output
        .as_deref()
        .or(item.result.as_ref().map(|it| it.summary.as_str()))
        .or(item.text.as_deref())
        .or(summary.as_deref())
        .or(item.final_summary.as_deref())
        .or(item.fallback_text.as_deref())
        .or(item.objective.as_deref())
        .unwrap_or_default();
    let output = match &detail {
        Some(detail) if text.is_empty() => detail.clone(),
        Some(detail) => format!("{detail}\n{text}"),
        None => text.to_owned(),
    };
    let mut out = Map::new();
    let mut set = |key: &str, value: Value| {
        out.insert(key.to_owned(), value);
    };
    set("status", status.into());
    set(
        "title",
        match &detail {
            Some(detail) => format!("{title}: {detail}").into(),
            None => title.into(),
        },
    );

    if is_command(item) {
        set("type", "command_execution".into());
        if let Some(description) = string_arg(&["description"])
            && !talia_prims::js::trim(description).is_empty()
        {
            set("description", description.into());
        }
        let input = item
            .command_text
            .as_deref()
            .or_else(|| string_arg(&["command", "cmd"]))
            .or(item.args.as_deref())
            .unwrap_or_default();
        set("input", input.into());
        set("output", output.into());
        if let Some(code) = item.exit_code {
            set("exitCode", code.into());
        }
        return out;
    }
    let lower = tool_name.to_ascii_lowercase();
    let named = |parts: &[&str]| parts.iter().any(|it| lower.contains(it));
    if item.kind == "toolCall"
        && named(&["write", "edit", "patch"])
        && let Some(file) = string_arg(&["file_path", "path", "filePath"])
            .map(talia_prims::js::trim)
            .filter(|it| !it.is_empty())
    {
        set("type", "file_change".into());
        set("fileName", file.into());
        let fields: [(&str, &[&str]); 3] = [
            ("oldStr", &["old_string", "old_str", "oldStr", "oldText"]),
            (
                "newStr",
                &["new_string", "new_str", "newStr", "newText", "content"],
            ),
            ("diffStr", &["diff", "patch", "diffStr"]),
        ];
        for (field, keys) in fields {
            if let Some(value) = string_arg(keys) {
                set(field, value.into());
            }
        }
        return out;
    }
    if item.kind == "toolCall" && named(&["web", "browse", "fetch"]) {
        set("type", "web_search".into());
        let mut patterns: Vec<String> = string_arg(&["query", "url", "pattern"])
            .map(talia_prims::js::trim)
            .filter(|it| !it.is_empty())
            .map(str::to_owned)
            .into_iter()
            .collect();
        for value in args
            .iter()
            .flat_map(|args| args["urls"].as_array())
            .flatten()
        {
            let Some(url) = value
                .as_str()
                .and_then(|it| Url::parse(talia_prims::js::trim(it)).ok())
            else {
                continue;
            };
            if matches!(url.scheme(), "http" | "https") {
                patterns.push(format!(
                    "{}{}",
                    url.origin().ascii_serialization(),
                    url.path()
                ));
            }
        }
        let page = string_arg(&["url"])
            .map(talia_prims::js::trim)
            .filter(|it| !it.is_empty());
        let hits = (item.tool.as_deref() == Some("web_search") && detail.is_none())
            .then(|| search_hits(text))
            .flatten();
        let results = hits.unwrap_or_else(|| {
            if output.is_empty() {
                return Vec::new();
            }
            let mut result = json!({ "snippet": output });
            if let Some(page) = page {
                result["url"] = page.into();
            }
            vec![result]
        });
        if !patterns.is_empty() {
            set("patterns", json!(patterns));
        }
        if !results.is_empty() {
            set("results", json!(results));
        }
        return out;
    }
    set("type", "dynamic_tool".into());
    set("toolName", tool_name.into());
    let input = match args {
        Some(args) => args,
        None => item.args.clone().unwrap_or_default().into(),
    };
    set("input", input);
    set("output", output.into());
    out
}

/// What `web_search` answers with, when the whole of it reads.
fn search_hits(text: &str) -> Option<Vec<Value>> {
    let output = talia_json::parse(text).ok()?;
    let mut hits = Vec::new();
    for raw in output.get("results")?.as_array()? {
        let raw = raw.as_object()?;
        let mut hit = Map::new();
        for key in ["url", "title", "snippet"] {
            let Some(value) = raw.get(key) else { continue };
            let value = value.as_str()?;
            let value = if key == "snippet" {
                value
            } else {
                talia_prims::js::trim(value)
            };
            if !value.is_empty() {
                hit.insert(key.to_owned(), value.into());
            }
        }
        hits.push(Value::Object(hit));
    }
    Some(hits)
}
