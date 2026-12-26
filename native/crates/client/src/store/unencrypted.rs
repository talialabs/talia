//! For which servers the person lets the app use an address that the server told itself and that
//! nothing encrypts ([`crate::routes::Found::asks`]), and of which they were told that there is one.
//! Kept by the server's id, for this device, and gone with the server.

use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::{Store, beside, bytes_of, remove, write_private};

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Said {
    allowed: Vec<String>,
    told: Vec<String>,
}

fn put(ids: &mut Vec<String>, id: &str, there: bool) {
    ids.retain(|one| one != id);
    if there {
        ids.push(id.to_owned());
    }
}

impl Store {
    fn unencrypted_file(&self) -> PathBuf {
        self.folder.join("unencrypted.json")
    }

    /// One that cannot be read counts as empty: then the person is asked again.
    fn said_of_unencrypted(&self) -> Said {
        let bytes = bytes_of(&self.unencrypted_file()).ok().flatten();
        bytes
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn write_unencrypted(&self, said: &Said) -> io::Result<()> {
        let file = self.unencrypted_file();
        if said.allowed.is_empty() && said.told.is_empty() {
            return remove(&file);
        }
        let new = beside(&file, "new");
        remove(&new)?;
        write_private(&new, &serde_json::to_value(said)?)?;
        std::fs::rename(new, file)
    }

    /// Whether the person said yes for this server.
    #[must_use]
    pub fn allows_unencrypted(&self, environment_id: &str) -> bool {
        let said = self.said_of_unencrypted();
        said.allowed.iter().any(|one| one == environment_id)
    }

    /// The person says yes for this server, or takes that back. They know of it from here on. False
    /// when it is not saved any more: another running app removed it.
    ///
    /// # Errors
    /// When the files cannot be read or written.
    pub fn allow_unencrypted(&self, environment_id: &str, yes: bool) -> io::Result<bool> {
        let _lock = self.lock()?;
        if self.read()?.of(environment_id).is_none() {
            return Ok(false);
        }
        let mut said = self.said_of_unencrypted();
        put(&mut said.allowed, environment_id, yes);
        put(&mut said.told, environment_id, true);
        self.write_unencrypted(&said)?;
        Ok(true)
    }

    /// Whether the person is still to be told that this server has such an address: once, over all
    /// starts. Not where the saved servers cannot be read.
    #[must_use]
    pub fn tells_of_unencrypted(&self, environment_id: &str) -> bool {
        let is_saved = { self.read() }.is_ok_and(|saved| saved.of(environment_id).is_some());
        let told = self.said_of_unencrypted().told;
        is_saved && !told.iter().any(|one| one == environment_id)
    }

    /// They see it now.
    ///
    /// # Errors
    /// When the files cannot be read or written.
    pub fn told_of_unencrypted(&self, environment_id: &str) -> io::Result<()> {
        let _lock = self.lock()?;
        if self.read()?.of(environment_id).is_none() {
            return Ok(());
        }
        let mut said = self.said_of_unencrypted();
        put(&mut said.told, environment_id, true);
        self.write_unencrypted(&said)
    }

    /// The server goes. Called with the lock held.
    pub(super) fn forget_unencrypted(&self, environment_id: &str) -> io::Result<()> {
        let mut said = self.said_of_unencrypted();
        let before = said.allowed.len() + said.told.len();
        put(&mut said.allowed, environment_id, false);
        put(&mut said.told, environment_id, false);
        if said.allowed.len() + said.told.len() == before {
            return Ok(());
        }
        self.write_unencrypted(&said)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Session;

    fn session(id: &str) -> Session {
        Session {
            origin: "http://127.0.0.1:3000".to_owned(),
            environment_id: id.to_owned(),
            label: "Workshop".to_owned(),
            token: "made-up".into(),
        }
    }

    #[test]
    fn a_yes_is_of_one_server_and_goes_with_it() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        for id in ["a", "b"] {
            store.save(&session(id)).expect("saved");
        }
        assert!(!store.allows_unencrypted("a"));
        assert!(store.tells_of_unencrypted("a") && store.tells_of_unencrypted("a"));
        store.told_of_unencrypted("a").expect("written");
        assert!(!store.tells_of_unencrypted("a") && store.tells_of_unencrypted("b"));
        assert!(!store.allows_unencrypted("a"), "to be told is no yes");

        assert!(store.allow_unencrypted("a", true).expect("written"));
        let next = Store::new(folder.path().join("app"));
        assert!(next.allows_unencrypted("a") && !next.allows_unencrypted("b"));
        // Paired once more it is the same server.
        store.save(&session("a")).expect("saved");
        assert!(store.allows_unencrypted("a"));
        assert!(store.allow_unencrypted("a", false).expect("written"));
        assert!(!store.allows_unencrypted("a"));
        assert!(!store.tells_of_unencrypted("a"));

        assert!(store.allow_unencrypted("b", true).expect("written"));
        assert!(!store.tells_of_unencrypted("b"));
        store.remove("b").expect("removed");
        store.remove("a").expect("removed");
        assert!(!store.unencrypted_file().exists());
        assert!(!store.allow_unencrypted("b", true).expect("read"));
        store.told_of_unencrypted("b").expect("read");
        assert!(!store.tells_of_unencrypted("b") && !store.unencrypted_file().exists());
        store.save(&session("b")).expect("saved");
        assert!(!store.allows_unencrypted("b"));
        assert!(store.tells_of_unencrypted("b"));
    }

    #[test]
    fn what_cannot_be_read_is_no_yes() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        store.save(&session("a")).expect("saved");
        assert!(store.allow_unencrypted("a", true).expect("written"));
        std::fs::write(store.unencrypted_file(), "{\"allowed\":").expect("written");
        assert!(!store.allows_unencrypted("a"));
        assert!(store.allow_unencrypted("a", true).expect("written"));
        assert!(store.allows_unencrypted("a"));
    }
}
