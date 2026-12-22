//! How a tool call is named in the timeline: `toolActivity.ts`.

use serde_json::{Map, Value};
use talia_prims::js::{to_lower_case, trim};

use crate::js::{Object, filled, object, regex, spread, trimmed};

regex!(
    EXIT_CODE,
    r"(?is)^(.*?)(?:\s*<exited with exit code \d+>)\s*$"
);
regex!(IN_BACKTICKS, r"`([^`]+)`");
regex!(STATE_WORD, r"(?i)\s+(?:complete|completed|started)\s*$");
regex!(SPACES, r"\s+");
regex!(NAME_SEPARATORS, r"[_\s-]");

const PATH_KEYS: [&str; 8] = [
    "path",
    "filePath",
    "file_path",
    "relativePath",
    "filename",
    "fileName",
    "newPath",
    "oldPath",
];

/// A command given as text or as a list of words.
#[must_use]
pub fn command_text(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) => filled(text).map(str::to_owned),
        Value::Array(parts) => {
            let parts: Vec<&str> = parts
                .iter()
                .filter_map(|part| trimmed(Some(part)))
                .collect();
            (!parts.is_empty()).then(|| parts.join(" "))
        }
        _ => None,
    }
}

fn command_of(data: Option<&Object>, title: Option<&str>) -> Option<String> {
    let of = |record: Option<&Object>, key: &str| command_text(record?.get(key));
    let item = data.and_then(|data| object(data.get("item")));
    let raw = data.and_then(|data| object(data.get("rawInput")));
    of(item, "command")
        .or_else(|| of(object(item?.get("input")), "command"))
        .or_else(|| of(object(item?.get("result")), "command"))
        .or_else(|| of(data, "command"))
        .or_else(|| of(raw, "command"))
        .or_else(|| {
            let executable = trimmed(raw?.get("executable"))?;
            Some(match of(raw, "args") {
                Some(args) => format!("{executable} {args}"),
                None => executable.to_owned(),
            })
        })
        .or_else(|| {
            let found = IN_BACKTICKS.captures(title?)?;
            filled(&found[1]).map(str::to_owned)
        })
}

fn collect(value: &Value, paths: &mut Vec<String>, depth: usize) {
    if depth > 4 || paths.len() >= 8 {
        return;
    }
    match value {
        Value::Array(entries) => {
            for entry in entries {
                collect(entry, paths, depth + 1);
            }
        }
        Value::Object(record) => {
            for key in PATH_KEYS {
                if let Some(path) = record.get(key).and_then(Value::as_str)
                    && filled(path).is_some()
                    && paths.len() < 8
                    && !paths.iter().any(|known| known == path)
                {
                    paths.push(path.to_owned());
                }
            }
            for key in [
                "locations",
                "item",
                "input",
                "result",
                "rawInput",
                "data",
                "changes",
            ] {
                if let Some(nested) = record.get(key) {
                    collect(nested, paths, depth + 1);
                }
            }
        }
        _ => {}
    }
}

/// `collectToolFilePaths`
#[must_use]
pub fn file_paths(data: &Object) -> Vec<String> {
    let mut paths = Vec::new();
    collect(&Value::Object(data.clone()), &mut paths, 0);
    paths
}

/// Lays an update of a tool call over what was known (`mergeToolActivityData`):
/// `null` clears a field, and an empty `rawInput` keeps the previous one.
#[must_use]
pub fn merge_data(previous: Option<&Object>, next: &Object) -> Object {
    let mut merged = spread(previous, next);
    merged.retain(|_, value| !value.is_null());
    let Some(previous) = previous else {
        return merged;
    };
    if next.get("rawInput").is_some_and(Value::is_null) {
        return merged;
    }
    let filled = |record: Option<&Object>| record.filter(|record| !record.is_empty()).cloned();
    let input =
        filled(object(next.get("rawInput"))).or_else(|| filled(object(previous.get("rawInput"))));
    match input {
        Some(input) => {
            merged.insert("rawInput".to_owned(), Value::Object(input));
        }
        None => {
            merged.shift_remove("rawInput");
        }
    }
    merged
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Command,
    Read,
    FileChange,
    Search,
    Other,
}

fn name_token(value: Option<&Value>) -> Option<String> {
    let name = trimmed(value)?;
    if name.contains("__") || name.contains(['.', '/']) {
        return None;
    }
    Some(to_lower_case(&NAME_SEPARATORS.replace_all(name, "")))
}

