//! What a thread's settings allow an agent to do: `clientPolicy.ts`.

use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use crate::js::{Object, object, present, text};

/// The part of a thread's settings the client decides by.
#[derive(Debug, Clone, Default)]
pub struct Policy {
    pub runtime_mode: String,
    pub cwd: Option<String>,
    pub approval_policy: Option<Value>,
    pub sandbox_policy: Option<Value>,
    pub extra_roots: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disposition {
    Allow,
    Ask,
    Deny,
}

/// Every path a file change touches, as the agent sent it, or `Unknown` when
/// a part of the change could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangedPaths {
    Known(Vec<String>),
    Unknown,
}

impl Default for ChangedPaths {
    fn default() -> Self {
        Self::Known(Vec::new())
    }
}

/// A change that names more paths than this is treated as unknown.
const MAX_CHANGED_PATHS: usize = 256;

fn resolve(path: &str, cwd: Option<&str>) -> Option<String> {
    if path.trim().is_empty() {
        return None;
    }
    if path.starts_with('/') {
        return Some(path.to_owned());
    }
    let cwd = cwd.filter(|cwd| !cwd.trim().is_empty())?;
    let separator = if cwd.ends_with('/') { "" } else { "/" };
    Some(format!("{cwd}{separator}{path}"))
}

/// `NodePath.resolve` of an absolute path.
fn normalize(path: &Path) -> PathBuf {
    let mut result = PathBuf::from("/");
    for part in path.components() {
        match part {
            Component::ParentDir => {
                result.pop();
            }
            Component::Normal(name) => result.push(name),
            _ => {}
        }
    }
    result
}

/// `NodePath.dirname`, which does not look at `.` and `..`.
fn split_last(path: &str) -> Option<(&str, &str)> {
    let path = path.trim_end_matches('/');
    let (parent, name) = path.rsplit_once('/')?;
    let parent = parent.trim_end_matches('/');
    Some((if parent.is_empty() { "/" } else { parent }, name))
}

/// The real place of a path whose last parts may not exist yet. `None` when it
/// cannot be told, which counts as outside.
fn canonical(path: &str) -> Option<PathBuf> {
    let mut candidate = path;
    let mut missing: Vec<&str> = Vec::new();
    loop {
        match std::fs::canonicalize(candidate) {
            Ok(real) => {
                let mut whole = real;
                whole.extend(missing.iter().rev());
                return Some(normalize(&whole));
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => return None,
        }
        match std::fs::symlink_metadata(candidate) {
            // A link to nothing.
            Ok(_) => return None,
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => return None,
        }
        let (parent, name) = split_last(candidate)?;
        missing.push(name);
        candidate = parent;
    }
}

/// The path as given when it names the same file to the agent as it does here.
fn checkable(value: Option<&Value>) -> Option<&str> {
    let path = value?.as_str()?;
    if path.trim().is_empty() || path.contains('\0') {
        return None;
    }
    if path.starts_with('/') {
        return Some(path);
    }
    if path.starts_with('~') || path.contains('\\') || has_scheme(path) {
        return None;
    }
    Some(path)
}

/// `/^[A-Za-z][A-Za-z0-9+.-]*:/`
fn has_scheme(path: &str) -> bool {
    path.split_once(':').is_some_and(|(scheme, _)| {
        scheme.starts_with(|first: char| first.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '.' | '-'))
    })
}

/// Both sets together; unknown stays unknown.
#[must_use]
pub fn merge_changed_paths(
    left: Option<&ChangedPaths>,
    right: Option<&ChangedPaths>,
) -> ChangedPaths {
    let known = |paths: Option<&ChangedPaths>| match paths {
        Some(ChangedPaths::Unknown) => None,
        Some(ChangedPaths::Known(paths)) => Some(paths.clone()),
        None => Some(Vec::new()),
    };
    let (Some(mut merged), Some(right)) = (known(left), known(right)) else {
        return ChangedPaths::Unknown;
    };
    if merged.is_empty() || right.is_empty() {
        merged.extend(right);
        return ChangedPaths::Known(merged);
    }
    for path in right {
        if !merged.contains(&path) {
            merged.push(path);
        }
    }
    if merged.len() > MAX_CHANGED_PATHS {
        ChangedPaths::Unknown
    } else {
        ChangedPaths::Known(merged)
    }
}

/// The keys of a tool call's raw input that name a file it changes.
pub const RAW_INPUT_PATH_KEYS: [&str; 3] = ["path", "filePath", "file_path"];

