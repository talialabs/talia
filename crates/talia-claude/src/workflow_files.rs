//! The files a workflow leaves in Claude's own folder, its script and what its
//! agents said, read only from inside that folder
//! (`orchestration-v2/workflowFileRead.ts`), and
//! `orchestration.getWorkflowScript`.

use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use talia_app::{RpcError, RpcRequest};
use talia_claude_events::{TranscriptCursor, TranscriptRead};

/// The head of a script a client is shown.
const SCRIPT_CAP: u64 = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reason {
    InvalidPath,
    RootUnavailable,
    NotFound,
    OutsideRoot,
    WrongExtension,
    NotRegularFile,
    ChangedDuringRead,
    ReadFailed,
}

impl Reason {
    fn name(self) -> &'static str {
        match self {
            Self::InvalidPath => "invalid-path",
            Self::RootUnavailable => "root-unavailable",
            Self::NotFound => "not-found",
            Self::OutsideRoot => "outside-root",
            Self::WrongExtension => "wrong-extension",
            Self::NotRegularFile => "not-regular-file",
            Self::ChangedDuringRead => "changed-during-read",
            Self::ReadFailed => "read-failed",
        }
    }

    fn message(self) -> &'static str {
        match self {
            Self::InvalidPath => {
                "Workflow files must be absolute paths with the expected extension."
            }
            Self::RootUnavailable => "Workflow file root unavailable.",
            Self::NotFound => "Workflow file not found.",
            Self::OutsideRoot => "Path is outside the workflow files root.",
            Self::WrongExtension => "Resolved file has the wrong extension.",
            Self::NotRegularFile => "Workflow file is not a regular file.",
            Self::ChangedDuringRead => "Workflow file changed between resolution and open.",
            Self::ReadFailed => "Workflow file read failed.",
        }
    }
}

