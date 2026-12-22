//! What upstream does with a transcript when a thread goes back to an earlier
//! turn: `resolveCopiedCursor` and `undoRemovedAutoMemoryWrites` of
//! `ClaudeAdapter.ts`, `claudeCursorInTranscript` and `claudeCopyOf` of
//! `claudePreparedCompaction.ts`, and `claudeAutoMemoryRollback.ts`. The SDK has
//! no part in it.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::path::{Component, Path, PathBuf};

use indexmap::IndexMap;
use serde_json::Value;

/// `locateClaudeTranscript`: the newest of the copies.
fn locate(projects: &Path, session: &str) -> io::Result<Option<PathBuf>> {
    let mut newest = None;
    for entry in std::fs::read_dir(projects)? {
        let file = entry?.path().join(format!("{session}.jsonl"));
        let Ok(about) = std::fs::metadata(&file) else {
            continue;
        };
        if !about.is_file() {
            continue;
        }
        let changed = about.modified().ok();
        if newest.as_ref().is_none_or(|(before, _)| changed > *before) {
            newest = Some((changed, file));
        }
    }
    Ok(newest.map(|(_, file)| file))
}

/// Reads line by line: a transcript can have hundreds of megabytes.
fn each_line(file: &Path, mut take: impl FnMut(&str)) -> io::Result<()> {
    let mut reader = BufReader::new(File::open(file)?);
    let mut line = Vec::new();
    let mut first = true;
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim_end_matches(['\n', '\r']);
        take(if std::mem::take(&mut first) {
            text.strip_prefix('\u{feff}').unwrap_or(text)
        } else {
            text
        });
    }
}

/// An entry's id, and the session and entry a fork copied it from.
struct Copied {
    uuid: Option<String>,
    from: Option<(Option<String>, Option<String>)>,
}

/// `None` when a line cannot be read: then nothing is known for sure.
fn copies(file: &Path) -> io::Result<Option<Vec<Copied>>> {
    let mut found = Some(Vec::new());
    each_line(file, |line| {
        let Some(entries) = &mut found else { return };
        if line.trim().is_empty() {
            return;
        }
        match talia_json::parse(line) {
            Ok(entry @ (Value::Object(_) | Value::Array(_))) => {
                let text = |value: &Value| value.as_str().map(str::to_owned);
                let from = entry.get("forkedFrom").filter(|from| from.is_object());
                entries.push(Copied {
                    uuid: entry.get("uuid").and_then(text),
                    from: from.map(|from| {
                        let part = |key| from.get(key).and_then(text);
                        (part("sessionId"), part("messageUuid"))
                    }),
                });
            }
            _ => found = None,
        }
    })?;
    Ok(found)
}

/// `resolveCopiedCursor`: a fork gives entries new ids, so a cursor recorded
/// before it names the entry of the source.
pub(super) fn copied_cursor(
    projects: &Path,
    session: &str,
    cursor: &str,
    visited: &mut Vec<String>,
) -> Option<String> {
    if visited.iter().any(|seen| seen == session) {
        return None;
    }
    let file = locate(projects, session).ok()??;
    let entries = copies(&file).ok()??;
    let mut sources: Vec<&str> = Vec::new();
    let mut copy = None;
    for entry in &entries {
        if entry.uuid.as_deref() == Some(cursor) {
            return entry.uuid.clone();
        }
        let Some((source, message)) = &entry.from else {
            continue;
        };
        if let Some(source) = source
            && !sources.contains(&source.as_str())
        {
            sources.push(source);
        }
        if message.as_deref() == Some(cursor) && copy.is_none() {
            copy.clone_from(&entry.uuid);
        }
    }
    if copy.is_some() {
        return copy;
    }
    visited.push(session.to_owned());
    let copy = sources.into_iter().find_map(|source| {
        let before = copied_cursor(projects, source, cursor, visited)?;
        let wanted = (Some(source.to_owned()), Some(before));
        let copy = entries.iter().find(|it| it.from.as_ref() == Some(&wanted));
        copy?.uuid.clone()
    });
    visited.pop();
    copy
}

/// A write of a memory file by a turn that is taken back.
struct Write {
    file: String,
    /// `None` when it created the file.
    before: Option<String>,
    after: String,
}

/// How to undo the writes to one file (`ClaudeAutoMemoryRestore`).
struct Restore {
    /// What the newest removed write left; anything else means that another
    /// session wrote since.
    expected: String,
    /// `None` when the oldest removed write created the file.
    restore: Option<String>,
}

fn write_of(result: &Value) -> Option<Write> {
    let text = |key: &str| result.get(key).and_then(Value::as_str);
    let file = text("filePath")?.to_owned();
    let before = match result.get("originalFile")? {
        Value::Null => None,
        Value::String(before) => Some(before.clone()),
        _ => return None,
    };
    let after = match (text("content"), &before) {
        (Some(content), _) => content.to_owned(),
        (None, Some(before)) => {
            let (old, new) = (text("oldString")?, text("newString")?);
            if result.get("replaceAll") == Some(&Value::Bool(true)) {
                before.replace(old, new)
            } else {
                before.replacen(old, new, 1)
            }
        }
        (None, None) => return None,
    };
    Some(Write {
        file,
        before,
        after,
    })
}

