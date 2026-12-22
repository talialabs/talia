//! Where a login that the server keeps is kept: upstream's
//! `ServerSecretStore.ts` and `ProviderCredentialStore.ts`.

use std::collections::HashMap;
use std::fs::{self, DirBuilder, OpenOptions, Permissions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use sha2::{Digest, Sha256};
use talia_prims::UuidSource;

use crate::hex;

/// The name of what a driver keeps for one instance. A hash, so that no id can
/// lead out of the folder.
pub fn name_of(driver: &str, instance: &str) -> String {
    let length = driver.encode_utf16().count();
    let hash = Sha256::digest(format!("{length}:{driver}{instance}"));
    format!("provider-auth-{}", hex(&hash))
}

/// Errors say nothing of the content. All of it blocks.
pub trait Secrets: Send + Sync {
    fn get(&self, name: &str) -> io::Result<Option<Vec<u8>>>;
    fn set(&self, name: &str, content: &[u8]) -> io::Result<()>;
    fn remove(&self, name: &str) -> io::Result<()>;
}

/// Files that only the user can read, in a folder that only the user can enter.
pub struct Folder {
    pub path: PathBuf,
    pub uuids: Arc<dyn UuidSource>,
}

impl Folder {
    fn file(&self, name: &str) -> PathBuf {
        self.path.join(format!("{name}.bin"))
    }
}

fn gone(removed: io::Result<()>) -> io::Result<()> {
    match removed {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

impl Secrets for Folder {
    fn get(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        match fs::read(self.file(name)) {
            Ok(content) => Ok(Some(content)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn set(&self, name: &str, content: &[u8]) -> io::Result<()> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.path)?;
        fs::set_permissions(&self.path, Permissions::from_mode(0o700))?;
        let temporary = self
            .path
            .join(format!("{name}.bin.{}.tmp", self.uuids.v4()));
        // Readable by nobody else from its first byte on, and whole or not there.
        let write = |to: &Path| -> io::Result<()> {
            let mut options = OpenOptions::new();
            let mut file = options.write(true).create_new(true).mode(0o600).open(to)?;
            file.write_all(content)?;
            file.sync_all()?;
            fs::rename(to, self.file(name))
        };
        let written = write(&temporary);
        if written.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        written
    }

    fn remove(&self, name: &str) -> io::Result<()> {
        gone(fs::remove_file(self.file(name)))?;
        // What a crash left of a write holds a login too.
        let files = match fs::read_dir(&self.path) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            files => files?,
        };
        let begins = format!("{name}.bin.");
        for file in files {
            let file = file?;
            let is_left = file.file_name().to_str().is_some_and(|file| {
                let rest = file.strip_prefix(&begins);
                rest.is_some_and(|rest| rest.ends_with(".tmp"))
            });
            if is_left {
                gone(fs::remove_file(file.path()))?;
            }
        }
        Ok(())
    }
}

/// Keeps nothing beyond its own life: for a sign-in on behalf of another server.
#[derive(Default)]
pub struct Memory(Mutex<HashMap<String, Vec<u8>>>);

impl Secrets for Memory {
    fn get(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        let kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(kept.get(name).cloned())
    }

    fn set(&self, name: &str, content: &[u8]) -> io::Result<()> {
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        kept.insert(name.to_owned(), content.to_owned());
        Ok(())
    }

    fn remove(&self, name: &str) -> io::Result<()> {
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        kept.remove(name);
        Ok(())
    }
}
