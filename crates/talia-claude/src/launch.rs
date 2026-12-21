//! The user's launch arguments, read as upstream reads them
//! (`packages/shared/src/cliArgs.ts` and `ClaudeSkills.ts:876-917`).

use std::path::{Component, Path, PathBuf};

use indexmap::IndexMap;
use serde_json::{Map, Value};

/// `--flag value` pairs; `None` is a flag without a value.
pub type Flags = IndexMap<String, Option<String>>;

/// The flag that takes the next word whatever it looks like.
const VALUE_FLAG: &str = "append-system-prompt";

/// Splits the text as upstream does, which is close to a shell but not one.
pub fn tokenize(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut quoted = false;
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if let Some(open) = quote {
            if c == open {
                quote = None;
                quoted = true;
            } else if c == '\\' && open == '"' {
                match chars.next_if(|next| matches!(next, '"' | '\\' | '$' | '`')) {
                    Some(next) => current.push(next),
                    None => current.push(c),
                }
            } else {
                current.push(c);
            }
            continue;
        }
        match c {
            '\'' | '"' => {
                quote = Some(c);
                quoted = true;
            }
            ' ' | '\t' | '\n' | '\r' | '\x0c' | '\x0b' => {
                if !current.is_empty() || quoted {
                    tokens.push(std::mem::take(&mut current));
                    quoted = false;
                }
            }
            '\\' => {
                let escapes = |next: &char| {
                    talia_prims::js::is_js_whitespace(*next) || matches!(next, '\'' | '"')
                };
                match chars.next_if(escapes) {
                    Some(next) => current.push(next),
                    None => current.push(c),
                }
            }
            _ => current.push(c),
        }
    }
    if !current.is_empty() || quoted {
        tokens.push(current);
    }
    tokens
}

/// The flags of the launch arguments, the last value of each. Words that belong
/// to no flag are dropped, as upstream drops them.
pub fn flags(launch_args: &str) -> Flags {
    let tokens = tokenize(launch_args);
    let mut flags = Flags::new();
    let mut at = 0;
    while let Some(token) = tokens.get(at) {
        at += 1;
        if token == "--" {
            break;
        }
        let Some(rest) = token.strip_prefix("--") else {
            continue;
        };
        if let Some((name, value)) = rest.split_once('=') {
            flags.insert(name.to_owned(), Some(value.to_owned()));
            continue;
        }
        let value = tokens
            .get(at)
            .filter(|next| rest == VALUE_FLAG || !next.starts_with("--"));
        at += usize::from(value.is_some());
        flags.insert(rest.to_owned(), value.cloned());
    }
    flags
}

/// Every `--add-dir`, which may repeat and take several words.
pub fn directories(launch_args: &str) -> Vec<String> {
    let mut directories = Vec::new();
    let mut collecting = false;
    for token in tokenize(launch_args) {
        if token == "--" {
            break;
        }
        if token == "--add-dir" {
            collecting = true;
        } else if let Some(directory) = token.strip_prefix("--add-dir=") {
            directories.push(directory.to_owned());
            collecting = false;
        } else if token.starts_with('-') {
            collecting = false;
        } else if collecting {
            directories.push(token);
        }
    }
    directories
}

/// Every `--plugin-dir`, which may repeat.
pub fn plugin_directories(launch_args: &str) -> Vec<String> {
    let tokens = tokenize(launch_args);
    let mut directories = Vec::new();
    let mut at = 0;
    while let Some(token) = tokens.get(at) {
        at += 1;
        if token == "--" {
            break;
        }
        if !token.starts_with("--") || token.contains('=') {
            if let Some(directory) = token.strip_prefix("--plugin-dir=") {
                directories.push(directory.to_owned());
            }
            continue;
        }
        let Some(next) = tokens.get(at) else { continue };
        if next.starts_with("--") && token.strip_prefix("--") != Some(VALUE_FLAG) {
            continue;
        }
        if token == "--plugin-dir" {
            directories.push(next.clone());
        }
        at += 1;
    }
    directories
}

/// A launch argument upstream refuses before it starts the CLI.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LaunchError {
    #[error(
        "Claude could not read the --settings launch argument{} as a JSON object. Fix it in the Claude launch arguments, then send the message again.",
        path.as_ref().map(|path| format!(" at {path}")).unwrap_or_default()
    )]
    Settings { path: Option<String> },
    #[error(
        "Claude could not read the --append-system-prompt-file launch argument at {path}. Fix the path in the Claude launch arguments, then send the message again."
    )]
    AppendFile { path: String },
    #[error(
        "The --append-system-prompt launch argument has no text. Add it after the flag in the Claude launch arguments, then send the message again."
    )]
    AppendWithoutText,
    #[error(
        "The --append-system-prompt-file launch argument has no file path. Add it after the flag in the Claude launch arguments, then send the message again."
    )]
    AppendWithoutFile,
}

/// The settings `--settings` names: inline JSON, or a file.
pub fn settings(
    launch_args: &str,
    cwd: Option<&str>,
    home: &Path,
) -> Result<Option<Map<String, Value>>, LaunchError> {
    let Some(value) = flags(launch_args).swap_remove("settings") else {
        return Ok(None);
    };
    let value = value.unwrap_or_default();
    let trimmed = talia_prims::js::trim(&value);
    if trimmed.is_empty() {
        return Err(LaunchError::Settings { path: None });
    }
    let object = |text: &str| match talia_json::parse_lenient(text) {
        Ok(Value::Object(object)) => Some(object),
        _ => None,
    };
    if trimmed.starts_with('{') {
        return object(trimmed)
            .map(Some)
            .ok_or(LaunchError::Settings { path: None });
    }
    let path = resolve(cwd, &expand_home(trimmed, home));
    read_text(&path)
        .and_then(|text| object(&text))
        .map(Some)
        .ok_or_else(|| LaunchError::Settings {
            path: Some(path.display().to_string()),
        })
}

/// The text of `--append-system-prompt-file`, and a check of both flags.
pub fn append_file(
    launch_args: &str,
    cwd: Option<&str>,
    home: &Path,
) -> Result<Option<String>, LaunchError> {
    let flags = flags(launch_args);
    if matches!(flags.get("append-system-prompt"), Some(None)) {
        return Err(LaunchError::AppendWithoutText);
    }
    let Some(file) = flags.get("append-system-prompt-file") else {
        return Ok(None);
    };
    let Some(file) = file.as_deref().filter(|file| !file.is_empty()) else {
        return Err(LaunchError::AppendWithoutFile);
    };
    let path = resolve(cwd, &expand_home(file, home));
    read_text(&path)
        .map(Some)
        .ok_or_else(|| LaunchError::AppendFile {
            path: path.display().to_string(),
        })
}

fn read_text(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// `expandHomePath`: only a leading `~`, alone or before a slash.
pub fn expand_home(path: &str, home: &Path) -> String {
    if path == "~" {
        return home.display().to_string();
    }
    match path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
        Some(rest) => normalize(&home.join(rest)).display().to_string(),
        None => path.to_owned(),
    }
}

/// Node's `path.resolve(cwd ?? ".", path)`.
pub fn resolve(cwd: Option<&str>, path: &str) -> PathBuf {
    let base = Path::new(cwd.unwrap_or(".")).join(path);
    let absolute = std::path::absolute(&base).unwrap_or(base);
    normalize(&absolute)
}

/// Removes `.` and `..` without looking at the disk.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}
