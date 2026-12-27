//! The transcript files a compaction in the background reads, rewrites and
//! deletes (`ClaudeAdapter.ts`, `readTranscript` to
//! `discardPreparedCompaction`). Everything that changes a file is here:
//! [`detach_tasks`], [`append`] and [`discard`].

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read as _, Write as _};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use sha2::{Digest as _, Sha256};

use super::transcript::{Lines, ReadOptions, Reader, Transcript, detach_task, hex, is_unused_copy};

const CHUNK: usize = 64 * 1024;

/// A native session id names a file here, so it must not lead anywhere else.
fn is_name(native: &str) -> bool {
    !native.is_empty() && native != "." && native != ".." && !native.contains(['/', '\\', '\0'])
}

/// The transcript of the session: the newest file of its name under any
/// project (`locateClaudeTranscript`).
pub(crate) fn locate(projects: &Path, native: &str) -> Option<PathBuf> {
    if !is_name(native) {
        return None;
    }
    let file = format!("{native}.jsonl");
    let mut newest: Option<(std::time::SystemTime, PathBuf)> = None;
    for project in fs::read_dir(projects).ok()?.flatten() {
        let candidate = project.path().join(&file);
        let Ok(found) = fs::metadata(&candidate) else {
            continue;
        };
        if !found.is_file() {
            continue;
        }
        let modified = found.modified().unwrap_or(std::time::UNIX_EPOCH);
        if newest.as_ref().is_none_or(|(known, _)| modified > *known) {
            newest = Some((modified, candidate));
        }
    }
    newest.map(|(_, path)| path)
}

/// Reads a file a piece at a time; a long session's is hundreds of megabytes.
fn chunks(path: &Path, mut take: impl FnMut(&[u8]) -> io::Result<()>) -> io::Result<()> {
    let mut reader = BufReader::with_capacity(CHUNK, File::open(path)?);
    let mut chunk = vec![0; CHUNK];
    loop {
        match reader.read(&mut chunk)? {
            0 => return Ok(()),
            read => take(&chunk[..read])?,
        }
    }
}

/// The session's transcript and where it is; `None` when there is none.
pub(crate) fn read(
    projects: &Path,
    native: &str,
    options: ReadOptions,
) -> io::Result<Option<(PathBuf, Transcript)>> {
    let Some(path) = locate(projects, native) else {
        return Ok(None);
    };
    let mut reader = Reader::new(options);
    chunks(&path, |chunk| {
        reader.push(chunk);
        Ok(())
    })?;
    Ok(Some((path, reader.end())))
}

pub(crate) fn digest(path: &Path) -> io::Result<String> {
    let mut hash = Sha256::new();
    chunks(path, |chunk| {
        hash.update(chunk);
        Ok(())
    })?;
    Ok(hex(&hash.finalize()))
}

/// Takes the parent's background tasks out of a copy, through a file beside it,
/// so that a failure leaves the copy as it was.
pub(crate) fn detach_tasks(copy: &Path, source_session: &str, unique: &str) -> io::Result<()> {
    let mut next = copy.as_os_str().to_owned();
    next.push(format!(".{unique}.tmp"));
    let next = PathBuf::from(next);
    let rewritten = rewrite(copy, &next, source_session).and_then(|changed| {
        if changed {
            fs::rename(&next, copy)?;
        }
        Ok(())
    });
    if let Err(error) = fs::remove_file(&next)
        && error.kind() != io::ErrorKind::NotFound
    {
        tracing::warn!(%error, "could not remove a rewritten copy");
    }
    rewritten
}

/// Writes `copy` to `next` without the tasks; whether any line changed.
fn rewrite(copy: &Path, next: &Path, source_session: &str) -> io::Result<bool> {
    let mode = fs::metadata(copy)?.permissions().mode();
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode & 0o777)
        .open(next)?;
    let mut changed = false;
    let mut failed = None;
    let mut output = Vec::new();
    let mut detach = |line: &[u8], output: &mut Vec<u8>| match detach_task(
        &String::from_utf8_lossy(line),
        source_session,
    ) {
        Ok(Some(detached)) => {
            changed = true;
            output.extend_from_slice(detached.as_bytes());
        }
        Ok(None) => output.extend_from_slice(line),
        Err(error) => failed = Some(io::Error::new(io::ErrorKind::InvalidData, error)),
    };
    let mut lines = Lines::default();
    chunks(copy, |chunk| {
        lines.push(chunk, |line| {
            detach(line, &mut output);
            output.push(b'\n');
        });
        file.write_all(&output)?;
        output.clear();
        Ok(())
    })?;
    detach(&lines.end(), &mut output);
    file.write_all(&output)?;
    match failed {
        Some(error) => Err(error),
        None => Ok(changed),
    }
}

