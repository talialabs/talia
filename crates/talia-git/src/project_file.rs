//! The two settings of `t3.json` that shape a new worktree. As upstream, one
//! invalid field anywhere makes the whole file count as absent.

use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde_json::{Map, Value};

use talia_prims::js::trim as js_trim;

const PATH_MAX_LENGTH: usize = 512;
const COMMAND_MAX_LENGTH: usize = 4096;
const MAX_SCRIPTS: usize = 50;
const ICONS: [&str; 6] = ["play", "test", "lint", "configure", "build", "debug"];

/// `worktreeSubmodules`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SubmoduleMode {
    #[default]
    Recursive,
    TopLevel,
    None,
}

impl SubmoduleMode {
    pub fn from_wire(name: &str) -> Option<Self> {
        match name {
            "recursive" => Some(Self::Recursive),
            "top-level" => Some(Self::TopLevel),
            "none" => Some(Self::None),
            _ => Option::None,
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ProjectFile {
    /// `defaultThreadEnvMode` is `worktree`.
    pub starts_in_worktree: bool,
    pub submodules: Option<SubmoduleMode>,
    pub sparse_patterns_path: Option<String>,
    pub icon_path: Option<String>,
    pub repositories: ProjectRepositories,
}

/// What `t3.json` says about a project of several repositories.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectRepositories {
    /// Repositories inside the project folder to leave out, relative to it.
    pub ignored: Vec<String>,
    /// `worktreeLayout.create` and `.remove`.
    pub create: Option<String>,
    pub remove: Option<String>,
}

/// Whether a valid `t3.json` has new threads start in a worktree.
pub fn project_starts_in_worktree(contents: &str) -> bool {
    parse_project_file(contents).is_some_and(|file| file.starts_in_worktree)
}

/// `None` when the file is not valid.
pub fn project_repositories(contents: &str) -> Option<ProjectRepositories> {
    Some(parse_project_file(contents)?.repositories)
}

/// The `worktreeSubmodules` of a `t3.json`, when the whole file is valid.
pub fn project_submodules(contents: &str) -> Option<SubmoduleMode> {
    parse_project_file(contents)?.submodules
}

/// The `iconPath` of a `t3.json`, when the whole file is valid.
pub fn project_icon_path(contents: &str) -> Option<String> {
    parse_project_file(contents)?.icon_path
}

fn pattern(source: &str) -> Regex {
    #[allow(clippy::unwrap_used, reason = "the patterns are constants")]
    Regex::new(source).unwrap()
}

/// A string literal (kept), or a comment.
static COMMENTS: LazyLock<Regex> =
    LazyLock::new(|| pattern(r#"("(?:[^"\\]|\\.)*")|//[^\r\n]*|/\*[\s\S]*?\*/"#));

/// A string literal or a comma right after an opener (kept), or a trailing
/// comma.
static COMMAS: LazyLock<Regex> = LazyLock::new(|| {
    let space = "[\t\n\u{b}\u{c}\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]*";
    pattern(&format!(
        r#"("(?:[^"\\]|\\.)*")|([\[{{]{space},)|,({space}[}}\]])"#
    ))
});

/// JSON with comments and trailing commas.
fn parse_lenient(text: &str) -> Option<Value> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let text = COMMENTS.replace_all(text, |found: &Captures<'_>| {
        found
            .get(1)
            .map_or(" ", |literal| literal.as_str())
            .to_owned()
    });
    let text = COMMAS.replace_all(&text, |found: &Captures<'_>| {
        found
            .get(1)
            .or_else(|| found.get(2))
            .or_else(|| found.get(3))
            .map_or("", |kept| kept.as_str())
            .to_owned()
    });
    serde_json::from_str(&text).ok()
}

/// A trimmed, non-empty string no longer than `max` before trimming.
fn text(value: &Value, max: Option<usize>) -> Option<&str> {
    let raw = value.as_str()?;
    if max.is_some_and(|max| raw.encode_utf16().count() > max) {
        return None;
    }
    Some(js_trim(raw)).filter(|t| !t.is_empty())
}

/// Whether a key is absent or holds what `valid` accepts.
fn optional(object: &Map<String, Value>, key: &str, valid: impl Fn(&Value) -> bool) -> bool {
    object.get(key).is_none_or(valid)
}

fn valid_script(value: &Value) -> bool {
    let Some(script) = value.as_object() else {
        return false;
    };
    let required = |key: &str| script.get(key).is_some_and(|v| text(v, None).is_some());
    required("name")
        && required("command")
        && optional(script, "icon", |v| {
            v.as_str().is_some_and(|i| ICONS.contains(&i))
        })
        && [
            "runOnWorktreeCreate",
            "runOnSettle",
            "stopOnSettle",
            "async",
            "autoOpenPreview",
        ]
        .iter()
        .all(|key| optional(script, key, Value::is_boolean))
        && optional(script, "previewUrl", |v| text(v, None).is_some())
}

fn valid_layout(value: &Value) -> bool {
    let command = |v: &Value| text(v, Some(COMMAND_MAX_LENGTH)).is_some();
    value.as_object().is_some_and(|layout| {
        layout.get("create").is_some_and(command) && optional(layout, "remove", command)
    })
}

pub(crate) fn parse_project_file(contents: &str) -> Option<ProjectFile> {
    let value = parse_lenient(contents)?;
    let file = value.as_object()?;
    let path = |v: &Value| text(v, Some(PATH_MAX_LENGTH)).is_some();
    let valid = optional(file, "$schema", Value::is_string)
        && optional(file, "iconPath", path)
        && optional(file, "defaultThreadEnvMode", |v| {
            matches!(v.as_str(), Some("local" | "worktree"))
        })
        && optional(file, "worktreeSubmodules", |v| {
            v.as_str().and_then(SubmoduleMode::from_wire).is_some()
        })
        && optional(file, "ignoreRepositories", |v| {
            v.as_array()
                .is_some_and(|all| all.iter().all(Value::is_string))
        })
        && optional(file, "worktreeLayout", valid_layout)
        && optional(file, "worktreeSparsePatternsPath", path)
        && optional(file, "scripts", |v| {
            v.as_array()
                .is_some_and(|all| all.len() <= MAX_SCRIPTS && all.iter().all(valid_script))
        });
    if !valid {
        return None;
    }
    let command = |name: &str| {
        let layout = file.get("worktreeLayout")?;
        text(layout.get(name)?, Some(COMMAND_MAX_LENGTH)).map(str::to_owned)
    };
    let ignored = file.get("ignoreRepositories").and_then(Value::as_array);
    Some(ProjectFile {
        starts_in_worktree: file.get("defaultThreadEnvMode").and_then(Value::as_str)
            == Some("worktree"),
        repositories: ProjectRepositories {
            ignored: ignored
                .into_iter()
                .flatten()
                .filter_map(|entry| entry.as_str().map(str::to_owned))
                .collect(),
            create: command("create"),
            remove: command("remove"),
        },
        icon_path: file
            .get("iconPath")
            .and_then(|v| text(v, Some(PATH_MAX_LENGTH)))
            .map(str::to_owned),
        submodules: file
            .get("worktreeSubmodules")
            .and_then(Value::as_str)
            .and_then(SubmoduleMode::from_wire),
        sparse_patterns_path: file
            .get("worktreeSparsePatternsPath")
            .and_then(|v| text(v, Some(PATH_MAX_LENGTH)))
            .map(str::to_owned),
    })
}
