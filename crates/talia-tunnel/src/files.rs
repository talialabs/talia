//! What talia keeps of a tunnel, in its state directory: the run token among
//! the server's secrets, which no file view of a client opens, and beside it
//! what is not secret, in a folder of its own. `talia tunnel` writes the
//! setting; the server follows it and writes how the tunnel is.

use std::io;
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::HostName;
use crate::made::Made;
use crate::setting::Setting;

/// Below the state directory; also where `cloudflared` runs.
pub const FOLDER: &str = "tunnel";
const TOKEN: &str = "secrets/tunnel-run-token.bin";

#[derive(Debug, thiserror::Error)]
pub enum FileError {
    #[error("Could not write {path}: {source}")]
    Write { path: PathBuf, source: io::Error },
    #[error("{path} cannot be read: {why}")]
    Read { path: PathBuf, why: String },
}

/// The tunnel that is set up.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Chosen {
    pub host: String,
    /// When it was set up. Another one is another tunnel, also under the same
    /// name: its token can be a new one.
    pub set_up_at: String,
}

/// How the tunnel is, as the server that holds it open says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Told {
    /// Of the server.
    pub pid: u32,
    pub chosen: Chosen,
    pub state: Word,
    /// Why there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// Since when it is so.
    pub since: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Word {
    Starting,
    Unrouted,
    Connected,
    Failed,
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

    #[must_use]
    pub fn token(&self) -> PathBuf {
        self.state_dir.join(TOKEN)
    }

    fn chosen_path(&self) -> PathBuf {
        self.path("setting.json")
    }

    fn told_path(&self) -> PathBuf {
        self.path("status.json")
    }

    pub(crate) fn path(&self, name: &str) -> PathBuf {
        self.state_dir.join(FOLDER).join(name)
    }

    /// The tunnel that is set up, if one is.
    ///
    /// # Errors
    /// When there is a setting that cannot be read.
    pub fn chosen(&self) -> Result<Option<Chosen>, FileError> {
        read(&self.chosen_path())
    }

    /// For the connector.
    ///
    /// # Errors
    /// As [`Self::chosen`].
    pub fn setting(&self) -> Result<Option<(Chosen, Setting)>, FileError> {
        let Some(chosen) = self.chosen()? else {
            return Ok(None);
        };
        let host: HostName = chosen.host.parse().map_err(|error| FileError::Read {
            path: self.chosen_path(),
            why: format!("{error}"),
        })?;
        let token_file = self.token();
        Ok(Some((chosen, Setting { host, token_file })))
    }

    /// Takes a tunnel up: the token first, for the server looks at the setting.
    pub(crate) fn choose(&self, chosen: &Chosen, token: &str) -> Result<(), FileError> {
        write(&self.token(), &format!("{token}\n"))?;
        self.write(&self.chosen_path(), chosen)
    }

    /// The setting first, so that nothing starts with a token that is going.
    pub(crate) fn forget(&self) -> Result<(), FileError> {
        forget(&self.chosen_path())?;
        forget(&self.token())?;
        forget(&partial(&self.token()))
    }

    /// Also of a setup that broke off while it wrote.
    pub(crate) fn has_token(&self) -> bool {
        self.token().exists() || partial(&self.token()).exists()
    }

    fn made_path(&self) -> PathBuf {
        self.path("made.json")
    }

    /// What talia made at Cloudflare and has not taken away.
    pub(crate) fn made(&self) -> Result<Option<Made>, FileError> {
        read(&self.made_path())
    }

    pub(crate) fn note(&self, made: &Made) -> Result<(), FileError> {
        self.write(&self.made_path(), made)
    }

    pub(crate) fn forget_made(&self) -> Result<(), FileError> {
        forget(&self.made_path())
    }

    pub(crate) fn told(&self) -> Option<Told> {
        read(&self.told_path()).ok().flatten()
    }

    pub(crate) fn tell(&self, told: Option<&Told>) {
        let path = self.told_path();
        let written = match told {
            Some(told) => self.write(&path, told),
            None => forget(&path),
        };
        if let Err(error) = written {
            tracing::warn!("{error}");
        }
    }

    pub(crate) fn write(&self, path: &Path, value: &impl Serialize) -> Result<(), FileError> {
        let text = talia_json::to_string(value).map_err(|error| FileError::Read {
            path: path.to_owned(),
            why: error.to_string(),
        })?;
        write(path, &(text + "\n"))
    }
}

pub(crate) fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, FileError> {
    let unread = |why: String| FileError::Read {
        path: path.to_owned(),
        why,
    };
    match std::fs::read(path) {
        Ok(text) => serde_json::from_slice(&text)
            .map(Some)
            .map_err(|error| unread(error.to_string())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(unread(error.to_string())),
    }
}

fn partial(path: &Path) -> PathBuf {
    path.with_extension("partial")
}

/// Whole or not at all, and for the owner only from the first byte on.
fn write(path: &Path, text: &str) -> Result<(), FileError> {
    let written = || -> io::Result<()> {
        if let Some(folder) = path.parent() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(folder)?;
        }
        let partial = partial(path);
        // Not into a file that is there, which may be open to others.
        gone(&partial)?;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&partial)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&partial, path)
    };
    written().map_err(|source| FileError::Write {
        path: path.to_owned(),
        source,
    })
}

fn gone(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

pub(crate) fn forget(path: &Path) -> Result<(), FileError> {
    gone(path).map_err(|source| FileError::Write {
        path: path.to_owned(),
        source,
    })
}
