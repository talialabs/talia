//! The timeline item of a tool call: `buildAcpStandardToolTurnItem` and its
//! helpers in `adapter.ts`.

use serde_json::{Value, json};
use talia_prims::js::{to_lower_case, trim, trim_start};

use crate::activity::{read_label, search_label};
use crate::js::{Object, filled, object, present, put, regex, text, trimmed};
use crate::mcp;
use crate::model::{McpIdentity, ToolCall};
use crate::policy::ChangedPaths;
use crate::{diff, grep};

/// Bytes given as a list of numbers.
fn bytes_text(value: &Value) -> Option<String> {
    let bytes = value.as_array().filter(|bytes| !bytes.is_empty())?;
    let bytes: Option<Vec<u8>> = bytes
        .iter()
        .map(|byte| byte.as_i64().map(|byte| byte.to_le_bytes()[0]))
        .collect();
    let text = String::from_utf8_lossy(&bytes?).into_owned();
    let text = text
        .strip_prefix('\u{feff}')
        .map(str::to_owned)
        .unwrap_or(text);
    (!text.is_empty()).then_some(text)
}

const TEXT_KEYS: [&str; 9] = [
    "output_for_prompt",
    "stdout",
    "stderr",
    "output",
    "combinedOutput",
    "combined_output",
    "content",
    "text",
    "message",
];

/// The text in whatever a tool returned (`textFromUnknown`).
#[must_use]
pub fn any_text(value: &Value) -> Option<String> {
    if let Value::String(text) = value {
        return Some(text.clone());
    }
    if let Some(text) = bytes_text(value) {
        return Some(text);
    }
    if let Value::Array(entries) = value {
        let parts: Vec<String> = entries
            .iter()
            .filter_map(any_text)
            .filter(|text| !text.is_empty())
            .collect();
        return (!parts.is_empty()).then(|| parts.join("\n"));
    }
    let record = value.as_object()?;
    for key in TEXT_KEYS {
        let Some(value) = record.get(key) else {
            continue;
        };
        if let Some(text) = value.as_str().filter(|text| !text.is_empty()) {
            let stderr = record
                .get("stderr")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty());
            return Some(match stderr.filter(|_| key == "stdout") {
                Some(stderr) if text.ends_with('\n') => format!("{text}{stderr}"),
                Some(stderr) => format!("{text}\n{stderr}"),
                None => text.to_owned(),
            });
        }
        if let Some(text) = any_text(value).filter(|text| !text.is_empty()) {
            return Some(text);
        }
    }
    let result = object(record.get("Result")).or_else(|| object(record.get("result")))?;
    any_text(&Value::Object(result.clone()))
}

fn exit_code(output: Option<&Value>) -> Option<i64> {
    let record = object(output)?;
    ["exitCode", "exit_code", "code"].iter().find_map(|key| {
        let code = record.get(*key)?;
        #[expect(clippy::cast_possible_truncation, reason = "checked to be whole")]
        let whole = code
            .as_f64()
            .filter(|code| code.fract() == 0.0)
            .map(|code| code as i64);
        code.as_i64().or(whole)
    })
}

