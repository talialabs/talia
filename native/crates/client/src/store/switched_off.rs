//! Which saved servers a person switched off: they stay saved, with their pairing and the copy of
//! their threads, and nothing is connected to them until they are switched on again (upstream's
//! `disabledEnvironmentIds`). In a file of its own, so that an older version of this app, which
//! does not know it, writes the saved servers without losing it; that one connects as before.

use std::collections::HashSet;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::{Session, Sessions, Store, beside, bytes_of, remove, write_private};

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct SwitchedOff {
    servers: Vec<String>,
}

impl Sessions {
    /// The one that was shown last, or the first, of those that are not in `off`.
    pub(super) fn current_but(&self, off: &HashSet<String>) -> Option<&Session> {
        let is_on = |session: &&Session| !off.contains(&session.environment_id);
        let shown = self.of(&self.current).map(|entry| &entry.session);
        { shown.filter(is_on) }.or_else(|| {
            let mut all = self.sessions.iter().map(|entry| &entry.session);
            all.find(is_on)
        })
    }
}

impl Store {
    fn switched_off_file(&self) -> PathBuf {
        self.folder.join("switched-off.json")
    }

    /// The servers that a person switched off. A list that cannot be read counts as empty: then
    /// they are connected to, and can be switched off again.
    #[must_use]
    pub fn switched_off(&self) -> HashSet<String> {
        let bytes = bytes_of(&self.switched_off_file()).ok().flatten();
        let kept: SwitchedOff = bytes
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        kept.servers.into_iter().collect()
    }

    /// Always from what is there now, and with the lock held: another running app may have switched
    /// another one.
    fn write_switched_off(&self, off: HashSet<String>) -> io::Result<()> {
        let file = self.switched_off_file();
        if off.is_empty() {
            return remove(&file);
        }
        let mut servers: Vec<_> = off.into_iter().collect();
        servers.sort_unstable();
        let new = beside(&file, "new");
        remove(&new)?;
        write_private(&new, &serde_json::to_value(SwitchedOff { servers })?)?;
        std::fs::rename(new, file)
    }

    /// Switches a saved server off or on again. False when it is not saved any more: another
    /// running app removed it.
    ///
    /// # Errors
    /// When the files cannot be read or written.
    pub fn switch_off(&self, environment_id: &str, off: bool) -> io::Result<bool> {
        let _lock = self.lock()?;
        if self.read()?.of(environment_id).is_none() {
            return Ok(false);
        }
        let mut all = self.switched_off();
        let changed = if off {
            all.insert(environment_id.to_owned())
        } else {
            all.remove(environment_id)
        };
        if changed {
            self.write_switched_off(all)?;
        }
        Ok(true)
    }

    /// The server goes, and is on when it is ever added again. Called with the lock held.
    pub(super) fn forget_switched_off(&self, environment_id: &str) -> io::Result<()> {
        let mut all = self.switched_off();
        if all.remove(environment_id) {
            self.write_switched_off(all)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str) -> Session {
        Session {
            origin: "http://127.0.0.1:3000".to_owned(),
            environment_id: id.to_owned(),
            label: "Workshop".to_owned(),
            token: "made-up".into(),
        }
    }

    fn off(store: &Store) -> Vec<String> {
        let mut off: Vec<_> = store.switched_off().into_iter().collect();
        off.sort_unstable();
        off
    }

    fn shown(store: &Store) -> Option<String> {
        store.load().map(|session| session.environment_id)
    }

    #[test]
    fn a_server_that_is_off_stays_saved_and_is_not_the_one_to_begin_with() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        assert!(!store.switch_off("a", true).expect("files"), "not saved");
        assert!(!store.switched_off_file().exists());
        for id in ["a", "b"] {
            store.save(&session(id)).expect("saved");
        }
        assert_eq!(shown(&store).as_deref(), Some("b"));

        assert!(store.switch_off("b", true).expect("written"));
        // As after a restart.
        let store = Store::new(folder.path().join("app"));
        assert_eq!(off(&store), ["b"]);
        assert_eq!(shown(&store).as_deref(), Some("a"));
        let machines = store.machines();
        assert_eq!(machines.len(), 2);
        assert!(machines[0].current && !machines[1].current);
        let opened = store.open("b").expect("saved").expect("its token");
        assert_eq!(opened, session("b"), "the pairing is there");

        assert!(store.switch_off("a", true).expect("written"));
        assert_eq!(shown(&store), None);
        assert_eq!(store.machines().len(), 2);

        assert!(store.switch_off("b", false).expect("written"));
        assert_eq!(shown(&store).as_deref(), Some("b"));
        assert!(store.switch_off("a", false).expect("written"));
        assert!(!store.switched_off_file().exists());
    }

    #[test]
    fn what_is_saved_of_a_server_leaves_it_off_and_removing_it_does_not() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        store.save(&session("a")).expect("saved");
        store.switch_off("a", true).expect("written");
        let moved = Session {
            origin: "http://127.0.0.1:3001".to_owned(),
            ..session("a")
        };
        store.save(&moved).expect("saved");
        assert!(store.renew(&moved).expect("renewed"));
        assert_eq!(off(&store), ["a"]);

        store.remove("a").expect("removed");
        store.save(&session("a")).expect("saved");
        assert!(store.switched_off().is_empty());
    }

    #[test]
    fn two_running_apps_do_not_undo_each_others() {
        let folder = tempfile::tempdir().expect("a folder");
        let one = Store::new(folder.path().join("app"));
        let other = Store::new(folder.path().join("app"));
        for id in ["a", "b", "c"] {
            one.save(&session(id)).expect("saved");
        }
        one.switch_off("a", true).expect("written");
        other.switch_off("b", true).expect("written");
        assert_eq!(off(&one), ["a", "b"]);
        one.switch_off("c", true).expect("written");
        other.switch_off("a", false).expect("written");
        assert_eq!(off(&one), ["b", "c"]);
        other.remove("c").expect("removed");
        one.switch_off("b", true).expect("written");
        assert_eq!(off(&other), ["b"]);
        assert!(!one.switch_off("c", true).expect("files"));
        assert_eq!(off(&other), ["b"]);
    }

    /// An older version writes the saved servers, and knows nothing of the other file.
    #[test]
    fn a_list_that_cannot_be_read_switches_nobody_off() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        store.save(&session("a")).expect("saved");
        for text in ["{ not a list", "[]", "{}"] {
            std::fs::write(store.switched_off_file(), text).expect("written");
            assert!(store.switched_off().is_empty(), "{text}");
            assert_eq!(shown(&store).as_deref(), Some("a"));
        }
        store.switch_off("a", true).expect("written");
        assert_eq!(off(&store), ["a"]);
    }
}
