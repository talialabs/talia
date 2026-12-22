//! What a tool of OpenCode shows as in the timeline (`toolItems.ts`).

use serde_json::{Map, Value, json};
use talia_acp::activity::{read_label, search_label};
use talia_prims::js;

/// Search results stay on the timeline wire, so their text is a preview.
const PREVIEW: usize = 8_000;
const MAX_IMAGES: usize = 8;

/// A file a tool gave back.
pub(crate) struct File<'a> {
    pub url: &'a str,
    pub mime: &'a str,
}

/// The kind of item of a tool, by its name (`openCodeToolProjectionKind`).
pub(crate) fn kind(name: &str) -> &'static str {
    if name.starts_with("mcp__")
        || name.starts_with("t3u-")
        || talia_claude_events::shared::is_own_tool("t3-code", name)
    {
        return "dynamic_tool";
    }
    let name = js::to_lower_case(name);
    let has = |part: &str| name.contains(part);
    if name == "todowrite" {
        "dynamic_tool"
    } else if has("bash") || has("shell") {
        "command_execution"
    } else if has("edit") || has("write") || has("patch") {
        "file_change"
    } else if has("web") || name == "codesearch" || name == "code_search" {
        "web_search"
    } else if name == "read" {
        "dynamic_tool"
    } else if ["glob", "grep", "search", "lsp"]
        .iter()
        .any(|part| has(part))
    {
        "file_search"
    } else {
        "dynamic_tool"
    }
}

/// The first of these fields that holds more than white space.
fn filled<'a>(input: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .filter_map(|key| input.get(key)?.as_str())
        .find(|text| !js::trim(text).is_empty())
}

/// The first of these fields that holds text at all.
fn text<'a>(input: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| input.get(key)?.as_str())
}

fn number<'a>(input: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter()
        .find_map(|key| input.get(key).filter(|value| value.is_number()))
}

/// A command the shell tool ran to the end, with a status that is not 0.
pub(crate) fn command_failed(name: &str, metadata: &Value) -> bool {
    kind(name) == "command_execution"
        && number(metadata, &["exit", "exitCode"]).is_some_and(|code| code.as_f64() != Some(0.0))
}

