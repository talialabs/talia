//! Files `agy` reads through its client (`AntigravityClientFiles.ts`).

use std::path::{Component, Path, PathBuf};

use serde_json::{Value, json};
use talia_acp::error::{AcpError, INTERNAL_ERROR, INVALID_PARAMS};
use talia_acp::js::{Object, text};

const MAX_BYTES: u64 = 8 * 1024 * 1024;
const NOT_FOUND: i64 = -32002;

fn normal(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            part => out.push(part),
        }
    }
    out
}

/// Follows every link, also above directories that do not exist, and then
/// checks that the file is in one of `roots`.
fn resolve(request: &str, cwd: Option<&str>, roots: &[PathBuf]) -> Option<PathBuf> {
    let path = Path::new(request);
    let path = if path.is_absolute() {
        path.to_owned()
    } else {
        Path::new(cwd?).join(path)
    };
    let path = normal(&path);
    let mut candidate = path.as_path();
    let mut missing = PathBuf::new();
    let real = loop {
        if let Ok(real) = candidate.canonicalize() {
            break if missing.as_os_str().is_empty() {
                real
            } else {
                real.join(&missing)
            };
        }
        // Only what is missing may be passed by, not a link to nowhere.
        if candidate.symlink_metadata().is_ok() {
            return None;
        }
        missing = if missing.as_os_str().is_empty() {
            PathBuf::from(candidate.file_name()?)
        } else {
            Path::new(candidate.file_name()?).join(&missing)
        };
        candidate = candidate.parent()?;
    };
    let within = |root: &PathBuf| real.starts_with(root.canonicalize().as_ref().unwrap_or(root));
    roots.iter().any(within).then_some(real)
}

/// Answers `fs/read_text_file`.
pub fn read(params: &Object, cwd: Option<&str>, roots: &[PathBuf]) -> Result<Value, AcpError> {
    let asked = text(params, "path").unwrap_or("");
    let invalid = |detail: String| AcpError::request(INVALID_PARAMS, detail);
    let path = resolve(asked, cwd, roots)
        .ok_or_else(|| invalid(format!("Path '{asked}' is outside the session workspace.")))?;
    let info = std::fs::metadata(&path)
        .map_err(|_| AcpError::request(NOT_FOUND, format!("File '{asked}' not found.")))?;
    if !info.is_file() || info.len() > MAX_BYTES {
        return Err(invalid(format!(
            "File '{asked}' is not a readable text file under {MAX_BYTES} bytes."
        )));
    }
    let bytes = std::fs::read(&path)
        .map_err(|_| AcpError::request(INTERNAL_ERROR, format!("Could not read '{asked}'.")))?;
    let content = String::from_utf8(bytes)
        .map_err(|_| invalid(format!("File '{asked}' is not a UTF-8 text file.")))?;
    // JavaScript's decoder drops the mark.
    let content = content.strip_prefix('\u{feff}').unwrap_or(&content);
    if content.contains('\0') {
        return Err(invalid(format!("File '{asked}' contains binary data.")));
    }
    let count = |key: &str| params.get(key).and_then(Value::as_u64);
    let count = |key: &str| count(key).map(|count| usize::try_from(count).unwrap_or(usize::MAX));
    let (line, limit) = (count("line"), count("limit"));
    if line.is_none() && limit.is_none() {
        return Ok(json!({"content": content}));
    }
    let start = line.unwrap_or(1).saturating_sub(1);
    let lines = content
        .split('\n')
        .skip(start)
        .take(limit.unwrap_or(usize::MAX));
    Ok(json!({"content": lines.collect::<Vec<_>>().join("\n")}))
}