/// `classifyToolActivity`
#[must_use]
pub fn classify(item_type: &str, data: &Object) -> Kind {
    match item_type {
        "command_execution" => return Kind::Command,
        "image_view" => return Kind::Read,
        "file_change" => return Kind::FileChange,
        "web_search" => return Kind::Search,
        _ => {}
    }
    let kind = trimmed(data.get("kind")).map(to_lower_case);
    let name = match trimmed(data.get("toolName")) {
        Some(_) => name_token(data.get("toolName")),
        None => name_token(object(data.get("item")).and_then(|item| item.get("tool"))),
    };
    match (kind.as_deref(), name.as_deref()) {
        (Some("execute"), _) => Kind::Command,
        (Some("edit" | "move" | "delete" | "write"), _) => Kind::FileChange,
        (Some("search"), _) | (_, Some("find" | "grep" | "glob" | "rg" | "ls")) => Kind::Search,
        (Some("read"), _) => Kind::Read,
        (_, Some("terminal" | "bash" | "shell")) => Kind::Command,
        (_, Some("read" | "readfile")) => Kind::Read,
        _ => Kind::Other,
    }
}

fn first<'a>(input: &'a Object, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| trimmed(input.get(*key)))
}

/// `formatSearchToolLabel`
#[must_use]
pub fn search_label(data: &Object) -> Option<String> {
    let candidates = [
        data.get("rawInput"),
        data.get("input"),
        object(data.get("item")).and_then(|item| item.get("input")),
    ];
    let input = candidates
        .into_iter()
        .filter_map(object)
        .find(|record| !record.is_empty())
        .unwrap_or(data);
    let query = first(
        input,
        &["pattern", "query", "searchTerm", "regex", "grep", "needle"],
    );
    let glob = first(
        input,
        &[
            "glob",
            "globPattern",
            "glob_pattern",
            "include",
            "filePattern",
            "file_pattern",
        ],
    );
    let target = first(
        input,
        &[
            "path",
            "target_directory",
            "targetDirectory",
            "directory",
            "cwd",
            "root",
        ],
    )
    .and_then(|path| {
        path.rsplit(['/', '\\'])
            .find(|part| !part.is_empty() && *part != ".")
    });
    Some(match (query, glob, target) {
        (Some(query), _, Some(target)) => format!("Searched {query} in {target}"),
        (_, Some(glob), Some(target)) => format!("Searched files {glob} in {target}"),
        (_, Some(glob), None) => format!("Searched files {glob}"),
        (Some(query), None, None) => format!("Searched {query}"),
        (None, None, Some(target)) => format!("Searched in {target}"),
        (None, None, None) => return None,
    })
}

/// `formatReadToolLabel`
#[must_use]
pub fn read_label(path: &str, extra: usize) -> String {
    let suffix = if extra > 0 {
        format!(" +{extra} more")
    } else {
        String::new()
    };
    match trim(path) {
        "" => format!("Read file{suffix}"),
        path => format!("Read {path}{suffix}"),
    }
}

fn equivalent(left: &str, right: &str) -> bool {
    let normal = |text: &str| {
        let text = SPACES.replace_all(trim(text), " ").into_owned();
        to_lower_case(trim(&STATE_WORD.replace(&text, "")))
    };
    filled(left).is_some() && filled(right).is_some() && normal(left) == normal(right)
}

/// `deriveToolActivityPresentation`: the summary, and the detail if there is one.
#[must_use]
pub fn presentation(
    item_type: &str,
    title: Option<&str>,
    detail: Option<&str>,
    data: &Map<String, Value>,
    fallback: &str,
) -> (String, Option<String>) {
    let title = title.and_then(filled);
    let path = || file_paths(data).into_iter().next();
    match classify(item_type, data) {
        Kind::Command => ("Ran command".to_owned(), command_of(Some(data), title)),
        Kind::Read => (
            path().map_or_else(|| "Read file".to_owned(), |path| read_label(&path, 0)),
            None,
        ),
        Kind::FileChange => ("Changed files".to_owned(), path()),
        Kind::Search => (
            search_label(data).unwrap_or_else(|| "Searched files".to_owned()),
            None,
        ),
        Kind::Other => {
            let detail = detail.and_then(filled).and_then(|detail| {
                let found = EXIT_CODE.captures(detail);
                filled(
                    found
                        .as_ref()
                        .map_or(detail, |found| found.get(1).map_or("", |m| m.as_str())),
                )
                .map(str::to_owned)
            });
            let fallback = filled(fallback).unwrap_or("Tool");
            let detail = detail.filter(|detail| {
                !title.is_some_and(|title| equivalent(detail, title))
                    && !equivalent(detail, fallback)
            });
            (title.unwrap_or(fallback).to_owned(), detail)
        }
    }
}
