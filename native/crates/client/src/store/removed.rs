//! Which servers a person removed from this device: a machine of their Talia Connect account does
//! not come back by itself (upstream's `removedEnvironmentIds`). It does when it is added again, and
//! after another sign-in, as each list is of one: one that was removed while nobody was signed in is
//! of the next.

use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::{Store, beside, bytes_of, remove, write_private};

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Removed {
    /// The id of the sign-in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sign_in: Option<String>,
    servers: Vec<String>,
}

impl Store {
    fn removed_file(&self) -> PathBuf {
        self.folder.join("removed-servers.json")
    }

    /// The list as far as it is of this sign-in. One that cannot be read counts as empty: then a
    /// machine comes back and is removed again.
    fn removed_under(&self, sign_in: Option<&str>) -> Removed {
        let bytes = bytes_of(&self.removed_file()).ok().flatten();
        let kept: Removed = bytes
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let theirs = kept.sign_in.is_none() || kept.sign_in.as_deref() == sign_in;
        Removed {
            sign_in: sign_in.map(str::to_owned),
            servers: if theirs { kept.servers } else { Vec::new() },
        }
    }

    fn write_removed(&self, removed: &Removed) -> io::Result<()> {
        let file = self.removed_file();
        if removed.servers.is_empty() {
            return remove(&file);
        }
        let new = beside(&file, "new");
        remove(&new)?;
        write_private(&new, &serde_json::to_value(removed)?)?;
        std::fs::rename(new, file)
    }

    /// The servers that a person removed, for the sign-in with this id. From here on they are of
    /// this one.
    #[must_use]
    pub fn removed_by_person(&self, sign_in: &str) -> Vec<String> {
        let removed = self.removed_under(Some(sign_in));
        if !removed.servers.is_empty()
            && let Ok(_lock) = self.lock()
        {
            // Where it cannot be written it is said again at the next start.
            let _ = self.write_removed(&removed);
        }
        removed.servers
    }

    /// A person removed this server, while this sign-in, or none, was good.
    ///
    /// # Errors
    /// When it cannot be written.
    pub fn note_removed(&self, environment_id: &str, sign_in: Option<&str>) -> io::Result<()> {
        let _lock = self.lock()?;
        let mut removed = self.removed_under(sign_in);
        if !removed.servers.iter().any(|one| one == environment_id) {
            removed.servers.push(environment_id.to_owned());
        }
        self.write_removed(&removed)
    }

    /// Whether a person removed this server under this sign-in.
    pub(super) fn was_removed(&self, environment_id: &str, sign_in: &str) -> bool {
        let removed = self.removed_under(Some(sign_in)).servers;
        removed.iter().any(|one| one == environment_id)
    }

    /// It is saved again. Called with the lock held.
    pub(super) fn is_back(&self, environment_id: &str) {
        let _ = self.is_not_dropped(environment_id);
        let bytes = bytes_of(&self.removed_file()).ok().flatten();
        let kept = bytes.and_then(|bytes| serde_json::from_slice::<Removed>(&bytes).ok());
        if let Some(mut kept) = kept
            && kept.servers.iter().any(|one| one == environment_id)
        {
            kept.servers.retain(|one| one != environment_id);
            let _ = self.write_removed(&kept);
        }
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
    fn a_removed_server_stays_so_until_it_is_added_or_another_signs_in() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        assert!(store.removed_by_person("one").is_empty());
        assert!(!store.removed_file().exists());

        // Before anybody was signed in: of whoever signs in next, and of nobody after.
        store.note_removed("a", None).expect("written");
        assert_eq!(store.removed_by_person("one"), ["a"]);
        assert!(store.removed_by_person("two").is_empty());

        store.note_removed("b", Some("one")).expect("written");
        store.note_removed("b", Some("one")).expect("written");
        assert_eq!(store.removed_by_person("one"), ["a", "b"]);
        store.save(&session("a")).expect("saved");
        assert_eq!(store.removed_by_person("one"), ["b"]);

        // A list of a sign-in that is over goes with the next removal.
        store.note_removed("c", Some("two")).expect("written");
        assert_eq!(store.removed_by_person("two"), ["c"]);
        assert!(store.removed_by_person("one").is_empty());
    }
}