/// The output with the images among the files (`openCodeToolOutput`).
pub(crate) fn output_value(output: Option<&str>, files: &[File<'_>]) -> Option<Value> {
    regex!(
        DATA,
        r"(?i)^data:(image/[a-z0-9.+-]+);base64,([A-Za-z0-9+/]+={0,2})$"
    );
    let images = files
        .iter()
        .filter_map(|file| {
            let found = DATA.captures(file.url)?;
            if js::to_lower_case(&found[1]) != js::to_lower_case(file.mime) {
                return None;
            }
            let mime = js::to_lower_case(file.mime);
            matches!(
                mime.as_str(),
                "image/png" | "image/jpeg" | "image/gif" | "image/webp"
            )
            .then(|| json!({"type": "image", "mimeType": mime, "data": &found[2]}))
        })
        .take(MAX_IMAGES)
        .collect::<Vec<_>>();
    if images.is_empty() {
        return output.map(Value::from);
    }
    let said = output
        .filter(|output| !output.is_empty())
        .map(|output| json!({"type": "text", "text": output}));
    Some(json!({"content": said.into_iter().chain(images).collect::<Vec<_>>()}))
}

fn preview(output: &str) -> String {
    let mut length = 0;
    output
        .chars()
        .take_while(|c| {
            length += c.len_utf16();
            length <= PREVIEW
        })
        .collect()
}

/// The lines of a file or folder without the envelope OpenCode puts them in.
fn read_output(output: &str) -> String {
    regex!(
        HEADER,
        r"^<path>[^\r\n]+</path>\r?\n<type>(directory|file)</type>\r?\n"
    );
    regex!(ENTRIES, r"^<entries>\r?\n((?s:.*?))\r?\n</entries>");
    regex!(CONTENT, r"^<content>(?:\r?\n)?((?s:.*?))\r?\n</content>");
    let Some(header) = HEADER.captures(output) else {
        return output.to_owned();
    };
    let body = &output[header[0].len()..];
    let envelope = if &header[1] == "directory" {
        &ENTRIES
    } else {
        &CONTENT
    };
    // The closing tag counts only when it ends its line.
    let found = envelope.captures(body).filter(|found| {
        let rest = &body[found[0].len()..];
        rest.is_empty() || rest.starts_with('\n') || rest.starts_with("\r\n")
    });
    match found {
        Some(found) => format!("{}{}", &found[1], &body[found[0].len()..]),
        None => output.to_owned(),
    }
}

fn patch_changes(metadata: &Value) -> Vec<Value> {
    let files = metadata["files"].as_array();
    files
        .into_iter()
        .flatten()
        .filter_map(|file| {
            let operation = js::trim(filled(file, &["type", "status"])?);
            let path = js::trim(filled(file, &["filePath", "file"])?);
            Some(match filled(file, &["movePath"]).map(js::trim) {
                Some(moved) => json!({"operation": operation, "path": moved, "oldPath": path}),
                None => json!({"operation": operation, "path": path}),
            })
        })
        .collect()
}

fn single_patch_path(input: &Value) -> Option<String> {
    regex!(MOVE, r"(?m)^\*\*\* Move to:");
    regex!(FILE, r"(?m)^\*\*\* (?:Update|Add|Delete) File:(.*)");
    let patch = text(input, &["patchText"])?;
    if MOVE.is_match(patch) {
        return None;
    }
    let mut files = FILE.captures_iter(patch);
    let first = files.next()?;
    if files.next().is_some() {
        return None;
    }
    let path = js::trim(&first[1]);
    (!path.is_empty()).then(|| path.to_owned())
}

struct Patches {
    diff: Option<String>,
    additions: Option<u64>,
    deletions: Option<u64>,
    path: Option<String>,
    operation: Option<&'static str>,
}

fn file_patches(metadata: &Value) -> Patches {
    let files = metadata["files"].as_array();
    let mut diff = String::new();
    let mut additions = None;
    let mut deletions = None;
    for file in files.into_iter().flatten() {
        let Some(patch) = filled(file, &["patch"]) else {
            continue;
        };
        diff.push_str(patch);
        if !patch.ends_with('\n') {
            diff.push('\n');
        }
        for (total, key) in [(&mut additions, "additions"), (&mut deletions, "deletions")] {
            if let Some(count) = file[key].as_u64() {
                *total = Some(total.unwrap_or(0) + count);
            }
        }
    }
    let single = files
        .filter(|files| files.len() == 1)
        .and_then(|it| it.first());
    let operation =
        single
            .and_then(|file| filled(file, &["status"]))
            .and_then(|status| match status {
                "added" => Some("create"),
                "modified" => Some("edit"),
                "deleted" => Some("delete"),
                _ => None,
            });
    Patches {
        diff: (!diff.is_empty()).then_some(diff),
        additions,
        deletions,
        path: single
            .and_then(|file| filled(file, &["file"]))
            .map(str::to_owned),
        operation,
    }
}

/// What a tool was called with and said.
pub(crate) struct Tool<'a> {
    pub name: &'a str,
    pub input: &'a Value,
    pub output: Option<&'a str>,
    /// The metadata of a call that completed.
    pub metadata: &'a Value,
    pub files: &'a [File<'a>],
}

