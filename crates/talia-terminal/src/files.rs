//! Where histories are kept, and how they are read and written there
//! (`historyPath` and `readHistory` in upstream's `Manager.ts`).

use std::fs::File;
use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest as _, Sha256};

use crate::pty::Utf8Decoder;
use crate::sequence;

const MAX_NAME_BYTES: usize = 143;
/// The terminal a thread has when nothing names one; its file has no id.
const DEFAULT_TERMINAL_ID: &str = "term-1";

fn encoded(id: &str) -> String {
    URL_SAFE_NO_PAD.encode(id)
}

fn hashed(id: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(id.as_bytes()))
}

fn encoded_thread_part(thread_id: &str) -> String {
    format!("terminal_{}", encoded(thread_id))
}

/// `.` is outside the base64url alphabet, so a hashed name never collides
/// with an encoded one.
fn hashed_thread_part(thread_id: &str) -> String {
    format!("terminal_sha256.{}", hashed(thread_id))
}

fn join(thread_part: &str, terminal_part: Option<String>) -> String {
    match terminal_part {
        None => format!("{thread_part}.log"),
        Some(terminal) => format!("{thread_part}_{terminal}.log"),
    }
}

/// The name upstream used before it encoded ids, unless it would be taken for
/// another thread's current one.
fn legacy_name(thread_id: &str) -> Option<String> {
    // One `_` per UTF-16 unit, as a JavaScript regular expression replaces.
    let safe: String = thread_id
        .chars()
        .flat_map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '.' | '_' | '-' => std::iter::repeat_n(c, 1),
            _ => std::iter::repeat_n('_', c.len_utf16()),
        })
        .collect();
    let taken = safe.to_ascii_lowercase().starts_with("terminal_");
    (!taken).then(|| format!("{safe}.log"))
}

/// The file a history is written to.
#[must_use]
pub fn name(thread_id: &str, terminal_id: &str) -> String {
    let terminal = Some(terminal_id).filter(|id| *id != DEFAULT_TERMINAL_ID);
    let name = join(&encoded_thread_part(thread_id), terminal.map(encoded));
    if name.len() <= MAX_NAME_BYTES {
        name
    } else {
        join(&hashed_thread_part(thread_id), terminal.map(hashed))
    }
}

/// Every name a history may be found under, the current one first.
#[must_use]
pub fn names(thread_id: &str, terminal_id: &str) -> Vec<String> {
    let terminal = Some(terminal_id).filter(|id| *id != DEFAULT_TERMINAL_ID);
    let mut names = vec![name(thread_id, terminal_id)];
    let long = join(&encoded_thread_part(thread_id), terminal.map(encoded));
    let legacy = legacy_name(thread_id).filter(|_| terminal.is_none());
    for other in [Some(long), legacy].into_iter().flatten() {
        if !names.contains(&other) {
            names.push(other);
        }
    }
    names
}

/// Whether a file of this name holds history of this thread.
#[must_use]
pub fn belongs_to(name: &str, thread_id: &str) -> bool {
    let parts = [
        encoded_thread_part(thread_id),
        hashed_thread_part(thread_id),
    ];
    legacy_name(thread_id).is_some_and(|legacy| name == legacy)
        || parts.iter().any(|part| {
            name.strip_prefix(part.as_str())
                .is_some_and(|rest| rest == ".log" || rest.starts_with('_'))
        })
}

/// The file, if it is there.
pub fn existing(folder: &Path, name: &str) -> io::Result<Option<PathBuf>> {
    let path = folder.join(name);
    // A name too long to ask for may still be there, on another file system.
    let there = if name.len() <= MAX_NAME_BYTES {
        path.try_exists()?
    } else {
        let entries = std::fs::read_dir(folder)?;
        entries
            .flatten()
            .any(|entry| entry.file_name() == std::ffi::OsStr::new(name))
    };
    Ok(there.then_some(path))
}

/// The last `limit` bytes of a history, without a character or control
/// sequence cut in half, and whether anything was left out.
pub fn read_tail(path: &Path, limit: usize) -> io::Result<(String, bool)> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let offset = size.saturating_sub(limit as u64);
    // Only the bytes before the tail say whether it starts inside a sequence.
    let mut decoder = Utf8Decoder::default();
    let mut state = sequence::GROUND;
    let mut skipped = (&file).take(offset);
    let mut chunk = vec![0; 64 * 1024];
    loop {
        let read = skipped.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        state = sequence::state_after(state, &decoder.decode(&chunk[..read]));
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = Vec::new();
    file.take(size - offset).read_to_end(&mut bytes)?;
    let start = if offset > 0 {
        let rest = bytes.iter().position(|byte| byte & 0xc0 != 0x80);
        rest.unwrap_or(bytes.len())
    } else {
        0
    };
    let mut head = decoder.decode(&bytes[..start]);
    head.push_str(&decoder.finish());
    state = sequence::state_after(state, &head);
    let history = String::from_utf8_lossy(&bytes[start..]);
    let from = sequence::sequence_end(state, &history);
    Ok((history[from..].to_owned(), offset > 0))
}

pub fn append(path: &Path, data: &str) -> io::Result<()> {
    let mut file = File::options().append(true).create(true).open(path)?;
    file.write_all(data.as_bytes())
}

/// Puts `data` in place of the file at `path` in one step, by way of
/// `temporary` beside it.
pub fn replace(path: &Path, temporary: &Path, data: &str) -> io::Result<()> {
    let written = std::fs::write(temporary, data).and_then(|()| std::fs::rename(temporary, path));
    if written.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    written
}
