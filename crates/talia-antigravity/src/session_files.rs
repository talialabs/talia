//! Whose workspace a native session of `agy` is
//! (`antigravitySessionBelongsToOtherWorkspace` of `AntigravitySessionFiles.ts`).
//! `agy` binds it at `session/new` and ignores the folder sent with
//! `session/resume`.

use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use talia_acp::regex;
use talia_prims::js::trim;

/// The longest record of a session's folders that is read.
const MAX_METADATA: i64 = 1024 * 1024;

regex!(
    UUID_V4,
    r"^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-4[0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}$"
);

/// Whether the folders recorded for `session` can be read and `cwd` is none of
/// them. Blocks.
#[must_use]
pub fn belongs_to_other_workspace(profile: &Path, session: &str, cwd: &str) -> bool {
    if !UUID_V4.is_match(session) {
        return false;
    }
    let conversations = profile.join("antigravity-acp/conversations");
    let sidecar = conversations.join(format!("{session}.meta"));
    if sidecar.exists() {
        // Releases before 1.5 wrote the folder beside the conversation.
        let text = std::fs::read_to_string(sidecar).ok();
        let meta = text.and_then(|text| serde_json::from_str::<Value>(&text).ok());
        return meta.is_some_and(|meta| meta["cwd"].as_str().is_some_and(|it| it != cwd));
    }
    let Some(folders) = recorded(profile, session) else {
        return false;
    };
    let wanted = key(Path::new(cwd));
    !folders.iter().any(|folder| key(folder) == wanted)
}

/// Removes what `agy` keeps of a `session` that was opened only to ask something
/// (`removeAntigravitySessionFiles`). Leaves one alone whose folder is not known
/// to be `cwd`. Blocks.
pub fn remove(profile: &Path, session: &str, cwd: &Path) {
    if !UUID_V4.is_match(session) {
        return;
    }
    let root = profile.join("antigravity-acp");
    let conversations = root.join("conversations");
    let sidecar = std::fs::read_to_string(conversations.join(format!("{session}.meta")));
    let is_ours = match sidecar {
        Ok(text) => serde_json::from_str::<Value>(&text)
            .is_ok_and(|meta| meta["cwd"].as_str().is_some_and(|it| Path::new(it) == cwd)),
        Err(_) => recorded(profile, session)
            .is_some_and(|folders| folders.iter().any(|folder| key(folder) == key(cwd))),
    };
    if !is_ours {
        return;
    }
    let ends = [".db", ".db-wal", ".db-shm", ".db-journal", ".meta"];
    let files = ends.map(|end| conversations.join(format!("{session}{end}")));
    let annotations = root.join("annotations").join(format!("{session}.pbtxt"));
    let mut removed: Vec<std::io::Result<()>> = files.iter().map(std::fs::remove_file).collect();
    removed.push(std::fs::remove_file(annotations));
    removed.push(std::fs::remove_dir_all(root.join("brain").join(session)));
    let failed = |result: &std::io::Result<()>| {
        let error = result.as_ref().err();
        error.is_some_and(|error| error.kind() != std::io::ErrorKind::NotFound)
    };
    if removed.iter().any(failed) {
        tracing::warn!("could not remove a temporary Antigravity session");
    }
}

/// A file below `root` that is reached through no link.
fn managed_file(root: &Path, parts: [&str; 3]) -> Option<PathBuf> {
    let mut path = root.to_owned();
    for (index, part) in parts.iter().enumerate() {
        path.push(part);
        let kind = std::fs::symlink_metadata(&path).ok()?;
        let wanted = if index + 1 == parts.len() {
            kind.is_file()
        } else {
            kind.is_dir()
        };
        if !wanted {
            return None;
        }
    }
    (std::fs::canonicalize(&path).ok()? == path).then_some(path)
}

/// The folders in the session's database, when it has any that can be read.
fn recorded(profile: &Path, session: &str) -> Option<Vec<PathBuf>> {
    let root = std::fs::canonicalize(profile).ok()?;
    let name = format!("{session}.db");
    let file = managed_file(&root, ["antigravity-acp", "conversations", &name])?;
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let database = Connection::open_with_flags(file, flags).ok()?;
    database.busy_timeout(Duration::from_millis(100)).ok()?;
    let query = "SELECT data FROM trajectory_metadata_blob WHERE length(data) <= ?1 LIMIT 2";
    let mut statement = database.prepare(query).ok()?;
    let rows = statement.query_map([MAX_METADATA], |row| row.get::<_, Vec<u8>>(0));
    let rows: Vec<Vec<u8>> = rows.ok()?.collect::<Result<_, _>>().ok()?;
    let [blob] = rows.as_slice() else { return None };
    let (id, addresses) = ownership(blob)?;
    if addresses.is_empty() || id.is_some_and(|id| id != session) {
        return None;
    }
    addresses.iter().map(|address| file_path(address)).collect()
}

/// The session id and the folder addresses of a `TrajectoryMetadata`.
fn ownership(blob: &[u8]) -> Option<(Option<String>, Vec<String>)> {
    let text = |bytes: &[u8]| {
        let text = std::str::from_utf8(bytes).ok()?;
        Some(trim(text).to_owned())
    };
    let (mut id, mut addresses) = (None, Vec::new());
    for (field, value) in proto_fields(blob)? {
        match field {
            6 if id.is_none() => id = Some(text(value)?).filter(|it| !it.is_empty()),
            1 => {
                for (nested, value) in proto_fields(value)? {
                    if nested == 1 {
                        addresses.push(text(value)?);
                    }
                }
            }
            7 => addresses.push(text(value)?),
            _ => {}
        }
    }
    addresses.retain(|it| !it.is_empty());
    Some((id, addresses))
}

/// The fields of a protobuf message that hold bytes (`protoFields`). `None`
/// when it is not one.
fn proto_fields(bytes: &[u8]) -> Option<Vec<(u64, &[u8])>> {
    let mut offset = 0_usize;
    let varint = |offset: &mut usize| {
        let mut value = 0_u64;
        for shift in (0..64).step_by(7) {
            let byte = *bytes.get(*offset)?;
            *offset += 1;
            value |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return Some(value);
            }
        }
        None
    };
    let mut fields = Vec::new();
    while offset < bytes.len() {
        let key = varint(&mut offset)?;
        match key % 8 {
            0 => {
                varint(&mut offset)?;
            }
            1 => offset += 8,
            5 => offset += 4,
            2 => {
                let length = usize::try_from(varint(&mut offset)?).ok()?;
                let end = offset.checked_add(length)?;
                fields.push((key / 8, bytes.get(offset..end)?));
                offset = end;
            }
            _ => return None,
        }
    }
    (offset == bytes.len()).then_some(fields)
}

/// `fileURLToPath`
fn file_path(address: &str) -> Option<PathBuf> {
    let url = url::Url::parse(address).ok()?;
    // An encoded slash would change the folder the address names.
    if url.scheme() != "file" || url.path().to_ascii_lowercase().contains("%2f") {
        return None;
    }
    url.to_file_path().ok()
}

/// The folder as it is, or as written when it is gone.
fn key(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| {
        let mut resolved = PathBuf::new();
        let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
        for part in absolute.components() {
            match part {
                Component::ParentDir => {
                    resolved.pop();
                }
                Component::CurDir => {}
                part => resolved.push(part),
            }
        }
        resolved
    })
}