#[derive(Debug)]
pub(crate) struct Refused {
    pub reason: Reason,
    /// Where it was asked for, or where that leads once known.
    pub path: String,
    /// Node's words for the file system call that failed.
    pub failure: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Head {
    pub path: String,
    pub contents: String,
    pub truncated: bool,
}

/// Node's message for a failed file system call.
fn node_message(error: &io::Error, call: &str, path: &str) -> String {
    use rustix::io::Errno;
    let (code, words) = match Errno::from_io_error(error) {
        Some(Errno::NOENT) => ("ENOENT", "no such file or directory"),
        Some(Errno::NOTDIR) => ("ENOTDIR", "not a directory"),
        Some(Errno::ACCESS) => ("EACCES", "permission denied"),
        Some(Errno::PERM) => ("EPERM", "operation not permitted"),
        Some(Errno::LOOP) => ("ELOOP", "too many symbolic links encountered"),
        Some(Errno::NAMETOOLONG) => ("ENAMETOOLONG", "name too long"),
        Some(Errno::IO) => ("EIO", "i/o error"),
        Some(Errno::NXIO) => ("ENXIO", "no such device or address"),
        _ => ("UNKNOWN", "unknown error"),
    };
    format!("{code}: {words}, {call} '{path}'")
}

/// Claude's folder of transcripts and workflow files: under its configuration
/// directory, else `~/.claude`.
pub(crate) fn root(home: &Path, config_dir: Option<&str>) -> PathBuf {
    let config = config_dir.map(str::trim).filter(|dir| !dir.is_empty());
    config
        .map_or_else(|| home.join(".claude"), PathBuf::from)
        .join("projects")
}

/// Without the last character where the cap cut it in two.
fn whole_characters(bytes: &[u8]) -> &[u8] {
    for back in 1..=bytes.len().min(3) {
        let tail = &bytes[bytes.len() - back..];
        let cut = std::str::from_utf8(tail)
            .is_err_and(|error| error.valid_up_to() == 0 && error.error_len().is_none());
        if cut {
            return &bytes[..bytes.len() - back];
        }
    }
    bytes
}

/// A file that passed every check, open for reading.
struct Contained {
    file: std::fs::File,
    found: std::fs::Metadata,
    /// Where it really is.
    name: String,
}

impl Contained {
    fn failed(&self, call: &'static str) -> impl FnOnce(io::Error) -> Refused {
        read_failed(self.name.clone(), call)
    }
}

fn read_failed(name: String, call: &'static str) -> impl FnOnce(io::Error) -> Refused {
    move |error| Refused {
        reason: Reason::ReadFailed,
        failure: Some(node_message(&error, call, &name)),
        path: name,
    }
}

/// Opens a file under `root` whose name ends in `extension`, both as asked
/// for and as it really is. Every read of Claude's folder goes through this.
fn open(path: &str, extension: &str, root: &Path) -> Result<Contained, Refused> {
    let refused = |reason, path: &str, failure| Refused {
        reason,
        path: path.to_owned(),
        failure,
    };
    let asked = Path::new(path);
    let named = |path: &Path| path.extension().is_some_and(|found| found == extension);
    if !asked.is_absolute() || !named(asked) {
        return Err(refused(Reason::InvalidPath, path, None));
    }
    let root_name = root.to_string_lossy();
    let root = std::fs::canonicalize(root).map_err(|error| {
        let message = node_message(&error, "realpath", &root_name);
        refused(Reason::RootUnavailable, path, Some(message))
    })?;
    // The file itself: a folder inside may still hold a link that leaves.
    let resolved = std::fs::canonicalize(asked).map_err(|error| {
        let message = node_message(&error, "realpath", path);
        refused(Reason::NotFound, path, Some(message))
    })?;
    let name = resolved.to_string_lossy().into_owned();
    if !resolved.starts_with(&root) {
        return Err(refused(Reason::OutsideRoot, &name, None));
    }
    if !named(&resolved) {
        return Err(refused(Reason::WrongExtension, &name, None));
    }
    let failed = |call: &'static str| read_failed(name.clone(), call);
    // Not to wait on a pipe somebody put there.
    let nonblocking = rustix::fs::OFlags::NONBLOCK.bits();
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(i32::try_from(nonblocking).unwrap_or_default())
        .open(&resolved)
        .map_err(failed("open"))?;
    let open = file.metadata().map_err(failed("fstat"))?;
    if !open.is_file() {
        return Err(refused(Reason::NotRegularFile, &name, None));
    }
    // A file swapped for another after it was resolved.
    let found = std::fs::symlink_metadata(&resolved).map_err(failed("lstat"))?;
    if open.ino() != found.ino() || open.dev() != found.dev() {
        return Err(refused(Reason::ChangedDuringRead, &name, None));
    }
    Ok(Contained {
        file,
        found: open,
        name,
    })
}

/// The first `cap` bytes of such a file.
pub(crate) fn read_head(
    path: &str,
    extension: &str,
    cap: u64,
    root: &Path,
) -> Result<Head, Refused> {
    let mut contained = open(path, extension, root)?;
    let length = contained.found.len();
    let truncated = length > cap;
    let mut bytes = Vec::new();
    (&mut contained.file)
        .take(length.min(cap))
        .read_to_end(&mut bytes)
        .map_err(contained.failed("read"))?;
    let shown = if truncated {
        whole_characters(&bytes)
    } else {
        &bytes
    };
    Ok(Head {
        contents: String::from_utf8_lossy(shown).into_owned(),
        path: contained.name,
        truncated,
    })
}

/// The most of the file beside a subagent's transcript that is read.
const SIDECAR_CAP: u64 = 64 * 1024;

/// The call that the file beside `agent-<agent>.jsonl` in `folder` names.
pub(crate) fn read_agent_launch_call(folder: &str, agent: &str, root: &Path) -> Option<String> {
    if !is_name(agent) {
        return None;
    }
    let path = Path::new(folder).join(format!("agent-{agent}.meta.json"));
    let head = read_head(&path.to_string_lossy(), "json", SIDECAR_CAP, root).ok()?;
    let meta: serde_json::Value = serde_json::from_str(&head.contents).ok()?;
    Some(meta.get("toolUseId")?.as_str()?.to_owned())
}

/// The most of an agent's transcript read at once.
const TRANSCRIPT_CAP: u64 = 512 * 1024;

/// Ids and nothing that leads elsewhere.
fn is_name(name: &str) -> bool {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-';
    !name.is_empty() && name.len() <= 128 && name.bytes().all(plain)
}

/// The folder under one of the projects that holds the transcript of `agent`
/// of the session (`findSubagentTranscriptDir`). Claude picks the project
/// folder's name itself. Only names are looked at here; the file is read with
/// the checks of [`read_agent_transcript`].
pub(crate) fn find_subagent_transcripts(
    root: &Path,
    session: &str,
    agent: &str,
) -> Option<PathBuf> {
    if !is_name(session) || !is_name(agent) {
        return None;
    }
    let file = format!("agent-{agent}.jsonl");
    std::fs::read_dir(root).ok()?.find_map(|project| {
        let folder = project.ok()?.path().join(session).join("subagents");
        folder.join(&file).exists().then_some(folder)
    })
}

/// The whole lines an agent's transcript gained after `from`
/// (`workflowAgentTranscript.ts`): the file `agent-<agent>.jsonl` in `folder`.
/// One that was replaced or shortened is read again from the start.
pub(crate) fn read_agent_transcript(
    folder: &str,
    agent: &str,
    from: TranscriptCursor,
    root: &Path,
) -> Result<TranscriptRead, Refused> {
    if !is_name(agent) {
        return Err(Refused {
            reason: Reason::InvalidPath,
            path: agent.to_owned(),
            failure: None,
        });
    }
    let path = Path::new(folder).join(format!("agent-{agent}.jsonl"));
    let mut contained = open(&path.to_string_lossy(), "jsonl", root)?;
    let length = contained.found.len();
    let file = (contained.found.dev(), contained.found.ino());
    let same = from.file == Some(file) && from.offset <= length;
    let start = if same { from.offset } else { 0 };
    let mut bytes = Vec::new();
    contained
        .file
        .seek(SeekFrom::Start(start))
        .map_err(contained.failed("read"))?;
    (&mut contained.file)
        .take((length - start).min(TRANSCRIPT_CAP))
        .read_to_end(&mut bytes)
        .map_err(contained.failed("read"))?;
    // A half written line waits; one longer than the cap is passed over, so
    // that the reading goes on.
    let lines = bytes
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |at| at + 1);
    let full = bytes.len() as u64 == TRANSCRIPT_CAP;
    let used = if lines == 0 && full {
        bytes.len()
    } else {
        lines
    };
    Ok(TranscriptRead {
        contents: String::from_utf8_lossy(&bytes[..lines]).into_owned(),
        start,
        cursor: TranscriptCursor {
            offset: start + used as u64,
            file: Some(file),
        },
        truncated: length - start > TRANSCRIPT_CAP,
    })
}

