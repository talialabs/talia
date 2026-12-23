//! Upstream's rotating file sink (`makeAsyncRotatingFileSink`,
//! `shared/logging.ts`). `.1` is the newest backup. A rotation first puts the
//! file aside, writes down which backups it is about to move, and then moves
//! them, so that one cut short is undone or finished later.
//!
//! Its calls block; `store.rs` makes them off the async threads.

use std::ffi::OsString;
use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, ErrorKind, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

const STAGED: &str = ".rotating";

/// Makes what is missing of `folder`, for the owner alone.
pub(crate) fn create_folder(folder: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(folder)
}

/// For writing, readable by the owner alone when it is made here.
fn private() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.create(true).mode(0o600);
    options
}

fn write_private(path: &Path, content: &[u8]) -> io::Result<()> {
    let mut file: File = private().write(true).truncate(true).open(path)?;
    file.write_all(content)
}

/// The file a leftover of a rotation belongs to (`rotationSidecarBase`).
pub(crate) fn sidecar_base(name: &str) -> Option<&str> {
    let at = name.rfind(STAGED)?;
    let rest = &name[at + STAGED.len()..];
    matches!(rest, "" | ".oldest" | ".json" | ".json.tmp").then(|| &name[..at])
}

fn with(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path.as_os_str());
    name.push(suffix);
    name.into()
}

fn exists(path: &Path) -> io::Result<bool> {
    path.try_exists()
}