/// Adds what the item of a tool's kind says to its common fields
/// (`openCodeToolTurnItem`). `item` holds `status` and `title` already.
pub(crate) fn describe(item: &mut Map<String, Value>, tool: &Tool<'_>) {
    let input = tool.input;
    let failed = item.get("status") == Some(&json!("failed"));
    let running = item.get("status") == Some(&json!("running"));
    let mut set = |key: &str, value: Value| {
        item.insert(key.to_owned(), value);
    };
    let output = tool.output;
    let said = output.filter(|output| !js::trim(output).is_empty());
    match kind(tool.name) {
        "command_execution" => {
            set("type", json!("command_execution"));
            let command = filled(input, &["command", "cmd"]).map(str::to_owned);
            let command = command.unwrap_or_else(|| stable(input));
            set("input", json!(command));
            if let Some(description) = filled(input, &["description"]) {
                set("description", json!(description));
            }
            if let Some(output) = output {
                set("output", json!(output));
            }
            if let Some(code) = number(tool.metadata, &["exit", "exitCode"]) {
                set("exitCode", code.clone());
            }
        }
        "file_change" => {
            let old = text(input, &["oldString", "oldText"]);
            let new = text(input, &["newString", "content", "newText"]);
            let patches = file_patches(tool.metadata);
            let diff = filled(tool.metadata, &["diff", "patch"])
                .map(str::to_owned)
                .or(patches.diff)
                .or_else(|| said.filter(|_| failed).map(str::to_owned));
            let patching = tool.name == "apply_patch" || tool.name == "patch";
            let files = if patching {
                patch_changes(tool.metadata)
            } else {
                Vec::new()
            };
            // The clients read the diff of a lone add or delete as the file.
            let lone = files.len() == 1
                && matches!(files[0]["operation"].as_str(), Some("add" | "delete"));
            let operation = if lone {
                Some(if files[0]["operation"] == "add" {
                    "create"
                } else {
                    "delete"
                })
            } else {
                patches.operation
            };
            let name = filled(input, &["filePath", "path", "file"])
                .map(str::to_owned)
                .or_else(|| files.first()?["path"].as_str().map(str::to_owned))
                .or(patches.path)
                .or_else(|| single_patch_path(input).filter(|_| patching && (running || failed)))
                .unwrap_or_else(|| tool.name.to_owned());
            let changes = if lone { Vec::new() } else { files };
            set("type", json!("file_change"));
            set("fileName", json!(name));
            if let Some(old) = old {
                set("oldStr", json!(old));
            }
            if let Some(new) = new {
                set("newStr", json!(new));
            }
            if let Some(diff) = diff {
                set("diffStr", json!(diff));
            }
            if let Some(additions) = patches.additions {
                set("additions", json!(additions));
            }
            if let Some(deletions) = patches.deletions {
                set("deletions", json!(deletions));
            }
            if let Some(operation) = operation.filter(|_| changes.len() <= 1) {
                set("operation", json!(operation));
            }
            if !changes.is_empty() {
                set("changes", Value::Array(changes));
            }
        }
        "file_search" => {
            let query = filled(input, &["pattern", "query"]);
            let path = filled(input, &["path", "filePath"]);
            let pattern = query.or(path);
            let root = path.or(pattern).map(js::trim);
            // Glob lists paths, and a name like `a:12:b.ts` reads as a match.
            let listing = js::to_lower_case(tool.name).contains("glob");
            let data = match (listing, query) {
                (true, Some(query)) => json!({"globPattern": query, "path": path}),
                _ => match pattern {
                    Some(pattern) => json!({"input": input, "pattern": pattern}),
                    None => json!({"input": input}),
                },
            };
            if let Some(label) = data.as_object().and_then(search_label) {
                set("title", json!(label));
            }
            set("type", json!("file_search"));
            if let Some(pattern) = pattern {
                set("pattern", json!(pattern));
            }
            if let (Some(output), Some(root)) = (said, root) {
                let matches = (!listing)
                    .then(|| talia_acp::grep::results(output, root, false))
                    .flatten();
                let results = matches
                    .unwrap_or_else(|| vec![json!({"fileName": root, "preview": preview(output)})]);
                set("results", Value::Array(results));
            }
        }
        "web_search" => {
            set("type", json!("web_search"));
            if let Some(pattern) = filled(input, &["query", "url", "pattern"]) {
                set("patterns", json!([pattern]));
            }
            if let Some(output) = said {
                let mut result = Map::new();
                if let Some(url) = filled(input, &["url"]) {
                    result.insert("url".to_owned(), json!(js::trim(url)));
                }
                result.insert("snippet".to_owned(), json!(preview(output)));
                set("results", json!([result]));
            }
        }
        _ => {
            let path = filled(input, &["filePath", "path", "file"]);
            if let Some(path) = path.filter(|_| js::to_lower_case(tool.name) == "read") {
                set("title", json!(read_label(path, 0)));
            }
            set("type", json!("dynamic_tool"));
            set("toolName", json!(tool.name));
            set("input", input.clone());
            let cleaned = match output {
                Some(output) if tool.name == "read" => Some(read_output(output)),
                other => other.map(str::to_owned),
            };
            if (cleaned.is_some() || !tool.files.is_empty())
                && let Some(value) = output_value(cleaned.as_deref(), tool.files)
            {
                set("output", value);
            }
        }
    }
}

/// `stableJson`: a text as it is, anything else indented.
fn stable(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => talia_json::stringify_pretty(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_envelope_of_a_read_is_taken_off() {
        let output =
            "<path>/a/b.txt</path>\n<type>file</type>\n<content>\n1: one\n2: two\n</content>\nmore";
        assert_eq!(read_output(output), "1: one\n2: two\nmore");
        assert_eq!(read_output("plain"), "plain");
    }
}