/// `orchestration.getWorkflowScript`. Only the server's own Claude folder, so
/// that of another account is outside it, as upstream.
pub(crate) async fn script(home: PathBuf, request: RpcRequest) -> Result<Value, RpcError> {
    let asked = request.payload.get("scriptPath").and_then(Value::as_str);
    let Some(asked) = asked.map(str::trim).filter(|path| !path.is_empty()) else {
        return Err(RpcError::Die("scriptPath is missing".to_owned()));
    };
    let asked = asked.to_owned();
    let read = tokio::task::spawn_blocking(move || {
        read_head(&asked, "js", SCRIPT_CAP, &root(&home, None))
    });
    match read
        .await
        .map_err(|error| RpcError::Die(error.to_string()))?
    {
        Ok(head) => Ok(json!({
            "scriptPath": head.path,
            "contents": head.contents,
            "truncated": head.truncated,
        })),
        Err(refused) => Err(RpcError::Fail(script_error(&refused))),
    }
}

fn script_error(refused: &Refused) -> Value {
    let reason = match refused.reason {
        Reason::WrongExtension => "not-js",
        other => other.name(),
    };
    let mut cause = json!({
        "name": "OrchestrationWorkflowFileError",
        "message": refused.reason.message(),
    });
    if let Some(failure) = &refused.failure {
        cause["cause"] = json!({"name": "Error", "message": failure});
    }
    json!({
        "_tag": "OrchestrationGetWorkflowScriptError",
        "reason": reason,
        "scriptPath": refused.path,
        "cause": cause,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::*;

    fn read(folder: &Path, agent: &str, from: TranscriptCursor, root: &Path) -> (String, u64) {
        let read = read_agent_transcript(&folder.to_string_lossy(), agent, from, root).unwrap();
        (read.contents, read.cursor.offset)
    }

    fn refused(folder: &Path, agent: &str, root: &Path) -> Reason {
        let folder = folder.to_string_lossy();
        let from = TranscriptCursor::default();
        read_agent_transcript(&folder, agent, from, root)
            .unwrap_err()
            .reason
    }

    #[test]
    fn a_transcript_is_followed_line_by_line() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("projects");
        let run = root.join("p/run");
        fs::create_dir_all(&run).unwrap();
        let file = run.join("agent-a1.jsonl");
        fs::write(&file, "one\ntwo").unwrap();
        let first = read_agent_transcript(
            &run.to_string_lossy(),
            "a1",
            TranscriptCursor::default(),
            &root,
        )
        .unwrap();
        assert_eq!((first.contents.as_str(), first.start), ("one\n", 0));
        fs::write(&file, "one\ntwo\n").unwrap();
        assert_eq!(
            read(&run, "a1", first.cursor, &root),
            ("two\n".to_owned(), 8)
        );

        // Another file of the same name is read from its start.
        fs::write(run.join("new"), "three\nfour\nfive\n").unwrap();
        fs::rename(run.join("new"), &file).unwrap();
        let again = read(&run, "a1", first.cursor, &root);
        assert_eq!(again, ("three\nfour\nfive\n".to_owned(), 16));
    }

    #[test]
    fn a_line_longer_than_the_cap_is_passed() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("projects");
        fs::create_dir_all(&root).unwrap();
        let long = "x".repeat(TRANSCRIPT_CAP as usize);
        fs::write(root.join("agent-a1.jsonl"), format!("{long}\nlast\n")).unwrap();
        let from = TranscriptCursor::default();
        let read_one = read_agent_transcript(&root.to_string_lossy(), "a1", from, &root).unwrap();
        assert_eq!(read_one.contents, "");
        assert!(read_one.truncated);
        let rest = read(&root, "a1", read_one.cursor, &root);
        assert_eq!(rest, ("\nlast\n".to_owned(), TRANSCRIPT_CAP + 6));
    }

    #[test]
    fn a_subagents_folder_is_found_among_the_projects() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("projects");
        let folder = root.join("-work/s1/subagents");
        fs::create_dir_all(&folder).unwrap();
        fs::create_dir_all(root.join("-other")).unwrap();
        fs::write(folder.join("agent-a1.jsonl"), "").unwrap();
        assert_eq!(find_subagent_transcripts(&root, "s1", "a1"), Some(folder));
        assert_eq!(find_subagent_transcripts(&root, "s1", "a2"), None);
        assert_eq!(find_subagent_transcripts(&root, "..", "a1"), None);
        assert_eq!(find_subagent_transcripts(&root, "s1", "../a1"), None);
    }

    #[test]
    fn the_launch_call_is_read_only_inside_claudes_folder() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("projects");
        fs::create_dir_all(&root).unwrap();
        let sidecar = r#"{"agentType":"Explore","toolUseId":"toolu_1"}"#;
        fs::write(root.join("agent-a1.meta.json"), sidecar).unwrap();
        fs::write(home.path().join("agent-a2.meta.json"), sidecar).unwrap();
        symlink(
            home.path().join("agent-a2.meta.json"),
            root.join("agent-a2.meta.json"),
        )
        .unwrap();
        let call = |agent: &str| read_agent_launch_call(&root.to_string_lossy(), agent, &root);
        assert_eq!(call("a1").as_deref(), Some("toolu_1"));
        assert_eq!(call("a2"), None);
        assert_eq!(call("../projects/agent-a1"), None);
    }

    #[test]
    fn nothing_outside_claudes_folder_is_read() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("projects");
        let outside = home.path().join("elsewhere");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("agent-a1.jsonl"), "secret\n").unwrap();
        fs::write(outside.join("notes.txt"), "secret\n").unwrap();

        assert_eq!(refused(&outside, "a1", &root), Reason::OutsideRoot);
        symlink(outside.join("agent-a1.jsonl"), root.join("agent-a2.jsonl")).unwrap();
        assert_eq!(refused(&root, "a2", &root), Reason::OutsideRoot);
        symlink(&outside, root.join("link")).unwrap();
        assert_eq!(
            refused(&root.join("link"), "a1", &root),
            Reason::OutsideRoot
        );
        fs::write(root.join("notes.txt"), "other\n").unwrap();
        symlink(root.join("notes.txt"), root.join("agent-a3.jsonl")).unwrap();
        assert_eq!(refused(&root, "a3", &root), Reason::WrongExtension);
        fs::create_dir(root.join("agent-a4.jsonl")).unwrap();
        assert_eq!(refused(&root, "a4", &root), Reason::NotRegularFile);
        for name in ["", "../a1", "a1.jsonl", &"a".repeat(129)] {
            assert_eq!(refused(&root, name, &root), Reason::InvalidPath, "{name}");
        }
        assert_eq!(
            refused(Path::new("projects"), "a1", &root),
            Reason::InvalidPath
        );
    }
}