/// `rm -f`, and `-r` for a directory when `recursive`.
fn remove(path: &Path, recursive: bool) -> io::Result<()> {
    let found = fs::symlink_metadata(path).and_then(|found| {
        if found.is_dir() && recursive {
            fs::remove_dir_all(path)
        } else {
            fs::remove_file(path)
        }
    });
    match found {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

pub(crate) struct Sink {
    path: PathBuf,
    max_bytes: u64,
    max_files: u32,
    size: u64,
    needs_recovery: bool,
}

impl Sink {
    /// The sink of the file at `path`, whose folder is made if it has gone.
    pub(crate) fn open(path: PathBuf, max_bytes: u64, max_files: u32) -> io::Result<Self> {
        create_folder(path.parent().unwrap_or(Path::new(".")))?;
        // One that was there with another mode. A link is left as it is.
        if fs::symlink_metadata(&path).is_ok_and(|found| found.is_file()) {
            fs::set_permissions(&path, Permissions::from_mode(0o600))?;
        }
        let mut sink = Self {
            path,
            max_bytes,
            max_files,
            size: 0,
            needs_recovery: false,
        };
        sink.needs_recovery = !sink.recover().unwrap_or(false);
        if !sink.needs_recovery {
            sink.prune_overflow()?;
        }
        sink.size = sink.current_size()?;
        Ok(sink)
    }

    pub(crate) fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        let written = self.append(bytes);
        if written.is_err()
            && let Ok(size) = self.current_size()
        {
            self.size = size;
        }
        written
    }

    fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        if self.needs_recovery {
            let recovered = self.recover()?;
            if recovered {
                self.prune_overflow()?;
            }
            self.size = self.current_size()?;
            self.needs_recovery = !recovered;
        }
        let length = bytes.len() as u64;
        if !self.needs_recovery && self.size > 0 && self.size + length > self.max_bytes {
            let rotated = self.rotate().inspect_err(|_| self.needs_recovery = true)?;
            self.needs_recovery = !rotated;
            self.size = 0;
        }
        let mut file = private().append(true).open(&self.path)?;
        file.write_all(bytes)?;
        self.size += length;
        Ok(())
    }

    fn current_size(&self) -> io::Result<u64> {
        match fs::metadata(&self.path) {
            Ok(found) => Ok(found.len()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(0),
            Err(error) => Err(error),
        }
    }

    fn backup(&self, index: u32) -> PathBuf {
        with(&self.path, &format!(".{index}"))
    }

    /// Where the backup `index` goes: the oldest is parked until the rotation
    /// is done.
    fn target(&self, index: u32, oldest: u32) -> PathBuf {
        if index == oldest {
            with(&self.path, ".rotating.oldest")
        } else {
            self.backup(index + 1)
        }
    }

    /// Ends what a rotation left behind. `false` when the parked backup cannot
    /// be cleared yet.
    fn settle(&self) -> io::Result<bool> {
        let journal = with(&self.path, ".rotating.json");
        if !exists(&journal)? {
            return Ok(true);
        }
        if !exists(&with(&self.path, STAGED))? {
            // The rotation went through.
            let parked = with(&self.path, ".rotating.oldest");
            let cleared = remove(&parked, false).and_then(|()| remove(&journal, false));
            return Ok(cleared.is_ok());
        }
        let plan: Value = serde_json::from_slice(&fs::read(&journal)?)?;
        let invalid = || io::Error::from(ErrorKind::InvalidData);
        let index = |value: &Value| value.as_u64().and_then(|it| u32::try_from(it).ok());
        let oldest = index(&plan["oldest"]).ok_or_else(invalid)?;
        let backups = plan["backups"].as_array().ok_or_else(invalid)?;
        // Undone in reverse. A source that is there was never moved.
        for backup in backups.iter().rev() {
            let backup = index(backup).ok_or_else(invalid)?;
            let moved = self.target(backup, oldest);
            if !exists(&self.backup(backup))? && exists(&moved)? {
                fs::rename(moved, self.backup(backup))?;
            }
        }
        remove(&journal, false)?;
        Ok(true)
    }

    /// Moves the backups up and the file that was put aside to `.1`.
    fn publish(&self) -> io::Result<bool> {
        let mut backups = Vec::new();
        for index in (1..=self.max_files).rev() {
            let source = self.backup(index);
            if !exists(&source)? {
                continue;
            }
            if index == self.max_files && fs::symlink_metadata(&source)?.is_dir() {
                // Not a backup, and it would block the parked slot.
                remove(&source, true)?;
                continue;
            }
            backups.push(index);
        }
        let journal = with(&self.path, ".rotating.json");
        let draft = with(&journal, ".tmp");
        let plan = json!({ "oldest": self.max_files, "backups": backups });
        write_private(&draft, talia_json::stringify(&plan).as_bytes())?;
        fs::rename(draft, journal)?;
        for index in backups {
            fs::rename(self.backup(index), self.target(index, self.max_files))?;
        }
        fs::rename(with(&self.path, STAGED), self.backup(1))?;
        self.settle()
    }

    fn restore_active(&self) -> io::Result<()> {
        let staged = with(&self.path, STAGED);
        if exists(&staged)? && !exists(&self.path)? {
            fs::rename(staged, &self.path)?;
        }
        Ok(())
    }

    fn draft(&self) -> PathBuf {
        with(&self.path, ".rotating.json.tmp")
    }

    fn recover(&self) -> io::Result<bool> {
        if !self.settle()? {
            return Ok(false);
        }
        if !exists(&with(&self.path, STAGED))? {
            return Ok(true);
        }
        remove(&self.draft(), false)?;
        if exists(&self.path)? {
            return self.publish();
        }
        self.restore_active()?;
        Ok(true)
    }

    fn rotate(&self) -> io::Result<bool> {
        if !exists(&self.path)? {
            return Ok(true);
        }
        // A rename that is refused leaves the backups as they were.
        fs::rename(&self.path, with(&self.path, STAGED))?;
        self.publish().inspect_err(|_| {
            // Put back what can be.
            let _ = self
                .settle()
                .and_then(|_| remove(&self.draft(), false))
                .and_then(|()| self.restore_active());
        })
    }

    /// Removes backups with a number above the limit.
    fn prune_overflow(&self) -> io::Result<()> {
        let folder = self.path.parent().unwrap_or(Path::new("."));
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        let start = format!("{name}.");
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let found = entry.file_name();
            let Some(suffix) = found.to_str().and_then(|it| it.strip_prefix(&start)) else {
                continue;
            };
            let number = suffix.parse::<u32>().ok();
            if number.is_some_and(|it| it > self.max_files && it.to_string() == suffix) {
                remove(&entry.path(), false)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    /// Upstream's sink over what a rotation cut short left, and what it did
    /// (`tests/oracle/logs.mjs`).
    #[test]
    fn rotation_and_recovery_are_upstreams() {
        let recorded: Value =
            serde_json::from_str(include_str!("../tests/upstream/logs.json")).unwrap();
        let cases = recorded["sinks"].as_array().unwrap();
        assert!(!cases.is_empty());
        for case in cases {
            let folder = tempfile::tempdir().unwrap();
            for (name, content) in case["before"].as_object().unwrap() {
                fs::write(folder.path().join(name), content.as_str().unwrap()).unwrap();
            }
            let mut sink = Sink::open(folder.path().join("s.log"), 10, 3).unwrap();
            let mut failed = false;
            for chunk in case["writes"].as_array().unwrap() {
                failed |= sink.write(chunk.as_str().unwrap().as_bytes()).is_err();
            }
            let after: BTreeMap<String, String> = fs::read_dir(folder.path())
                .unwrap()
                .map(|entry| {
                    let entry = entry.unwrap();
                    (
                        entry.file_name().into_string().unwrap(),
                        fs::read_to_string(entry.path()).unwrap(),
                    )
                })
                .collect();
            let name = case["name"].as_str().unwrap();
            assert_eq!(
                serde_json::to_value(after).unwrap(),
                case["after"],
                "{name}"
            );
            assert_eq!(failed, case["failed"].as_bool().unwrap(), "{name}");
        }
    }
}