/// Appends the source's later work to a copy.
pub(crate) fn append(copy: &Path, lines: &[String], ends_with_newline: bool) -> io::Result<()> {
    if lines.is_empty() {
        return Ok(());
    }
    let start = if ends_with_newline { "" } else { "\n" };
    let text = format!("{start}{}\n", lines.join("\n"));
    OpenOptions::new()
        .append(true)
        .open(copy)?
        .write_all(text.as_bytes())
}

/// Deletes a copy and its folder, only if `/compact` is all that was run on it:
/// anyone can have opened it from Claude meanwhile.
pub(crate) fn discard(projects: &Path, copy: &str, cut_point: &str) -> io::Result<()> {
    let Some((path, transcript)) = read(projects, copy, ReadOptions::default())? else {
        return Ok(());
    };
    if !is_unused_copy(transcript.entries.as_deref(), Some(cut_point)) {
        return Ok(());
    }
    fs::remove_file(&path)?;
    match fs::remove_dir_all(path.with_extension("")) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::json;

    use super::*;
    use crate::compaction::transcript::TITLE;

    fn line(value: serde_json::Value) -> String {
        format!("{value}\n")
    }

    fn unused_copy() -> String {
        line(json!({"type": "custom-title", "customTitle": TITLE}))
            + &line(json!({
                "type": "user", "uuid": "u1",
                "forkedFrom": {"sessionId": "src", "messageUuid": "s1"},
                "toolUseResult": {"backgroundTaskId": "b1", "stdout": ""},
            }))
            + &line(
                json!({"type": "queue-operation", "operation": "enqueue", "content": "/compact"}),
            )
    }

    fn project(home: &tempfile::TempDir, name: &str, copy: &str, text: &str) -> PathBuf {
        let folder = home.path().join(name);
        fs::create_dir_all(folder.join(copy).join("subagents")).unwrap();
        fs::write(folder.join(copy).join("subagents/a.jsonl"), "{}\n").unwrap();
        let file = folder.join(format!("{copy}.jsonl"));
        fs::write(&file, text).unwrap();
        file
    }

    #[test]
    fn only_a_copy_nobody_used_is_deleted_with_its_folder() {
        let home = tempfile::tempdir().unwrap();
        let used = unused_copy() + &line(json!({"type": "user", "message": {"content": "Mine"}}));
        let theirs = project(&home, "p", "used", &used);
        discard(home.path(), "used", "s1").unwrap();
        assert!(theirs.exists() && theirs.with_extension("").exists());

        let ours = project(&home, "p", "copy", &unused_copy());
        discard(home.path(), "copy", "s1").unwrap();
        assert!(!ours.exists() && !ours.with_extension("").exists());
        assert!(theirs.exists());
        // Gone already, and a name that would lead elsewhere, do nothing.
        discard(home.path(), "copy", "s1").unwrap();
        discard(&home.path().join("p"), "../p/used", "s1").unwrap();
        assert!(theirs.exists());
    }

    const NOTE: &str = "<task-notification>\n<task-id>b1</task-id>\n<note>This conversation is \
        a copy. This background work belongs to the original conversation.</note>\n\
        </task-notification>";

    fn note_row() -> serde_json::Value {
        json!({
            "type": "user", "uuid": "n1", "parentUuid": "a1", "isMeta": true,
            "message": {"role": "user", "content": NOTE}, "rowSource": "harness",
            "origin": {"kind": "task-notification"}, "queueTranscriptOnly": true,
        })
    }

    /// What the CLI writes to a copy that was cut at a tool result: it answers
    /// that, then its own note, and then `/compact` fails.
    #[test]
    fn a_copy_that_only_claude_wrote_to_is_deleted() {
        let home = tempfile::tempdir().unwrap();
        let enqueue = |text: &str| json!({"type": "queue-operation", "operation": "enqueue", "content": text});
        let stop = json!({
            "type": "assistant", "uuid": "a1", "parentUuid": "u1",
            "message": {
                "model": "<synthetic>", "stop_reason": "stop_sequence",
                "content": [{"type": "text", "text": "No response requested."}],
            },
        });
        let failed = json!({"type": "system", "subtype": "local_command", "uuid": "f1"});
        let command = json!({
            "type": "user", "uuid": "c1", "rowSource": "local",
            "message": {"content": "<command-name>/compact</command-name>"},
        });
        let mine = json!({"type": "user", "uuid": "m1", "message": {"content": "Mine"}});
        let worked = json!({
            "type": "assistant", "uuid": "w1", "parentUuid": "n1",
            "message": {"model": "claude", "content": [{"type": "text", "text": "Done"}]},
        });
        let all = vec![enqueue(NOTE), stop, note_row(), command, failed];
        let mut by_hand = note_row();
        by_hand["rowSource"] = json!("local");
        let cases = [
            (vec![enqueue(NOTE)], false),
            (all[..3].to_vec(), false),
            (all.clone(), false),
            ([all.clone(), vec![mine]].concat(), true),
            ([all.clone(), vec![worked]].concat(), true),
            ([all, vec![enqueue("Mine")]].concat(), true),
            (vec![by_hand], true),
        ];
        for (index, (rows, stays)) in cases.into_iter().enumerate() {
            let copy = format!("copy{index}");
            let rows: String = rows.into_iter().map(line).collect();
            let file = project(&home, "p", &copy, &(unused_copy() + &rows));
            discard(home.path(), &copy, "s1").unwrap();
            assert_eq!(file.exists(), stays, "{copy}");
            assert_eq!(file.with_extension("").exists(), stays, "{copy}");
        }
    }

    /// A copy cut at a tool result: the note stands between Claude's stop and the
    /// boundary, which names it as what came before.
    #[test]
    fn a_compacted_copy_with_a_note_can_be_adopted() {
        let unused = |before: &str| {
            let rows = [
                json!({
                    "type": "assistant", "uuid": "a1", "parentUuid": "u1",
                    "message": {
                        "model": "<synthetic>", "stop_reason": "stop_sequence",
                        "content": [{"type": "text", "text": "No response requested."}],
                    },
                }),
                note_row(),
                json!({
                    "type": "system", "subtype": "compact_boundary", "uuid": "b1",
                    "logicalParentUuid": before,
                }),
            ];
            let mut reader = Reader::new(ReadOptions::default());
            reader.push(unused_copy().as_bytes());
            for row in rows {
                reader.push(line(row).as_bytes());
            }
            is_unused_copy(reader.end().entries.as_deref(), None)
        };
        assert!(unused("n1"));
        assert!(!unused("a1") && !unused("elsewhere"));
    }

    #[test]
    fn a_shell_named_after_a_compaction_is_taken_out_of_a_copy() {
        let home = tempfile::tempdir().unwrap();
        let shell = |session: &str| {
            line(json!({
                "type": "attachment", "uuid": "t1",
                "forkedFrom": {"sessionId": session, "messageUuid": "s2"},
                "attachment": {
                    "type": "task_status", "taskId": "b1", "taskType": "local_bash",
                    "status": "running", "shell": {"command": "sleep 9", "kind": "bash"},
                },
            }))
        };
        let file = project(&home, "p", "copy", &(shell("src") + &shell("other")));
        let (_, read) = read(home.path(), "copy", ReadOptions::default())
            .unwrap()
            .unwrap();
        assert!(read.background_tasks);
        detach_tasks(&file, "src", "1").unwrap();
        let text = fs::read_to_string(&file).unwrap();
        let mut lines = text.lines();
        let ours = lines.next().unwrap();
        assert!(!ours.contains("\"shell\"") && ours.contains("\"taskId\":\"b1\""));
        assert_eq!(lines.next().unwrap(), shell("other").trim_end());
    }

    #[test]
    fn background_tasks_of_the_source_are_taken_out_of_a_copy() {
        let home = tempfile::tempdir().unwrap();
        let file = project(&home, "p", "copy", &unused_copy());
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        detach_tasks(&file, "src", "1").unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(!text.contains("backgroundTaskId") && text.contains("\"stdout\":\"\""));
        assert_eq!(text.lines().count(), 3);
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(fs::read_dir(home.path().join("p")).unwrap().count(), 2);

        // Another session's tasks stay, and so does the file.
        let before = fs::read_to_string(&file).unwrap();
        detach_tasks(&file, "other", "2").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), before);
    }

    #[test]
    fn the_newest_of_several_transcripts_is_the_sessions() {
        let home = tempfile::tempdir().unwrap();
        let old = project(&home, "a", "s", "{}\n");
        let new = project(&home, "b", "s", "{}\n{}\n");
        let past = std::time::UNIX_EPOCH + std::time::Duration::from_secs(10);
        File::options()
            .append(true)
            .open(&old)
            .unwrap()
            .set_modified(past)
            .unwrap();
        assert_eq!(locate(home.path(), "s"), Some(new.clone()));
        append(&new, &["{\"a\":1}".to_owned()], false).unwrap();
        assert_eq!(fs::read_to_string(&new).unwrap(), "{}\n{}\n\n{\"a\":1}\n");
        assert_eq!(digest(&new).unwrap().len(), 64);
    }
}