/// Claude Code stamps `modified:` into a note's frontmatter on every write,
/// after the content that the transcript records.
fn without_stamp(content: &str) -> String {
    let end = content
        .starts_with("---\n")
        .then(|| content[3..].find("\n---"))
        .flatten();
    let Some(end) = end else {
        return content.to_owned();
    };
    let (front, rest) = content.split_at(3 + end);
    let lines = front.split('\n').map(|line| {
        let field = line.trim_start_matches([' ', '\t']);
        if field.starts_with("modified:") {
            ""
        } else {
            line
        }
    });
    lines.collect::<Vec<_>>().join("\n") + rest
}

/// `path.resolve`, without a look at the disk.
fn resolved(path: &str) -> PathBuf {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.into());
    let mut whole = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                whole.pop();
            }
            Component::CurDir => {}
            part => whole.push(part),
        }
    }
    whole
}

/// Whether it is in `<projects>/<project>/memory/`.
fn is_memory(projects: &Path, file: &str) -> bool {
    let file = resolved(file);
    let Ok(relative) = file.strip_prefix(projects) else {
        return false;
    };
    let mut parts = relative.components().skip(1);
    parts.next() == Some(Component::Normal("memory".as_ref())) && parts.next().is_some()
}

/// Walks the branch from `head`, or the last entry, back to `cursor`, or the
/// start, and collects the memory writes on it, newest first.
fn removed_writes(
    projects: &Path,
    transcript: &Path,
    head: Option<&str>,
    cursor: Option<&str>,
) -> io::Result<Vec<Write>> {
    struct Entry {
        parent: Option<String>,
        write: Option<Write>,
    }
    let mut entries: HashMap<String, Entry> = HashMap::new();
    let mut last = None;
    each_line(transcript, |line| {
        let Ok(entry) = talia_json::parse(line) else {
            return;
        };
        let text = |key: &str| entry.get(key).and_then(Value::as_str);
        let Some(uuid) = text("uuid") else { return };
        if entry.get("isSidechain") == Some(&Value::Bool(true)) {
            return;
        }
        let parent = text("parentUuid").or_else(|| text("logicalParentUuid"));
        let write = entry
            .get("toolUseResult")
            .filter(|result| {
                let file = result.get("filePath").and_then(Value::as_str);
                file.is_some_and(|file| is_memory(projects, file))
            })
            .and_then(write_of);
        let summary = Entry {
            parent: parent.map(str::to_owned),
            write,
        };
        entries.insert(uuid.to_owned(), summary);
        last = Some(uuid.to_owned());
    })?;
    let mut removed = Vec::new();
    let mut visited = HashSet::new();
    let mut at = head.map(str::to_owned).or(last);
    while let Some(uuid) = &at {
        if Some(uuid.as_str()) == cursor || !visited.insert(uuid.clone()) {
            break;
        }
        let Some(entry) = entries.remove(uuid) else {
            break;
        };
        removed.extend(entry.write);
        at = entry.parent;
    }
    // Without reaching the cursor, removed turns cannot be told from kept ones.
    if cursor.is_some() && at.as_deref() != cursor {
        return Ok(Vec::new());
    }
    Ok(removed)
}

fn restores(removed: Vec<Write>) -> IndexMap<String, Restore> {
    let mut restores: IndexMap<String, Restore> = IndexMap::new();
    // Another session wrote between two removed writes: only the later ones are
    // undone.
    let mut interleaved = HashSet::new();
    for write in removed {
        if interleaved.contains(&write.file) {
            continue;
        }
        match restores.get_mut(&write.file) {
            None => {
                let restore = Restore {
                    expected: write.after,
                    restore: write.before,
                };
                restores.insert(write.file, restore);
            }
            Some(newer) => {
                let same = newer
                    .restore
                    .as_ref()
                    .is_some_and(|content| without_stamp(content) == without_stamp(&write.after));
                if same {
                    newer.restore = write.before;
                } else {
                    interleaved.insert(write.file);
                }
            }
        }
    }
    restores
}

/// `undoRemovedAutoMemoryWrites`. Files that somebody changed since stay.
pub(super) fn undo_memory_writes(
    projects: &Path,
    session: &str,
    head: Option<&str>,
    cursor: Option<&str>,
) -> io::Result<()> {
    let Some(transcript) = locate(projects, session)? else {
        return Ok(());
    };
    let removed = removed_writes(projects, &transcript, head, cursor)?;
    for (file, restore) in restores(removed) {
        let Ok(current) = std::fs::read(&file) else {
            continue;
        };
        let current = String::from_utf8_lossy(&current);
        if without_stamp(&current) != without_stamp(&restore.expected) {
            continue;
        }
        match restore.restore {
            None => std::fs::remove_file(&file)?,
            Some(before) => {
                std::fs::write(&file, talia_json::utf16::to_well_formed(&before).as_bytes())?
            }
        }
    }
    Ok(())
}
