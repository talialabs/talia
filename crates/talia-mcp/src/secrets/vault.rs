//! Where the values are: in the secret store under a one-use ref, or in a file
//! only its owner can read. Everything here blocks, and nothing here puts a
//! value into an error or a log line.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::UNIX_EPOCH;

use hmac::{Hmac, KeyInit as _, Mac as _};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use talia_contracts_rpc::SecretRequestFailureReason as Reason;
use talia_prims::Random;
use talia_provider::Secret;
use talia_settings::SecretFiles;

const PREFIX: &str = "secret-ref:";
const STORED: &str = "secret-request-";
const SALT: &str = "secret-request-salt";
/// How long a ref or a file is good for.
pub(super) const TTL_MS: i64 = 24 * 60 * 60 * 1_000;

/// What the store holds for a ref.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    project_id: String,
    value: String,
    saved_at: i64,
}

pub(super) struct Vault {
    store: SecretFiles,
    directory: PathBuf,
    random: Arc<dyn Random>,
    key: Mutex<Option<String>>,
    /// One use at a time, so that two consumers cannot both read a ref.
    using: Mutex<()>,
}

fn is_hex(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The part of a ref that names its stored value and its file.
fn name_of(reference: &str) -> Result<&str, Reason> {
    let name = reference.strip_prefix(PREFIX);
    name.filter(|name| is_hex(name)).ok_or(Reason::InvalidRef)
}

impl Vault {
    pub fn new(state_dir: &Path, random: Arc<dyn Random>) -> Self {
        Self {
            store: SecretFiles::new(state_dir),
            directory: state_dir.join("secrets"),
            random,
            key: Mutex::default(),
            using: Mutex::default(),
        }
    }

    /// The text of the salt, which keys the refs.
    fn key(&self) -> Result<String, Reason> {
        let mut key = self.key.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(key) = key.as_ref() {
            return Ok(key.clone());
        }
        let salt = match self.store.get(SALT).map_err(|_| Reason::StoreFailed)? {
            Some(salt) => salt,
            None => {
                let mut salt = vec![0; 32];
                self.random.fill(&mut salt);
                let stored = self.store.set(SALT, &salt);
                stored.map_err(|_| Reason::StoreFailed)?;
                salt
            }
        };
        Ok(key.insert(hex(&salt)).clone())
    }

    /// The ref of one value of a card, or of a pasted one.
    pub fn reference(
        &self,
        thread: &str,
        item: &str,
        field: Option<&str>,
    ) -> Result<String, Reason> {
        let key = self.key()?;
        let mac = Hmac::<Sha256>::new_from_slice(key.as_bytes());
        let mut mac = mac.map_err(|_| Reason::StoreFailed)?;
        mac.update(format!("{thread}\0{item}").as_bytes());
        if let Some(field) = field {
            mac.update(format!("\0{field}").as_bytes());
        }
        let tag = hex(&mac.finalize().into_bytes());
        Ok(format!("{PREFIX}{}", &tag[..32]))
    }

    pub fn put(
        &self,
        reference: &str,
        project: &str,
        value: &Secret,
        now: i64,
    ) -> Result<(), Reason> {
        let entry = Entry {
            project_id: project.to_owned(),
            value: value.reveal().to_owned(),
            saved_at: now,
        };
        let entry = talia_json::to_string(&entry).map_err(|_| Reason::StoreFailed)?;
        let name = format!("{STORED}{}", name_of(reference)?);
        let stored = self.store.set(&name, entry.as_bytes());
        stored.map_err(|_| Reason::StoreFailed)
    }

    /// False when it could not be deleted.
    fn remove_stored(&self, name: &str) -> bool {
        match self.store.remove(name) {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(%error, "Could not delete a secret request value");
                false
            }
        }
    }

    pub fn remove(&self, reference: &str) -> bool {
        name_of(reference).is_ok_and(|name| self.remove_stored(&format!("{STORED}{name}")))
    }

    pub fn holds(&self, reference: &str) -> bool {
        name_of(reference).is_ok_and(|name| {
            let stored = self.store.get(&format!("{STORED}{name}"));
            matches!(stored, Ok(Some(_)))
        })
    }

    /// A live ref's value, left in the store.
    fn read(&self, reference: &str, project: &str, now: i64) -> Result<Secret, Reason> {
        let name = format!("{STORED}{}", name_of(reference)?);
        let stored = self.store.get(&name).map_err(|_| Reason::ReadFailed)?;
        let entry = stored.and_then(|bytes| serde_json::from_slice::<Entry>(&bytes).ok());
        let entry = entry
            .filter(|entry| entry.project_id == project)
            .ok_or(Reason::RefUnavailable)?;
        if now - entry.saved_at > TTL_MS {
            self.remove_stored(&name);
            return Err(Reason::RefExpired);
        }
        Ok(Secret::new(entry.value))
    }

    /// The value of a ref, which is gone afterwards. One that cannot be deleted
    /// is not handed out, so that a ref is never used twice.
    pub fn consume(&self, reference: &str, project: &str, now: i64) -> Result<Secret, Reason> {
        let _using = self.using.lock().unwrap_or_else(PoisonError::into_inner);
        let value = self.read(reference, project, now)?;
        if !self.remove(reference) {
            return Err(Reason::ConsumeFailed);
        }
        Ok(value)
    }

    fn files(&self) -> PathBuf {
        self.directory.join("files")
    }

    /// Writes a new file that only its owner can read.
    fn write_file(&self, file: &Path, value: &Secret) -> Result<(), Reason> {
        let write = || -> io::Result<()> {
            let files = self.files();
            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&files)?;
            fs::set_permissions(&files, fs::Permissions::from_mode(0o700))?;
            let partial = file.with_extension("partial");
            match fs::remove_file(&partial) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
            // A new file: an existing path is never followed or replaced.
            let mut open = OpenOptions::new();
            let mut out = open
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&partial)?;
            out.write_all(value.reveal().as_bytes())?;
            fs::rename(&partial, file)
        };
        write().map_err(|error| {
            tracing::warn!(%error, "Could not write a secret file");
            Reason::StoreFailed
        })
    }

    /// Moves a ref's value to its file, once. A retry gets the file the first
    /// call wrote.
    pub fn deliver(&self, reference: &str, project: &str, now: i64) -> Result<PathBuf, Reason> {
        let _using = self.using.lock().unwrap_or_else(PoisonError::into_inner);
        let file = self.files().join(name_of(reference)?);
        if !file.exists() {
            // The stored value goes only once the file is whole.
            let value = self.read(reference, project, now)?;
            self.write_file(&file, &value)?;
        }
        if !self.remove(reference) {
            return Err(Reason::ConsumeFailed);
        }
        Ok(file)
    }

    /// A value the user pasted, in the file of `reference`. A retry gets the
    /// file as the first call wrote it, so that a command that holds its path
    /// never reads another value.
    pub fn paste(&self, reference: &str, value: &Secret) -> Result<PathBuf, Reason> {
        let _using = self.using.lock().unwrap_or_else(PoisonError::into_inner);
        let file = self.files().join(name_of(reference)?);
        if !file.exists() {
            self.write_file(&file, value)?;
        }
        Ok(file)
    }

    /// Deletes the values and files nobody used in time.
    pub fn sweep(&self, now: i64) {
        for name in names(&self.directory) {
            let stored = name.strip_suffix(".bin");
            let Some(stored) = stored.filter(|name| name.strip_prefix(STORED).is_some_and(is_hex))
            else {
                continue;
            };
            let entry = self.store.get(stored).ok().flatten();
            let entry = entry.and_then(|bytes| serde_json::from_slice::<Entry>(&bytes).ok());
            if entry.is_none_or(|entry| now - entry.saved_at > TTL_MS) {
                self.remove_stored(stored);
            }
        }
        let files = self.files();
        for name in names(&files) {
            if !is_hex(name.strip_suffix(".partial").unwrap_or(&name)) {
                continue;
            }
            let file = files.join(&name);
            let written = fs::metadata(&file).and_then(|meta| meta.modified());
            let age = written.ok().and_then(|at| {
                let at = at.duration_since(UNIX_EPOCH).ok()?;
                Some(now - i64::try_from(at.as_millis()).ok()?)
            });
            if age.is_some_and(|age| age <= TTL_MS) {
                continue;
            }
            if let Err(error) = fs::remove_file(&file) {
                tracing::warn!(%error, "Could not sweep expired secret files");
            }
        }
    }
}

fn names(directory: &Path) -> Vec<String> {
    let entries = fs::read_dir(directory).into_iter().flatten().flatten();
    entries
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect()
}
