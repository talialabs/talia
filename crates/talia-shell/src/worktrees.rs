//! Which threads work in a worktree (`workspace/TaskFolders.ts`,
//! `findWorktreeThreadIds`, and `isSameOrInsideProjectPath` of
//! `packages/shared/src/path.ts`).

use std::collections::HashMap;

use talia_prims::js;
use talia_store::rusqlite::Connection;

use crate::ReadError;

/// The threads, archived ones too, whose worktree is `asked` or inside it, as
/// written or once links are resolved. Looks at the disk.
pub(crate) fn thread_ids(conn: &Connection, asked: &str) -> Result<Vec<String>, ReadError> {
    let mut statement = conn.prepare_cached(
        "SELECT thread_id,
           CASE WHEN json_valid(payload_json) THEN json_extract(payload_json, '$.worktreePath') END
         FROM orchestration_v2_projection_threads
         WHERE deleted_at IS NULL
           AND CASE WHEN json_valid(payload_json)
             THEN json_extract(payload_json, '$.worktreePath') END IS NOT NULL",
    )?;
    let stored = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<talia_store::rusqlite::Result<Vec<(String, String)>>>()?;
    let asked_real = real_path(asked);
    let mut real_paths: HashMap<&str, String> = HashMap::new();
    let mut found = Vec::new();
    for (id, path) in &stored {
        let real = real_paths
            .entry(path)
            .or_insert_with(|| real_path(path))
            .as_str();
        if same_or_inside(asked, path) || same_or_inside(&asked_real, real) {
            found.push(id.clone());
        }
    }
    Ok(found)
}

fn is_separator(character: char) -> bool {
    matches!(character, '/' | '\\')
}

/// The path without links, or as it is when it does not exist. Upstream does
/// not touch a network path, which on Windows signs in to its host.
fn real_path(path: &str) -> String {
    if path.chars().take(2).filter(|c| is_separator(*c)).count() == 2 {
        return path.to_owned();
    }
    std::fs::canonicalize(path)
        .ok()
        .and_then(|real| real.into_os_string().into_string().ok())
        .unwrap_or_else(|| path.to_owned())
}

/// `C:`, alone or before a separator.
fn is_drive_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.first().is_some_and(u8::is_ascii_alphabetic)
        && bytes.get(1) == Some(&b':')
        && matches!(bytes.get(2), None | Some(b'/' | b'\\'))
}

fn is_windows_path(path: &str) -> bool {
    path.starts_with("\\\\") || is_drive_path(path)
}

fn without_trailing_separators(path: &str) -> String {
    let drive = is_drive_path(path);
    let root = matches!(path, "/" | "\\") || (drive && path.len() <= 3);
    if root {
        return path.to_owned();
    }
    let trimmed = match path.starts_with('/') {
        true => path.trim_end_matches('/'),
        false => path.trim_end_matches(is_separator),
    };
    match trimmed.len() {
        0 => path.to_owned(),
        2 if is_drive_path(trimmed) => format!("{trimmed}\\"),
        _ => trimmed.to_owned(),
    }
}

/// `normalizeProjectPathForComparison`.
fn comparable(path: &str) -> String {
    let path = without_trailing_separators(js::trim(path));
    match is_windows_path(&path) {
        true => path.replace('/', "\\").to_lowercase(),
        false => path,
    }
}

fn same_or_inside(root: &str, target: &str) -> bool {
    let (root, target) = (comparable(root), comparable(target));
    let separator = if is_windows_path(&root) { '\\' } else { '/' };
    match target.strip_prefix(&root) {
        Some(rest) => rest.is_empty() || root.ends_with(separator) || rest.starts_with(separator),
        None => false,
    }
}
