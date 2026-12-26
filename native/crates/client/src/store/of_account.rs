//! The machines of a Talia Connect account among the saved servers. They come and go by themselves,
//! as one running app judges it, and another may have changed the file or signed in or out since. So
//! each change looks again while it holds the lock (`adopt` in upstream's `registry.ts`).

use std::io;

use super::{Session, Store};
use crate::connect::{is_of, over_connect};

/// What came of saving a machine of the account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Adopted {
    Saved,
    /// It is saved with a way of its own, which stays.
    OwnWay,
    /// A person removed it.
    Removed,
    /// Somebody else is signed in, or nobody.
    Over,
}

impl Store {
    /// Saves a machine of the account that is signed in at `place` ([`crate::connect::Account::place`])
    /// under `sign_in`, unless it is saved with a way of its own. `asked`: the person wants it, also
    /// one that was removed. What is shown first at the next start stays.
    ///
    /// # Errors
    /// When the files cannot be read or written.
    pub fn adopt(
        &self,
        place: &str,
        sign_in: &str,
        session: &Session,
        asked: bool,
    ) -> io::Result<Adopted> {
        let _lock = self.lock()?;
        let now = self.connect_sign_in(place).map_err(io::Error::other)?;
        if now.is_none_or(|now| now.id != sign_in) {
            return Ok(Adopted::Over);
        }
        let id = &session.environment_id;
        if !asked && self.was_removed(id, sign_in) {
            return Ok(Adopted::Removed);
        }
        let mut all = self.read()?;
        let mut known = all.sessions.iter_mut();
        match known.find(|known| known.environment_id == *id) {
            Some(known) if !over_connect(&known.origin) => return Ok(Adopted::OwnWay),
            // Of a sign-in that is over, or saved by another running app just now.
            Some(known) => known.clone_from(session),
            None => all.sessions.push(session.clone()),
        }
        let mut known = all.sessions.iter();
        if !known.any(|known| known.environment_id == all.current) {
            all.current.clone_from(id);
        }
        self.write(&mut all, true)?;
        self.is_back(id);
        Ok(Adopted::Saved)
    }

    /// Forgets a machine whose sign-in is over, if it is still saved at `origin` and that is of
    /// nobody who is signed in at `place`: this app may not have heard of a sign-in that another
    /// made. The sign-ins in `ended` are over, also while the file still has them. False when what
    /// is saved now is to stay.
    ///
    /// # Errors
    /// When the files cannot be read or written.
    pub fn remove_left(
        &self,
        place: &str,
        environment_id: &str,
        origin: &str,
        ended: &[String],
    ) -> io::Result<bool> {
        let _lock = self.lock()?;
        let mut all = self.read()?;
        let mut known = all.sessions.iter();
        let Some(at) = known.position(|known| known.environment_id == environment_id) else {
            return Ok(true);
        };
        if all.sessions[at].origin != origin || !over_connect(origin) {
            return Ok(false);
        }
        if !ended.iter().any(|ended| is_of(origin, ended)) {
            let now = self.connect_sign_in(place).map_err(io::Error::other)?;
            if now.is_some_and(|now| is_of(origin, &now.id)) {
                return Ok(false);
            }
        }
        // There is no token of it, here or in the Keychain, and what could not be understood of
        // other entries stays.
        all.sessions.remove(at);
        if all.current == environment_id {
            let first = all.sessions.first();
            all.current = first.map_or_else(String::new, |session| session.environment_id.clone());
        }
        self.write(&mut all, true)?;
        // A filter left behind does no harm.
        let _ = self.keep_project_scope(environment_id, &[]);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use super::*;
    use crate::connect::{Linked, saved};
    use crate::store::Vault;
    use crate::store::connect::Kept;

    const PLACE: &str = "https://relay.example";

    fn store(folder: &Path) -> Store {
        Store::new(folder.join("app"))
    }

    fn sign_in(store: &Store, id: &str) {
        let kept = Kept {
            id: id.to_owned(),
            user: None,
            identity: None,
        };
        let held = store.hold_connect(Duration::ZERO).expect("the lock");
        held.keep(PLACE, &kept, "made-up").expect("signed in");
    }

    fn of(sign_in: &str) -> Session {
        let linked = Linked {
            environment_id: "studio".to_owned(),
            label: "Studio".to_owned(),
            origin: "https://studio.example".to_owned(),
            linked_at: None,
            tunnel: true,
        };
        saved(sign_in, &linked)
    }

    fn paired(id: &str) -> Session {
        Session {
            origin: "http://127.0.0.1:1".to_owned(),
            environment_id: id.to_owned(),
            label: "Paired".to_owned(),
            token: "made-up token".into(),
        }
    }

    fn remove(store: &Store, session: &Session, ended: &[&str]) -> bool {
        let ended: Vec<_> = ended.iter().map(|one| (*one).to_owned()).collect();
        let done = store.remove_left(PLACE, &session.environment_id, &session.origin, &ended);
        done.expect("the files")
    }

    #[test]
    fn one_that_was_paired_since_is_neither_removed_nor_written_over() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = store(folder.path());
        sign_in(&store, "one");
        let adopt = |asked| store.adopt(PLACE, "one", &of("one"), asked).expect("files");
        assert_eq!(adopt(false), Adopted::Saved);
        store.save(&paired("studio")).expect("saved");
        for asked in [false, true] {
            assert_eq!(adopt(asked), Adopted::OwnWay);
        }
        assert!(!remove(&store, &of("one"), &["one"]));
        assert!(!remove(&store, &paired("studio"), &["one"]));
        assert_eq!(store.load(), Some(paired("studio")));
    }

