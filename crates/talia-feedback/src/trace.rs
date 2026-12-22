//! `FeedbackTrace.ts`: who spoke and which tools ran in the last few turns,
//! and with `with_text` what was said in the last `turns` of them.

use serde_json::{Value, json};
use talia_prims::DateTimeUtc;

use crate::subject::tool_of;

const TURNS: usize = 5;
const MAX_ENTRIES: usize = 80;
const MAX_TEXT: usize = 1_000;
const MAX_BYTES: usize = 16_000;

pub(crate) const ITEM_TYPES: [&str; 8] = [
    "user_message",
    "assistant_message",
    "dynamic_tool",
    "command_execution",
    "file_change",
    "file_search",
    "web_search",
    "subagent",
];

/// Started turns outlined for a report that spans `turns`.
pub(crate) fn window(turns: usize) -> usize {
    turns.clamp(TURNS, MAX_ENTRIES)
}

pub(crate) struct Input<'a> {
    /// Runs and turn items, as they are stored.
    pub runs: &'a [Value],
    pub items: &'a [Value],
    pub turns: usize,
    pub with_text: bool,
    pub sensitive: &'a [String],
    pub tools: &'a [String],
    /// Whether the run's harness names its own tools apart from other servers'.
    pub names_built_ins: &'a dyn Fn(&str) -> bool,
    pub submitting_run: &'a str,
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn built_in_name(name: &str) -> bool {
    let mut characters = name.chars();
    characters
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
        && name.len() <= 64
        && characters.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn tool_name(item: &Value, input: &Input<'_>, instance: &str) -> String {
    match text(item, "type") {
        "command_execution" => return "shell".to_owned(),
        "dynamic_tool" => {}
        other => return other.to_owned(),
    }
    let name = text(item, "toolName");
    if let Some(ours) = tool_of(name, input.tools) {
        return ours;
    }
    let built_in = (input.names_built_ins)(instance)
        && item["toolSource"]["kind"] != "integration"
        && !name
            .get(..3)
            .is_some_and(|start| start.eq_ignore_ascii_case("mcp"))
        && built_in_name(name);
    if built_in { name } else { "mcp" }.to_owned()
}

fn outcome(item: &Value) -> &'static str {
    match text(item, "status") {
        "failed" => "error",
        "completed" => {
            let failed = text(item, "type") == "command_execution"
                && (item["exitCode"].as_i64().unwrap_or(0) != 0
                    || item["outputIndicatesFailure"] == true);
            if failed { "error" } else { "ok" }
        }
        _ => "unfinished",
    }
}

fn trace(turns: usize, truncated: bool, entries: &[Value]) -> Value {
    let mut spoken: Vec<i64> = entries
        .iter()
        .filter(|entry| entry.get("text").is_some())
        .filter_map(|entry| entry["turn"].as_i64())
        .collect();
    spoken.dedup();
    json!({
        "turns": turns,
        "textTurns": spoken.len(),
        "truncated": truncated,
        "entries": entries,
    })
}

pub(crate) fn build(input: &Input<'_>) -> Value {
    let window = window(input.turns);
    let mut started: Vec<&Value> = input
        .runs
        .iter()
        .filter(|run| !run["startedAt"].is_null())
        .collect();
    started.sort_by_key(|run| run["ordinal"].as_i64());
    let runs = &started[started.len().saturating_sub(window)..];
    let first_text = input
        .with_text
        .then(|| runs.len().saturating_sub(input.turns) + 1);
    let mut truncated = input.turns > window && started.len() >= window;
    let mut found: Vec<(usize, &Value, &str)> = input
        .items
        .iter()
        .filter(|item| item["parentItemId"].is_null())
        .filter_map(|item| {
            let id = item["runId"].as_str()?;
            let turn = runs.iter().position(|run| text(run, "id") == id)?;
            // The call that makes this report is still running.
            let submitting = id == input.submitting_run
                && text(item, "type") == "dynamic_tool"
                && outcome(item) == "unfinished"
                && tool_of(text(item, "toolName"), input.tools).as_deref() == Some("t3_feedback");
            (!submitting).then(|| (turn + 1, item, text(runs[turn], "providerInstanceId")))
        })
        .collect();
    found.sort_by_key(|(turn, item, _)| (*turn, item["ordinal"].as_i64()));
    let mut entries: Vec<Value> = Vec::new();
    for (turn, item, instance) in found {
        let kind = text(item, "type");
        if kind == "user_message" || kind == "assistant_message" {
            let said = text(item, "text");
            let role = if kind == "user_message" {
                "user"
            } else {
                "assistant"
            };
            let mut entry = json!({ "turn": turn, "type": role, "length": said.chars().count() });
            if first_text.is_some_and(|first| turn >= first) {
                let (scrubbed, cut) = crate::scrub::scrub(said, input.sensitive, MAX_TEXT);
                truncated |= cut;
                entry["text"] = scrubbed.into();
            }
            entries.push(entry);
            continue;
        }
        let mut entry = json!({
            "turn": turn,
            "type": "tool",
            "tool": tool_name(item, input, instance),
            "outcome": outcome(item),
        });
        let time = |key: &str| item[key].as_str().and_then(DateTimeUtc::parse);
        if let (Some(from), Some(to)) = (time("startedAt"), time("completedAt")) {
            entry["durationMs"] = (to.millis() - from.millis()).max(0).into();
        }
        entries.push(entry);
    }
    // Tool calls go first, oldest first, so the messages of every turn stay.
    while entries.len() > MAX_ENTRIES {
        let tool = entries.iter().position(|entry| entry["type"] == "tool");
        entries.remove(tool.unwrap_or(0));
        truncated = true;
    }
    while talia_json::stringify(&trace(runs.len(), truncated, &entries)).len() > MAX_BYTES {
        truncated = true;
        match entries.iter().position(|entry| entry.get("text").is_some()) {
            Some(at) => {
                if let Some(entry) = entries[at].as_object_mut() {
                    entry.shift_remove("text");
                }
            }
            None if entries.is_empty() => break,
            None => {
                entries.remove(0);
            }
        }
    }
    trace(runs.len(), truncated, &entries)
}