fn content(call: &ToolCall) -> &[Value] {
    call.data
        .get("content")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn diffs(call: &ToolCall) -> Vec<&Object> {
    let entries = content(call).iter().filter_map(Value::as_object);
    entries
        .filter(|entry| text(entry, "type") == Some("diff"))
        .collect()
}

fn file_changes(call: &ToolCall) -> Vec<Value> {
    let changes = diffs(call)
        .into_iter()
        .filter_map(|diff| diff.get("changes")?.as_array());
    changes
        .flatten()
        .filter_map(|change| {
            let mut kept = Object::new();
            kept.insert(
                "operation".to_owned(),
                json!(trimmed(change.get("operation"))?),
            );
            kept.insert("path".to_owned(), json!(trimmed(change.get("path"))?));
            for key in ["oldPath", "fileType", "mimeType"] {
                put(&mut kept, key, trimmed(change.get(key)));
            }
            Some(Value::Object(kept))
        })
        .collect()
}

fn patch_format(diff: &Object) -> Option<&str> {
    text(object(diff.get("patch"))?, "format")
}

fn unpreviewable(call: &ToolCall) -> bool {
    let entries = content(call).iter().filter_map(Value::as_object);
    entries
        .filter_map(patch_format)
        .any(|format| matches!(format, "omitted" | "snippet"))
}

fn quoted(prefix: &str, path: &str) -> String {
    talia_json::stringify(&json!(format!("{prefix}/{path}")))
}

const MAX_EDITS: usize = 1_000;

/// The patch of one diff, and its path when the patch has no Git header.
fn diff_patch(diff: &Object) -> Option<(String, Option<&str>)> {
    if let Some(patch) = object(diff.get("patch"))
        && let Some(body) = text(patch, "text")
    {
        let changes = diff.get("changes").and_then(Value::as_array);
        let change = changes
            .filter(|changes| changes.len() == 1)
            .and_then(|changes| changes[0].as_object());
        let body_start = trim_start(body);
        if let Some(change) = change
            && let Some(path) = text(change, "path")
            && text(patch, "format") == Some("git_patch")
            && body_start.starts_with("@@ ")
        {
            let old = quoted("a", text(change, "oldPath").unwrap_or(path));
            let new = quoted("b", path);
            let operation = text(change, "operation");
            let before = if operation == Some("add") {
                "/dev/null"
            } else {
                &old
            };
            let after = if operation == Some("delete") {
                "/dev/null"
            } else {
                &new
            };
            let whole = format!("diff --git {old} {new}\n--- {before}\n+++ {after}\n{body_start}");
            return Some((whole, None));
        }
        return Some((body.to_owned(), None));
    }
    let path = text(diff, "path")?;
    let new = text(diff, "newText")?;
    let old = text(diff, "oldText");
    let bounded = old.is_some_and(|old| !old.is_empty()) && !new.is_empty();
    let hunks = diff::hunks(
        old.unwrap_or(""),
        new,
        if bounded { MAX_EDITS } else { usize::MAX },
    )?;
    let before = if old.is_some() { path } else { "/dev/null" };
    let patch = format!("--- {before}\n+++ {path}\n{hunks}");
    if old.is_some() {
        return Some((patch, Some(path)));
    }
    let (a, b) = (quoted("a", path), quoted("b", path));
    Some((
        format!("diff --git {a} {b}\nnew file mode 100644\n{patch}"),
        None,
    ))
}

/// `acpToolCallDiffPatch`
#[must_use]
pub fn patch(call: &ToolCall) -> Option<String> {
    if unpreviewable(call) {
        return None;
    }
    let patches: Vec<_> = diffs(call).into_iter().filter_map(diff_patch).collect();
    let has_header = patches
        .iter()
        .any(|(text, _)| text.starts_with("diff --git ") || text.contains("\ndiff --git "));
    let texts: Vec<String> = patches
        .into_iter()
        .map(|(text, path)| match path.filter(|_| has_header) {
            Some(path) => format!(
                "diff --git {} {}\n{text}",
                quoted("a", path),
                quoted("b", path)
            ),
            None => text,
        })
        .collect();
    (!texts.is_empty()).then(|| texts.join("\n"))
}

/// The path of a call as it was sent, and whether it is only what was searched.
fn resolved_path(call: &ToolCall) -> Option<(&str, bool)> {
    let blank = |path: &&str| filled(path).is_some();
    let locations = call.data.get("locations").and_then(Value::as_array);
    let mut locations = locations.into_iter().flatten();
    if let Some(path) = locations.find_map(|location| location.get("path")?.as_str().filter(blank))
    {
        return Some((path, false));
    }
    let input = object(call.data.get("rawInput"))?;
    let of = |keys: &[&str]| keys.iter().find_map(|key| text(input, key).filter(blank));
    of(&["path", "filePath", "file_path", "url"])
        .map(|path| (path, false))
        .or_else(|| of(&["query", "pattern"]).map(|query| (trim(query), true)))
}

regex!(
    WEB_SEARCH_TITLE,
    r"(?i)^\s*(?:web search|search the web|(?:run(?:ning)?\s+)?(?:web_search|search_web)\s*$)"
);
regex!(
    WEB_SEARCH_NAME,
    r"(?i)^\s*(?:run(?:ning)?\s+)?(?:web_search|search_web)\s*$"
);
regex!(COLON_END, r":\s*$");
regex!(URL, r#"https?://[^\s<>"]+"#);

fn trim_citation(raw: &str) -> &str {
    let mut url = raw;
    loop {
        let shorter = url.trim_end_matches(['.', ',', ';', ':']);
        let pair = match shorter.chars().last() {
            Some(')') => Some(('(', ')')),
            Some(']') => Some(('[', ']')),
            _ => None,
        };
        match pair {
            Some((open, close))
                if shorter.matches(open).count() < shorter.matches(close).count() =>
            {
                url = &shorter[..shorter.len() - 1];
            }
            _ if shorter == url => return url,
            _ => url = shorter,
        }
    }
}

/// A search of the web that the agent reports as a plain search.
fn web_search(
    input: Option<&Object>,
    output: Option<&Value>,
    title: Option<&str>,
) -> Option<(Option<String>, Vec<String>)> {
    let of_input = |key: &str| trimmed(input.and_then(|input| input.get(key)));
    let variant = input
        .and_then(|input| text(input, "variant"))
        .map(to_lower_case);
    let named = matches!(
        variant.as_deref(),
        Some("xsearch" | "websearch" | "web_search" | "search_web" | "web-search")
    );
    let action = object(output).and_then(|output| object(output.get("action")));
    let searches = action.is_some_and(|action| text(action, "type") == Some("search"));
    if !named && !searches && !title.is_some_and(|title| WEB_SEARCH_TITLE.is_match(title)) {
        return None;
    }
    let args: Option<Value> = object(output)
        .and_then(|output| text(output, "input"))
        .and_then(|input| talia_json::from_str(input).ok());
    let args = object(args.as_ref());
    let listed: Vec<String> = args
        .into_iter()
        .flatten()
        .filter_map(|(key, value)| match value {
            Value::String(value) => Some(format!("{key}: {value}")),
            Value::Number(_) => Some(format!("{key}: {}", talia_json::stringify(value))),
            _ => None,
        })
        .collect();
    let listed = listed.join(", ");
    let query = trimmed(action.and_then(|action| action.get("query")))
        .or_else(|| trimmed(args.and_then(|args| args.get("query"))))
        .or_else(|| of_input("query"))
        .or_else(|| of_input("search_query"))
        .or_else(|| of_input("q"))
        .or_else(|| filled(&listed))
        .map(str::to_owned);
    let mut urls: Vec<String> = Vec::new();
    let mut add = |url: &str| {
        if !urls.iter().any(|known| known == url) {
            urls.push(url.to_owned());
        }
    };
    let sources = action.and_then(|action| action.get("sources")?.as_array());
    let sources: Vec<&str> = sources
        .into_iter()
        .flatten()
        .filter_map(|source| trimmed(source.get("url")))
        .collect();
    sources.iter().copied().for_each(&mut add);
    if sources.is_empty()
        && let Some(text) = output.and_then(any_text)
    {
        URL.find_iter(&text)
            .for_each(|url| add(trim_citation(url.as_str())));
    }
    Some((query, urls))
}

/// A picture the clients can load (`viewedImagePreviewPath`).
fn viewed_image(path: Option<&str>) -> Option<&str> {
    regex!(REMOTE, r"(?i)^[a-z][a-z\d+.-]+://");
    let path = filled(path?)?;
    let lower = to_lower_case(path);
    let remote = REMOTE.is_match(path) && !lower.starts_with("file://");
    let image = [
        ".apng", ".avif", ".bmp", ".gif", ".heic", ".heif", ".ico", ".jfif", ".jpeg", ".jpg",
        ".png", ".svg", ".tif", ".tiff", ".webp",
    ];
    (path.len() <= 4096
        && !path.contains(['\r', '\n'])
        && !remote
        && image.iter().any(|end| lower.ends_with(end)))
    .then_some(path)
}

/// What the item of a call adds to the fields every item has.
/// `searched_file` says whether the path of a search is one file.
#[must_use]
pub fn fields(call: &ToolCall, status: &str, searched_file: impl Fn(&str) -> bool) -> Object {
    let mut item = Object::new();
    let mut set = |key: &str, value: Value| {
        item.insert(key.to_owned(), value);
    };
    let title = call.title.as_deref();
    let input = object(call.data.get("rawInput"));
    let output = present(&call.data, "rawOutput").or_else(|| present(&call.data, "content"));
    let own_title = text(&call.data, "title");
    let changes = file_changes(call);
    let resolved = resolved_path(call);
    let path = changes
        .first()
        .and_then(|change| change["path"].as_str())
        .or_else(|| resolved.map(|(path, _)| trim(path)));
    let diff_text = || patch(call).or_else(|| output.and_then(any_text));
    if !changes.is_empty() {
        set("type", json!("file_change"));
        set("fileName", changes[0]["path"].clone());
        set("changes", Value::Array(changes));
        if let Some(diff) = diff_text() {
            set("diffStr", json!(diff));
        }
        return item;
    }
    let variant = input
        .and_then(|input| trimmed(input.get("variant")))
        .map(to_lower_case);
    let monitor = variant.as_deref() == Some("monitor");
    let bash_result = trimmed(object(output).and_then(|output| output.get("type")))
        .is_some_and(|kind| to_lower_case(kind) == "bash")
        && exit_code(output).is_some();
    let kind = call.kind.as_deref();
    match kind {
        Some("read") => {
            let label = path.map(|path| read_label(path, 0));
            set(
                "title",
                json!(label.as_deref().or(title).unwrap_or("Read file")),
            );
            set("type", json!("dynamic_tool"));
            set("toolName", json!("Read"));
            if let Some(image) = viewed_image(path) {
                set("viewedImagePath", json!(image));
            }
            let mut shown = input.cloned().unwrap_or_default();
            if let Some((path, _)) = resolved
                && !["path", "filePath", "file_path"]
                    .iter()
                    .any(|key| text(&shown, key) == Some(path))
            {
                shown.insert("path".to_owned(), json!(path));
            }
            set("input", Value::Object(shown));
            if let Some(output) = output {
                set("output", output.clone());
            }
        }
        Some("search") => {
            if let Some((query, urls)) = web_search(input, output, own_title.or(title)) {
                let label = own_title.and_then(filled).or(title).unwrap_or("Web search");
                let label = COLON_END.replace(label, "");
                let label = WEB_SEARCH_NAME.replace(&label, "Web search");
                set(
                    "title",
                    match &query {
                        Some(query) => json!(format!("{label}: {query}")),
                        None => json!(label),
                    },
                );
                set("type", json!("web_search"));
                if let Some(query) = query {
                    set("patterns", json!([query]));
                }
                if !urls.is_empty() {
                    let results: Vec<Value> = urls.iter().map(|url| json!({"url": url})).collect();
                    set("results", Value::Array(results));
                }
                return item;
            }
            let output = output.and_then(any_text);
            let is_query = resolved.is_some_and(|(_, query)| query);
            let mut searched = Object::new();
            put(&mut searched, "rawInput", input.cloned());
            put(&mut searched, "pattern", path);
            if let Some(label) = search_label(&searched).or(title.map(str::to_owned)) {
                set("title", json!(label));
            }
            set("type", json!("file_search"));
            let pattern = input.and_then(|input| {
                let keys = ["pattern", "query", "searchTerm", "regex", "grep", "needle"];
                keys.iter().find_map(|key| trimmed(input.get(*key)))
            });
            if let Some(pattern) = pattern.or(path) {
                set("pattern", json!(pattern));
            }
            if let Some(path) = path.filter(|_| !is_query || output.is_some()) {
                let found = output
                    .as_ref()
                    .and_then(|output| grep::results(output, path, searched_file(path)));
                set(
                    "results",
                    match (found, output) {
                        (Some(found), _) => Value::Array(found),
                        (None, Some(output)) => json!([{"fileName": path, "preview": output}]),
                        (None, None) => json!([{"fileName": path}]),
                    },
                );
            }
        }
        Some("edit" | "delete" | "move") => {
            let all = diffs(call);
            let diff = (all.len() == 1).then(|| all[0]);
            let named = || trimmed(diff.and_then(|diff| diff.get("path")));
            let file = path.or_else(named).or(title).unwrap_or("File change");
            let single = all.len() <= 1
                && matches!(&call.changed_paths, Some(ChangedPaths::Known(paths))
                    if paths.len() == 1 && trim(&paths[0]) == file);
            set("type", json!("file_change"));
            set("fileName", json!(file));
            let operation = match (kind, diff) {
                (Some("edit"), Some(diff)) => (trimmed(diff.get("path")) == Some(file)
                    && text(diff, "newText").is_some()
                    && present(diff, "patch").is_none())
                .then(|| {
                    if present(diff, "oldText").is_some() {
                        "edit"
                    } else {
                        "create"
                    }
                }),
                (Some("edit"), None) => None,
                (kind, _) => kind,
            };
            if let Some(operation) = operation.filter(|_| single) {
                set("operation", json!(operation));
            }
            // A piece of a file whose place is not known is shown without lines.
            let snippet = diff
                .filter(|diff| patch_format(diff) == Some("snippet"))
                .and_then(|diff| Some((text(diff, "oldText")?, text(diff, "newText")?)));
            if let Some((old, new)) = snippet {
                set("oldStr", json!(old));
                set("newStr", json!(new));
            } else if !unpreviewable(call)
                && let Some(diff) = diff_text()
            {
                set("diffStr", json!(diff));
            }
        }
        Some("fetch") => {
            set("title", json!(own_title));
            set("type", json!("web_search"));
            if let Some(path) = path {
                let snippet = present(&call.data, "content")
                    .and_then(any_text)
                    .or_else(|| output.and_then(any_text));
                let mut result = json!({"url": path});
                if let Some(snippet) = snippet {
                    result["snippet"] = json!(snippet);
                }
                set("patterns", json!([path]));
                set("results", json!([result]));
            }
        }
        _ if kind == Some("execute") || monitor || bash_result => {
            let of = |record: Option<&Object>| trimmed(record?.get("command")).map(str::to_owned);
            let command = call
                .command
                .clone()
                .or_else(|| of(input))
                .or_else(|| of(object(output)));
            set("type", json!("command_execution"));
            set("input", json!(command.unwrap_or_default()));
            let description = input.and_then(|input| text(input, "description"));
            if let Some(description) = description.filter(|text| filled(text).is_some()) {
                set("description", json!(description));
            }
            let printed = output.and_then(any_text).filter(|text| !text.is_empty());
            let printed = printed.or_else(|| call.data.get("content").and_then(any_text));
            if let Some(printed) = printed {
                set("output", json!(printed));
            }
            if let Some(code) =
                exit_code(output).filter(|_| matches!(status, "completed" | "failed"))
            {
                set("exitCode", json!(code));
            }
            if monitor && kind != Some("execute") {
                set("monitor", json!(true));
            }
        }
        _ => {
            set("type", json!("dynamic_tool"));
            set("toolName", json!(title.or(kind)));
            set(
                "input",
                call.data.get("rawInput").cloned().unwrap_or(json!({})),
            );
            if let Some(output) = output {
                set("output", output.clone());
            }
        }
    }
    item
}

/// What an MCP tool returned, without the envelope (`acpMcpToolCallOutput`).
pub(crate) fn mcp_output(output: &Value) -> Value {
    let Some(record) = output.as_object() else {
        return output.clone();
    };
    if !record.contains_key("result") && !record.contains_key("error") {
        return output.clone();
    }
    let result = object(record.get("result")).and_then(|result| {
        let structured =
            present(result, "structuredContent").filter(|structured| match structured {
                Value::Object(fields) => !fields.is_empty(),
                Value::Array(entries) => !entries.is_empty(),
                _ => true,
            });
        let content = result.get("content");
        let blocks = content.and_then(Value::as_array).into_iter().flatten();
        let has_image = blocks.into_iter().any(|block| block["type"] == "image");
        match (structured, content) {
            (Some(structured), Some(content)) if has_image => {
                Some(json!({"content": content, "structuredContent": structured}))
            }
            (Some(structured), _) => Some(structured.clone()),
            (None, content) => content.cloned(),
        }
    });
    let error = object(record.get("error")).and_then(|error| text(error, "message"));
    match (error, result) {
        (Some(error), Some(result)) => json!({"error": error, "result": result}),
        (Some(error), None) => json!({"error": error}),
        (None, Some(result)) => result,
        (None, None) => output.clone(),
    }
}

/// The same for a call of an MCP tool.
#[must_use]
pub fn mcp_fields(call: &ToolCall, identity: &McpIdentity) -> Object {
    let output = present(&call.data, "rawOutput").or_else(|| present(&call.data, "content"));
    let input = object(call.data.get("rawInput"));
    let input = identity
        .input
        .as_ref()
        .or_else(|| object(input?.get("arguments")))
        .or(input);
    let result = object(output).map(|output| object(output.get("result")).unwrap_or(output));
    let mut asked = Object::new();
    asked.insert("serverName".to_owned(), json!(identity.server));
    asked.insert("toolName".to_owned(), json!(identity.tool));
    let source = result.and_then(|result| object(result.get("_meta"))?.get("source"));
    put(&mut asked, "source", source.cloned());
    let mut item = Object::new();
    item.insert("title".to_owned(), Value::Null);
    item.extend(mcp::presentation(&asked));
    item.insert("type".to_owned(), json!("dynamic_tool"));
    item.insert(
        "toolName".to_owned(),
        json!(format!("{}.{}", identity.server, identity.tool)),
    );
    item.insert(
        "input".to_owned(),
        Value::Object(input.cloned().unwrap_or_default()),
    );
    put(&mut item, "output", output.map(mcp_output));
    item
}