    #[test]
    fn a_machine_goes_only_with_a_sign_in_that_is_over() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = store(folder.path());
        sign_in(&store, "one");
        let session = of("one");
        store.adopt(PLACE, "one", &session, false).expect("files");
        // Another running app signed in, and this one has not heard of it.
        assert!(!remove(&store, &session, &["an earlier one"]));
        assert_eq!(store.machines().len(), 1);
        // It was good here until now: the file may not say yet that it is over.
        assert!(remove(&store, &session, &["one"]));
        assert_eq!(store.machines(), []);
        assert!(remove(&store, &session, &["one"]), "it is gone already");

        // Somebody else is signed in by now.
        store.adopt(PLACE, "one", &session, false).expect("files");
        sign_in(&store, "two");
        assert_eq!(
            store.adopt(PLACE, "one", &session, true).expect("files"),
            Adopted::Over
        );
        assert!(remove(&store, &session, &[]));
    }

    #[test]
    fn a_machine_comes_as_one_that_is_not_shown_first() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = store(folder.path());
        store.save(&paired("workshop")).expect("saved");
        sign_in(&store, "one");
        let adopt = |under: &str, asked| {
            let done = store.adopt(PLACE, under, &of(under), asked);
            done.expect("files")
        };
        assert_eq!(adopt("one", false), Adopted::Saved);
        assert_eq!(store.load(), Some(paired("workshop")));

        store.remove("studio").expect("removed");
        store.note_removed("studio", Some("one")).expect("noted");
        assert_eq!(adopt("one", false), Adopted::Removed);
        assert_eq!(adopt("one", true), Adopted::Saved);
        assert_eq!(adopt("one", false), Adopted::Saved, "it was added");

        // The next sign-in takes the place of the one before.
        sign_in(&store, "two");
        assert_eq!(adopt("two", false), Adopted::Saved);
        assert_eq!(store.machines()[1].origin, of("two").origin);
    }

    /// It must not be asked for anything here.
    #[derive(Debug, Default)]
    struct Ring(Mutex<BTreeMap<String, String>>);

    impl Vault for Ring {
        fn get(&self, account: &str) -> io::Result<Option<String>> {
            panic!("asked for {account}")
        }

        fn set(&self, account: &str, token: &str) -> io::Result<()> {
            let mut entries = self.0.lock().expect("the entries");
            entries.insert(account.to_owned(), token.to_owned());
            Ok(())
        }

        fn delete(&self, account: &str) -> io::Result<bool> {
            panic!("asked to remove {account}")
        }
    }

    /// A version from before Talia Connect moves the word that stands for no token into the
    /// Keychain and leaves an empty one in the file.
    #[test]
    fn after_an_older_version_the_keychain_is_not_asked_for_a_machine_of_the_account() {
        let folder = tempfile::tempdir().expect("a folder");
        let plain = store(folder.path());
        let store = plain.clone().kept_in(Arc::new(Ring::default()));
        for store in [&store, &plain] {
            sign_in(&plain, "one");
            store.adopt(PLACE, "one", &of("one"), false).expect("files");
            let text = std::fs::read_to_string(store.file()).expect("the file");
            let emptied = text.replace("\"talia-connect\"", "\"\"");
            assert_ne!(emptied, text);
            std::fs::write(store.file(), emptied).expect("written");
            assert_eq!(store.load(), Some(of("one")));
            store.remove("studio").expect("removed");
            assert_eq!(store.machines(), []);
        }
    }
}