/// Which files a tool call changes: its locations, its diffs and the path keys
/// of its raw input.
#[must_use]
pub fn changed_paths(call: &Object) -> ChangedPaths {
    let mut paths: Vec<String> = Vec::new();
    let mut complete = true;
    let mut require = |value: Option<&Value>| match checkable(value) {
        Some(path) => {
            if !paths.iter().any(|known| known == path) {
                paths.push(path.to_owned());
            }
            true
        }
        None => false,
    };
    match present(call, "locations") {
        Some(Value::Array(locations)) => {
            for location in locations {
                complete &= require(location.get("path"));
            }
        }
        Some(_) => complete = false,
        None => {}
    }
    match present(call, "content") {
        Some(Value::Array(content)) => {
            for entry in content {
                let kind = entry.get("type").and_then(Value::as_str);
                if matches!(kind, Some("content" | "terminal")) {
                    continue;
                }
                let Some(entry) = entry.as_object().filter(|_| kind == Some("diff")) else {
                    complete = false;
                    continue;
                };
                let Some(changes) = present(entry, "changes") else {
                    complete &= require(entry.get("path"));
                    continue;
                };
                let Some(changes) = changes.as_array() else {
                    complete = false;
                    continue;
                };
                if let Some(path) = present(entry, "path") {
                    complete &= require(Some(path));
                }
                for change in changes {
                    match change.get("operation").and_then(Value::as_str) {
                        Some("move") => {
                            complete &= require(change.get("oldPath"));
                            complete &= require(change.get("path"));
                        }
                        // A copy only reads its source.
                        Some("add" | "delete" | "modify" | "copy") => {
                            complete &= require(change.get("path"));
                        }
                        _ => complete = false,
                    }
                }
            }
        }
        Some(_) => complete = false,
        None => {}
    }
    if let Some(input) = object(call.get("rawInput")) {
        for key in RAW_INPUT_PATH_KEYS {
            if let Some(path) = present(input, key) {
                complete &= require(Some(path));
            }
        }
    }
    if complete && paths.len() <= MAX_CHANGED_PATHS {
        ChangedPaths::Known(paths)
    } else {
        ChangedPaths::Unknown
    }
}

impl Policy {
    fn requires_approval(&self) -> bool {
        match &self.approval_policy {
            None => self.runtime_mode == "approval-required",
            Some(policy) => policy != "never",
        }
    }

    fn sandbox(&self) -> Option<&str> {
        text(object(self.sandbox_policy.as_ref())?, "type")
    }

    /// Whether the change names a path, and only paths inside the folders the
    /// thread may write to.
    fn stays_in_workspace(&self, writable: Option<&Value>, changed: &ChangedPaths) -> bool {
        let ChangedPaths::Known(changed) = changed else {
            return false;
        };
        if changed.is_empty() {
            return false;
        }
        let here = std::env::current_dir().unwrap_or_default();
        let cwd = self
            .cwd
            .as_deref()
            .and_then(|cwd| resolve(cwd, here.to_str()));
        let writable = writable.and_then(Value::as_array).into_iter().flatten();
        let others = writable
            .filter_map(Value::as_str)
            .chain(self.extra_roots.iter().map(String::as_str))
            .filter_map(|root| resolve(root, cwd.as_deref()));
        let roots: Vec<PathBuf> = cwd
            .clone()
            .into_iter()
            .chain(others)
            .filter_map(|root| canonical(&root))
            .collect();
        !roots.is_empty()
            && changed.iter().all(|path| {
                resolve(path, cwd.as_deref())
                    .and_then(|path| canonical(&path))
                    .is_some_and(|path| roots.iter().any(|root| path.starts_with(root)))
            })
    }

    /// `acpOperationDisposition`
    #[must_use]
    pub fn operation(&self, kind: Option<&str>, changed: &ChangedPaths) -> Disposition {
        let kind = kind.unwrap_or("other");
        let sandbox = self.sandbox();
        if matches!(kind, "read" | "search" | "think") {
            return match sandbox {
                None
                | Some("readOnly" | "workspaceWrite" | "dangerFullAccess" | "externalSandbox") => {
                    Disposition::Allow
                }
                Some(_) => Disposition::Deny,
            };
        }
        if self.requires_approval() {
            return Disposition::Ask;
        }
        let mutation = matches!(kind, "edit" | "delete" | "move");
        let writable =
            object(self.sandbox_policy.as_ref()).and_then(|sandbox| sandbox.get("writableRoots"));
        match sandbox {
            Some("workspaceWrite") if mutation && self.stays_in_workspace(writable, changed) => {
                Disposition::Allow
            }
            Some("dangerFullAccess" | "externalSandbox") => Disposition::Allow,
            Some(_) => Disposition::Deny,
            None if self.runtime_mode == "approval-required" => Disposition::Deny,
            None if self.runtime_mode == "auto-accept-edits" && self.approval_policy.is_none() => {
                if mutation && self.stays_in_workspace(None, changed) {
                    Disposition::Allow
                } else {
                    Disposition::Ask
                }
            }
            None => Disposition::Allow,
        }
    }

    /// What becomes of a `session/request_permission` (`acpPermissionDisposition`).
    #[must_use]
    pub fn permission(&self, request: &Object) -> Disposition {
        let empty = Object::new();
        let call = object(request.get("toolCall")).unwrap_or(&empty);
        let command = object(request.get("subject"))
            .is_some_and(|subject| text(subject, "type") == Some("command"));
        let kind = if command {
            Some("execute")
        } else {
            text(call, "kind")
        };
        self.operation(kind, &changed_paths(call))
    }
}
