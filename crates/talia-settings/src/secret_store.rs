//! The local secret files, `<state>/secrets/<name>.bin`
//! (`auth/ServerSecretStore.ts`): a directory only the owner can enter, files
//! only the owner can read, replaced atomically.

use std::fs;
use std::io::{self, Write as _};
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    #[error("Refused secret {0}: a secret name cannot contain a path separator.")]
    Name(String),
    #[error("Failed to read secret {0}.")]
    Read(String, #[source] io::Error),
    #[error("Failed to persist secret {0}.")]
    Persist(String, #[source] io::Error),
    #[error("Failed to remove secret {0}.")]
    Remove(String, #[source] io::Error),
}

#[derive(Clone, Debug)]
pub struct SecretFiles {
    directory: PathBuf,
}

impl SecretFiles {
    /// The secrets of a state folder.
    #[must_use]
    pub fn new(state_dir: &std::path::Path) -> Self {
        Self {
            directory: state_dir.join("secrets"),
        }
    }

    fn path(&self, name: &str) -> Result<PathBuf, SecretError> {
        if name.contains(['/', '\\', '\0']) {
            return Err(SecretError::Name(name.to_owned()));
        }
        Ok(self.directory.join(format!("{name}.bin")))
    }

    /// `None` for a secret that does not exist.
    ///
    /// # Errors
    ///
    /// A refused name, or a file that is there and cannot be read.
    pub fn get(&self, name: &str) -> Result<Option<Vec<u8>>, SecretError> {
        match fs::read(self.path(name)?) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(SecretError::Read(name.to_owned(), error)),
        }
    }

    fn prepare_directory(&self) -> io::Result<()> {
        fs::create_dir_all(&self.directory)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&self.directory, fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }

    /// Writes a secret through a temporary file in the same directory.
    ///
    /// # Errors
    ///
    /// A refused name, or a failed write.
    pub fn set(&self, name: &str, value: &[u8]) -> Result<(), SecretError> {
        let path = self.path(name)?;
        let write = || -> io::Result<()> {
            self.prepare_directory()?;
            // Created readable by the owner only, and removed if not renamed.
            let mut file = tempfile::Builder::new()
                .prefix(".secret-")
                .suffix(".tmp")
                .tempfile_in(&self.directory)?;
            file.write_all(value)?;
            file.persist(&path).map_err(|error| error.error)?;
            Ok(())
        };
        write().map_err(|error| SecretError::Persist(name.to_owned(), error))
    }

    /// Removes a secret; one that is not there counts as removed.
    ///
    /// # Errors
    ///
    /// A refused name, or a failed removal.
    pub fn remove(&self, name: &str) -> Result<(), SecretError> {
        match fs::remove_file(self.path(name)?) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(SecretError::Remove(name.to_owned(), error)),
        }
    }
}
