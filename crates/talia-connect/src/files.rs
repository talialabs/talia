//! What talia keeps of the link, in its state directory. The secrets lie among
//! the server's secrets, which no file view of a client opens.
//!
//! Upstream keeps every value of the link in a file of its own and has to undo
//! half a link; here the link is one file, so it is there or it is not.

use std::io::{self, ErrorKind, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use talia_prims::{DateTimeUtc, Random};
use tempfile::NamedTempFile;

use crate::jwt::SigningKey;

const SECRETS: &str = "secrets";
const LINK: &str = "connect-link.bin";
const KEY: &str = "connect-key.bin";
/// A marker only matters while its note passes the time check, some minutes.
const MARKER_AGE: Duration = Duration::from_hours(24);

/// A file of the link that could not be read or written. Names the file, never
/// what is in it.
#[derive(Debug, thiserror::Error)]
#[error("{path}: {why}")]
pub struct FileError {
    path: PathBuf,
    why: String,
}

fn failed(path: &Path) -> impl Fn(io::Error) -> FileError + '_ {
    |error| FileError {
        path: path.to_owned(),
        why: error.to_string(),
    }
}

/// The link between this server and an account. No `Debug`: it holds secrets.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Link {
    /// Where the account service is.
    pub service: String,
    /// The name the service signs with, without a slash at its end.
    pub issuer: String,
    /// The account.
    pub user: String,
    /// What this server shows the service.
    pub credential: String,
    /// The key the service signs with, as PEM.
    pub service_key: String,
}

/// Which kind of note a marker is for; the names are upstream's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Note {
    Mint,
    Health,
}

impl Note {
    fn prefixes(self) -> [&'static str; 2] {
        match self {
            Self::Mint => ["cloud-mint-jti-", "cloud-mint-nonce-"],
            Self::Health => ["cloud-health-jti-", "cloud-health-nonce-"],
        }
    }
}

#[derive(Clone, Debug)]
pub struct Files {
    state_dir: PathBuf,
}

impl Files {
    #[must_use]
    pub fn of(state_dir: &Path) -> Self {
        Self {
            state_dir: state_dir.to_owned(),
        }
    }

    fn secret(&self, name: &str) -> PathBuf {
        self.state_dir.join(SECRETS).join(name)
    }

    /// The link, if this server has one.
    ///
    /// # Errors
    /// When there is one that cannot be read.
    pub fn link(&self) -> Result<Option<Link>, FileError> {
        read(&self.secret(LINK))
    }

    /// Takes the place of the link there was.
    ///
    /// # Errors
    /// When it cannot be written; the link there was is still there then.
    pub fn set_link(&self, link: &Link) -> Result<(), FileError> {
        let path = self.secret(LINK);
        let text = talia_json::to_string(link).map_err(|error| FileError {
            path: path.clone(),
            why: error.to_string(),
        })?;
        write(&path, text.as_bytes())
    }

    /// The key this server signs with, made when it is first asked for.
    pub(crate) fn key(&self, random: &dyn Random) -> Result<SigningKey, FileError> {
        let path = self.secret(KEY);
        let mut seed = [0; 32];
        random.fill(&mut seed);
        write_once(&path, &seed).map_err(failed(&path))?;
        // Also when it was there already, or somebody else was quicker.
        let seed = std::fs::read(&path).map_err(failed(&path))?;
        SigningKey::from_seed(&seed).ok_or_else(|| FileError {
            path,
            why: "not a key: it should have 32 bytes".to_owned(),
        })
    }

    /// Writes down that a note was used; false if it was already. Both of its
    /// names count, so a note with one of them in another is refused too.
    pub(crate) fn use_up(
        &self,
        note: Note,
        names: [&str; 2],
        now: DateTimeUtc,
    ) -> Result<bool, FileError> {
        let mut fresh = true;
        for (prefix, name) in note.prefixes().into_iter().zip(names) {
            // The hash: what the service signed must not name a file.
            let hash = Sha256::digest(name);
            let hash: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
            let path = self.secret(&format!("{prefix}{hash}.bin"));
            fresh &= mark(&path, now.format_iso().as_bytes()).map_err(failed(&path))?;
        }
        Ok(fresh)
    }

    /// Removes the markers whose notes the time check refuses by itself.
    pub(crate) fn prune(&self, now: DateTimeUtc) -> io::Result<()> {
        let now = Duration::from_millis(now.millis().try_into().unwrap_or_default());
        let Some(oldest) = now.checked_sub(MARKER_AGE) else {
            return Ok(());
        };
        let oldest = SystemTime::UNIX_EPOCH + oldest;
        let entries = match std::fs::read_dir(self.state_dir.join(SECRETS)) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            entries => entries?,
        };
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            let is_marker = name.to_str().is_some_and(|name| {
                let notes = [Note::Mint, Note::Health];
                let mut prefixes = notes.into_iter().flat_map(Note::prefixes);
                name.ends_with(".bin") && prefixes.any(|prefix| name.starts_with(prefix))
            });
            if !is_marker {
                continue;
            }
            // One that is gone meanwhile is what was wanted.
            let old = entry
                .metadata()
                .and_then(|found| found.modified())
                .is_ok_and(|written| written < oldest);
            if old {
                gone(&entry.path())?;
            }
        }
        Ok(())
    }
}

fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, FileError> {
    match std::fs::read(path) {
        // Without the words of the error: they can quote the file.
        Ok(text) => serde_json::from_slice(&text)
            .map(Some)
            .map_err(|error| FileError {
                path: path.to_owned(),
                why: format!("not what talia wrote (line {})", error.line()),
            }),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(failed(path)(error)),
    }
}

fn folder_of(path: &Path) -> io::Result<&Path> {
    let folder = path.parent().unwrap_or(Path::new("."));
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    Ok(folder)
}

/// A file with `bytes` that has no name of its own yet and is for the owner
/// only from the first byte on.
fn unnamed(path: &Path, bytes: &[u8]) -> io::Result<NamedTempFile> {
    let mut file = NamedTempFile::new_in(folder_of(path)?)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    Ok(file)
}

/// Whole or not at all.
fn write(path: &Path, bytes: &[u8]) -> Result<(), FileError> {
    let written = unnamed(path, bytes).and_then(|file| Ok(file.persist(path)?));
    written.map(drop).map_err(failed(path))
}

/// As [`write`], but a file that is there stays as it is.
fn write_once(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if path.try_exists()? {
        return Ok(());
    }
    match unnamed(path, bytes)?.persist_noclobber(path) {
        Err(error) if error.error.kind() != ErrorKind::AlreadyExists => Err(error.error),
        _ => Ok(()),
    }
}

/// False if the marker is there already. One that a stop left empty counts.
fn mark(path: &Path, bytes: &[u8]) -> io::Result<bool> {
    folder_of(path)?;
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path);
    match file {
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(false),
        file => {
            let mut file = file?;
            file.write_all(bytes)?;
            // A note must stay used also when the machine loses its power.
            file.sync_all()?;
            Ok(true)
        }
    }
}

fn gone(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}
