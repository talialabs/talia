//! Which machines went from the saved servers because somebody took them out of the Talia Connect
//! account, as on another device. Nobody removed them here, so they may come back, and what else is
//! kept for them on this device stays until the sign-in ends: whether they are switched off, their
//! filter, and what their pages kept (the app's). Upstream clears that at a removal and a sign-out too.

use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::{Store, beside, bytes_of, remove, write_private};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dropped {
    pub environment_id: String,
    /// The way over the account that it was saved with, which says of which sign-in it was.
    pub origin: String,
}

impl Store {
    fn dropped_file(&self) -> PathBuf {
        self.folder.join("dropped-servers.json")
    }

    /// A list that cannot be read counts as empty: then what is kept stays.
    #[must_use]
    pub fn dropped(&self) -> Vec<Dropped> {
        let bytes = bytes_of(&self.dropped_file()).ok().flatten();
        { bytes.and_then(|bytes| serde_json::from_slice(&bytes).ok()) }.unwrap_or_default()
    }

    fn write_dropped(&self, all: &[Dropped]) -> io::Result<()> {
        let file = self.dropped_file();
        if all.is_empty() {
            return remove(&file);
        }
        let new = beside(&file, "new");
        remove(&new)?;
        write_private(&new, &serde_json::to_value(all)?)?;
        std::fs::rename(new, file)
    }

    /// Called with the lock held.
    pub(super) fn note_dropped(&self, environment_id: &str, origin: &str) -> io::Result<()> {
        let mut all = self.dropped();
        all.retain(|one| one.environment_id != environment_id);
        all.push(Dropped {
            environment_id: environment_id.to_owned(),
            origin: origin.to_owned(),
        });
        self.write_dropped(&all)
    }

    /// It is saved again. Called with the lock held.
    pub(super) fn is_not_dropped(&self, environment_id: &str) -> io::Result<bool> {
        let mut all = self.dropped();
        let before = all.len();
        all.retain(|one| one.environment_id != environment_id);
        let was = all.len() != before;
        if was {
            self.write_dropped(&all)?;
        }
        Ok(was)
    }

    /// The sign-in that this one was of is over: what is kept for it goes. True when the app is to
    /// clear what its pages kept, and not when it was saved again meanwhile.
    ///
    /// # Errors
    /// When the files cannot be read or written.
    pub fn forget_dropped(&self, one: &Dropped) -> io::Result<bool> {
        let _lock = self.lock()?;
        let id = &one.environment_id;
        if !self.dropped().contains(one) {
            return Ok(false);
        }
        let is_gone = self.read()?.of(id).is_none();
        if is_gone {
            self.forget_switched_off(id)?;
            let _ = self.keep_project_scope(id, &[]);
        }
        self.is_not_dropped(id)?;
        Ok(is_gone)
    }
}
