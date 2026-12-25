//! `importing.json` in the state folder, while an import into a talia in use is
//! at work: one that is there before an import begins was left by one that was
//! cut off.

use std::fs;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Result, file};

const FILE: &str = "importing.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Journal {
    pub source: PathBuf,
    pub started_at: String,
    /// The database as it was before the first import that was cut off, which
    /// no later one removes.
    pub backup: PathBuf,
}

impl Journal {
    /// One that does not read says nothing, and is written anew.
    pub fn read(state: &Path) -> Option<Self> {
        talia_json::from_slice(&fs::read(state.join(FILE)).ok()?).ok()
    }

    pub fn write(&self, state: &Path) -> Result<()> {
        let path = state.join(FILE);
        let text = talia_json::to_string_pretty(self).map_err(std::io::Error::from);
        text.and_then(|text| replace(&path, &(text + "\n")))
            .map_err(file("write", &path))
    }

    pub fn remove(state: &Path) -> Result<()> {
        let path = state.join(FILE);
        match fs::remove_file(&path) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(file("remove", &path)(error)),
            _ => Ok(()),
        }
    }
}

/// Writes a file so that whoever reads it, also after a crash, finds the old
/// text or the new one.
pub(crate) fn replace(path: &Path, text: &str) -> std::io::Result<()> {
    let mut beside = path.as_os_str().to_owned();
    beside.push(".tmp");
    let beside = PathBuf::from(beside);
    let mut new = fs::File::create(&beside)?;
    new.write_all(text.as_bytes())?;
    new.sync_all()?;
    fs::rename(&beside, path)
}
