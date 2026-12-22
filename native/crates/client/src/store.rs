//! The sessions on disk: one file, readable by its owner alone.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// What opens a server without pairing again.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub origin: String,
    /// The server that gave the token. Another one at the same address must not get it.
    pub environment_id: String,
    pub label: String,
    pub token: String,
}

/// Never shows the token, so that a session can be logged.
impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("origin", &self.origin)
            .field("environment_id", &self.environment_id)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug)]
pub struct Store {
    folder: PathBuf,
}

impl Store {
    #[must_use]
    pub fn new(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: folder.into(),
        }
    }

    /// The app's own folder in a home folder.
    #[must_use]
    pub fn in_home(home: &Path) -> Self {
        Self::new(if cfg!(target_os = "macos") {
            home.join("Library/Application Support/talia desktop")
        } else {
            home.join(".local/share/talia-desktop")
        })
    }

    /// Where this app keeps what is its own.
    pub(crate) fn folder(&self) -> &Path {
        &self.folder
    }

    fn file(&self) -> PathBuf {
        self.folder.join("session.json")
    }

    /// The session of the last start. None when there is none or it cannot be read: pairing again
    /// is the way out of both.
    #[must_use]
    pub fn load(&self) -> Option<Session> {
        let text = std::fs::read_to_string(self.file()).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn save(&self, session: &Session) -> io::Result<()> {
        std::fs::create_dir_all(&self.folder)?;
        let new = self.folder.join("session.json.new");
        // Left by a write that was cut off; its mode would stay as it is.
        match std::fs::remove_file(&new) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let mut options = std::fs::File::options();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&new)?;
        let value = serde_json::to_value(session)?;
        file.write_all(talia_json::stringify(&value).as_bytes())?;
        file.sync_all()?;
        std::fs::rename(new, self.file())
    }

    /// # Errors
    /// When the file is there and cannot be removed.
    pub fn forget(&self) -> io::Result<()> {
        match std::fs::remove_file(self.file()) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn the_session_is_kept_where_only_its_owner_can_read_it() {
        use std::os::unix::fs::PermissionsExt as _;

        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        assert_eq!(store.load(), None);
        let session = Session {
            origin: "http://127.0.0.1:1".into(),
            environment_id: "environment".into(),
            label: "A machine".into(),
            token: "a made-up token".into(),
        };
        store.save(&session).unwrap();
        store.save(&session).unwrap();
        assert_eq!(store.load(), Some(session.clone()));
        let mode = std::fs::metadata(store.file())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(!format!("{session:?}").contains("made-up"));

        store.forget().unwrap();
        store.forget().unwrap();
        assert_eq!(store.load(), None);
    }
}
