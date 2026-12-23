//! Upstream's own look at a transcript before it resumes a thread
//! (`ClaudeAdapter.ts`, `claudeTranscriptState`), which does not use the SDK.

use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde_json::Value;
use talia_prims::js;

use crate::options::Env;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranscriptState {
    /// Some copy holds a user or assistant line.
    Conversation,
    /// There are copies, none with a message.
    Empty,
    /// There is no copy.
    Missing,
    /// A copy could not be read, and no other holds a message.
    Unreadable,
}

/// `claudeProjectsDir`: unlike the SDK, it trims the variable.
pub(super) fn projects_dir(env: &Env, home: &Path, cwd: &Path) -> PathBuf {
    let configured = env
        .get(std::ffi::OsStr::new("CLAUDE_CONFIG_DIR"))
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_default();
    let configured = js::trim(&configured);
    let config = if configured.is_empty() {
        home.join(".claude")
    } else {
        cwd.join(configured)
    };
    config.join("projects")
}

fn is_conversation_line(line: &[u8]) -> bool {
    talia_json::parse(&String::from_utf8_lossy(line)).is_ok_and(|entry| {
        matches!(
            entry.get("type").and_then(Value::as_str),
            Some("user" | "assistant")
        )
    })
}

/// Reads until the first conversation line.
fn holds_conversation(file: &Path) -> io::Result<bool> {
    let mut reader = BufReader::new(File::open(file)?);
    let mut line = Vec::new();
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            return Ok(false);
        }
        if is_conversation_line(&line) {
            return Ok(true);
        }
    }
}

/// `locateClaudeTranscript`: of the copies of a session, the one written last.
pub(super) fn newest(projects: &Path, file: &str) -> Option<PathBuf> {
    let copies = std::fs::read_dir(projects).ok()?.filter_map(|entry| {
        let path = entry.ok()?.path().join(file);
        let found = std::fs::metadata(&path)
            .ok()
            .filter(std::fs::Metadata::is_file)?;
        Some((found.modified().ok(), path))
    });
    copies
        .max_by_key(|(written, _)| *written)
        .map(|(_, path)| path)
}

pub(super) fn state(projects: &Path, file: &str) -> io::Result<TranscriptState> {
    let entries = match std::fs::read_dir(projects) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(TranscriptState::Missing);
        }
        Err(error) => return Err(error),
    };
    let mut found = false;
    let mut unreadable = false;
    for entry in entries {
        let entry = entry?;
        if entry
            .file_type()
            .is_ok_and(|kind| !kind.is_dir() && !kind.is_symlink())
        {
            continue;
        }
        let transcript = entry.path().join(file);
        if !transcript.exists() {
            continue;
        }
        match holds_conversation(&transcript) {
            Ok(true) => return Ok(TranscriptState::Conversation),
            Ok(false) => found = true,
            Err(_) => unreadable = true,
        }
    }
    Ok(if unreadable {
        TranscriptState::Unreadable
    } else if found {
        TranscriptState::Empty
    } else {
        TranscriptState::Missing
    })
}
