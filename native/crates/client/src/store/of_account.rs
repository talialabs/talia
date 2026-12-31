//! The machines of a Talia Connect account among the saved servers. They come and go by themselves,
//! as one running app judges it, and another may have changed the file or signed in or out since. So
//! each change looks again while it holds the lock (`adopt` in upstream's `registry.ts`). A machine
//! with a way of its own gets the one over the account only when a person asks for it, and loses
//! that way alone.

use std::io;

use super::{Session, Sessions, Store};
use crate::connect::{is_of, over_connect};

/// What came of saving a machine of the account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Adopted {
    Saved,
    /// It is saved with a way of its own, and nobody asked for another.
    OwnWay,
    /// A person removed it.
    Removed,
    /// Somebody else is signed in, or nobody.
    Over,
}

/// What came of taking away the way over an account that is not signed in any more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Left {
    /// The machine had no other one, and is not saved any more.
    Machine,
    /// The machine has ways of its own, which stay.
    Way,
    /// What is saved now is to stay.
    Nothing,
}

impl Store {
    /// Saves a machine of the account that is signed in at `place` ([`crate::connect::Account::place`])
    /// under `sign_in`. `asked`: the person wants it, also one that was removed, and as a further
    /// way to one that has its own. What is shown first at the next start stays.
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
        match all.of_mut(id) {
            Some(known) if !asked && !over_connect(&known.session.origin) => {
                return Ok(Adopted::OwnWay);
            }
            // That of a sign-in that is over, or saved by another running app just now, is replaced.
            Some(known) => known.take(session.clone(), None),
            None => all.sessions.push(session.clone().into()),
        }
        if all.of(&all.current).is_none() {
            all.current.clone_from(id);
        }
        self.write(&mut all, true)?;
        self.is_back(id);
        Ok(Adopted::Saved)
    }

    /// Takes away the way to a machine that is saved at `origin`, when that is of a sign-in that is
    /// over, and the machine with it when it has no other. It stays when it is of whoever is signed
    /// in at `place` now: this app may not have heard of a sign-in that another made. The sign-ins
    /// in `ended` are over, also while the file still has them.
    ///
    /// # Errors
    /// When the files cannot be read or written.
    pub fn remove_left(
        &self,
        place: &str,
        environment_id: &str,
        origin: &str,
        ended: &[String],
    ) -> io::Result<Left> {
        let _lock = self.lock()?;
        let mut all = self.read()?;
        let Some(known) = all.of_mut(environment_id) else {
            return Ok(Left::Machine);
        };
        if !over_connect(origin) {
            return Ok(Left::Nothing);
        }
        match known.over_account() {
            None => return Ok(Left::Way),
            Some(now) if now != origin => return Ok(Left::Nothing),
            Some(_) => {}
        }
        if !ended.iter().any(|ended| is_of(origin, ended)) {
            let now = self.connect_sign_in(place).map_err(io::Error::other)?;
            if now.is_some_and(|now| is_of(origin, &now.id)) {
                return Ok(Left::Nothing);
            }
        }
        // There is no token of it, here or in the Keychain, and what could not be understood of
        // other entries stays.
        if known.leave_account() {
            self.write(&mut all, true)?;
            return Ok(Left::Way);
        }
        self.remove_of_account(all, environment_id)?;
        // One left behind does no harm, and neither does a filter.
        let _ = self.forget_switched_off(environment_id);
        let _ = self.keep_project_scope(environment_id, &[]);
        Ok(Left::Machine)
    }

    /// Removes a machine that has no way but the one over the account. Called with the lock held.
    fn remove_of_account(&self, mut all: Sessions, environment_id: &str) -> io::Result<()> {
        // First, so that no yes outlives the server.
        self.forget_unencrypted(environment_id)?;
        all.remove(environment_id);
        self.write(&mut all, true)
    }

    /// Takes away the way over the account that is saved at `origin`, as the machine is not in that
    /// account any more, and the machine with it when it has no other. One that this device was paired
    /// with directly over that account stays as it is: it goes on working, and would go with that way.
    /// What else is kept for one that goes stays until the sign-in ends (`dropped.rs`).
    ///
    /// # Errors
    /// When the file cannot be read or written.
    pub fn leave_account(&self, environment_id: &str, origin: &str) -> io::Result<Left> {
        let _lock = self.lock()?;
        let mut all = self.read()?;
        let Some(known) = all.of_mut(environment_id) else {
            return Ok(Left::Machine);
        };
        if known.over_account() != Some(origin) || self.has_direct(environment_id, origin)? {
            return Ok(Left::Nothing);
        }
        if !known.leave_account() {
            // First, so that nothing is left behind that nobody knows of.
            self.note_dropped(environment_id, origin)?;
            self.remove_of_account(all, environment_id)?;
            return Ok(Left::Machine);
        }
        self.write(&mut all, true)?;
        Ok(Left::Way)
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

    fn remove(store: &Store, session: &Session, ended: &[&str]) -> Left {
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
        assert_eq!(adopt(false), Adopted::OwnWay);
        assert_eq!(remove(&store, &paired("studio"), &["one"]), Left::Nothing);
        assert_eq!(remove(&store, &of("one"), &["one"]), Left::Way);
        assert_eq!(
            remove(&store, &of("one"), &["one"]),
            Left::Way,
            "it is gone already"
        );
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
        assert_eq!(remove(&store, &session, &["an earlier one"]), Left::Nothing);
        assert_eq!(store.machines().len(), 1);
        // It was good here until now: the file may not say yet that it is over.
        assert_eq!(remove(&store, &session, &["one"]), Left::Machine);
        assert_eq!(store.machines(), []);
        assert_eq!(
            remove(&store, &session, &["one"]),
            Left::Machine,
            "it is gone already"
        );

        // Somebody else is signed in by now.
        store.adopt(PLACE, "one", &session, false).expect("files");
        sign_in(&store, "two");
        assert_eq!(
            store.adopt(PLACE, "one", &session, true).expect("files"),
            Adopted::Over
        );
        assert_eq!(remove(&store, &session, &[]), Left::Machine);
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

    /// As upstream: signing out takes a machine that is known over the account alone with all that
    /// was said of it, and the next sign-in brings it as a new one.
    #[test]
    fn one_that_is_switched_off_stays_so_only_when_it_is_paired_itself() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = store(folder.path());
        let is_off = || store.switched_off().contains("studio");
        let adopt = |under: &str, asked| {
            let done = store.adopt(PLACE, under, &of(under), asked);
            done.expect("files")
        };
        sign_in(&store, "one");
        adopt("one", false);
        store.switch_off("studio", true).expect("written");
        // The list of the account comes again with every start.
        assert_eq!(adopt("one", false), Adopted::Saved);
        assert!(is_off());
        assert_eq!(remove(&store, &of("one"), &["one"]), Left::Machine);
        sign_in(&store, "two");
        assert_eq!(adopt("two", false), Adopted::Saved);
        assert!(!is_off());

        store.save(&paired("studio")).expect("saved");
        store.switch_off("studio", true).expect("written");
        assert_eq!(remove(&store, &of("two"), &["two"]), Left::Way);
        assert!(is_off());
        // A way over the account is added to it: no reason to switch it on.
        sign_in(&store, "three");
        assert_eq!(adopt("three", false), Adopted::OwnWay);
        assert_eq!(adopt("three", true), Adopted::Saved);
        assert!(is_off());
    }

    /// The addresses of the ways to the only machine.
    fn ways(store: &Store) -> Vec<String> {
        let (machines, mut ways) = store.machines_by_way();
        let [machine] = machines.as_slice() else {
            panic!("{machines:?}");
        };
        ways.remove(&machine.environment_id).expect("its ways")
    }

    #[test]
    fn a_paired_machine_gets_the_way_over_the_account_when_it_is_asked_for_and_loses_it_alone() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = store(folder.path());
        let own = paired("studio");
        store.save(&own).expect("saved");
        sign_in(&store, "one");
        let adopt = |under: &str, asked| {
            let done = store.adopt(PLACE, under, &of(under), asked);
            done.expect("files")
        };
        assert_eq!(adopt("one", false), Adopted::OwnWay);
        assert_eq!(ways(&store), [&*own.origin]);
        assert_eq!(adopt("one", true), Adopted::Saved);
        let both = [own.origin.clone(), of("one").origin];
        assert_eq!(ways(&store), both);
        assert_eq!(store.load(), Some(own.clone()));

        // Paired again, also at another address, it keeps the way over the account.
        store.save(&own).expect("saved");
        assert_eq!(ways(&store), both);
        let moved = Session {
            origin: "http://127.0.0.1:2".to_owned(),
            ..own.clone()
        };
        store.save(&moved).expect("saved");
        assert_eq!(ways(&store), [moved.origin.clone(), of("one").origin]);

        // Another running app signed in anew and this one still has the old list.
        sign_in(&store, "two");
        assert_eq!(adopt("one", true), Adopted::Over);
        assert_eq!(adopt("two", true), Adopted::Saved);
        assert_eq!(remove(&store, &of("one"), &["one"]), Left::Nothing);
        assert_eq!(remove(&store, &of("two"), &["one"]), Left::Nothing);
        assert_eq!(ways(&store), [moved.origin.clone(), of("two").origin]);

        // Signed out there. What the device was given by the machine itself stays.
        assert_eq!(remove(&store, &of("two"), &["two"]), Left::Way);
        assert_eq!(ways(&store), [&*moved.origin]);
        assert_eq!(store.load(), Some(moved));
        // The next sign-in brings nothing by itself.
        sign_in(&store, "three");
        assert_eq!(adopt("three", false), Adopted::OwnWay);
        assert_eq!(ways(&store).len(), 1);
    }

    #[test]
    fn a_machine_that_is_not_in_the_account_any_more_goes_unless_it_has_a_way_of_its_own() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = store(folder.path());
        sign_in(&store, "one");
        let session = of("one");
        let leave = |origin: &str| store.leave_account("studio", origin).expect("the file");
        store.adopt(PLACE, "one", &session, false).expect("files");
        assert_eq!(leave(&of("two").origin), Left::Nothing, "another sign-in");
        assert_eq!(store.machines().len(), 1);
        assert_eq!(leave(&session.origin), Left::Machine);
        assert_eq!(store.machines(), []);
        assert_eq!(leave(&session.origin), Left::Machine, "it is gone already");

        // The account has it again. Nobody removed it here, so it comes by itself.
        let adopted = store.adopt(PLACE, "one", &session, false).expect("files");
        assert_eq!(adopted, Adopted::Saved);
        store.save(&paired("studio")).expect("saved");
        assert_eq!(leave(&session.origin), Left::Way);
        assert_eq!(store.load(), Some(paired("studio")));
    }

    #[test]
    fn one_that_was_taken_out_comes_back_as_it_was_until_the_sign_in_ends() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = store(folder.path());
        sign_in(&store, "one");
        let session = of("one");
        let adopt = || store.adopt(PLACE, "one", &session, false).expect("files");
        let leave = || { store.leave_account("studio", &session.origin) }.expect("the file");
        let is_off = || store.switched_off().contains("studio");
        adopt();
        store.switch_off("studio", true).expect("written");
        assert_eq!(leave(), Left::Machine);
        let [dropped] = store.dropped().try_into().expect("one");
        assert_eq!(adopt(), Adopted::Saved);
        assert!(is_off(), "it was off before");
        assert_eq!(store.dropped(), []);
        assert!(
            !store.forget_dropped(&dropped).expect("files"),
            "it is back"
        );
        assert!(is_off());

        // As after a restart: the end of the sign-in clears it, once.
        assert_eq!(leave(), Left::Machine);
        assert!(store.forget_dropped(&dropped).expect("files"));
        assert!(!is_off());
        assert_eq!(store.dropped(), []);
        assert!(!store.forget_dropped(&dropped).expect("files"));

        // Paired by itself since, it is not of the account any more.
        adopt();
        assert_eq!(leave(), Left::Machine);
        store.save(&paired("studio")).expect("saved");
        assert_eq!(store.dropped(), []);
    }

    #[test]
    fn with_a_sign_in_that_cannot_be_read_nothing_is_added_or_taken_away() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = store(folder.path());
        store.save(&paired("studio")).expect("saved");
        sign_in(&store, "one");
        store.adopt(PLACE, "one", &of("one"), true).expect("files");
        let file = store.folder().join("connect.json");
        assert!(file.exists());
        std::fs::write(&file, "{ not a sign-in").expect("written");
        assert!(store.adopt(PLACE, "one", &of("one"), true).is_err());
        let left = store.remove_left(PLACE, "studio", &of("one").origin, &[]);
        assert!(left.is_err(), "{left:?}");
        assert_eq!(ways(&store).len(), 2);
        assert_eq!(store.load(), Some(paired("studio")));
    }

    #[test]
    fn a_machine_of_the_account_that_is_paired_keeps_both_ways() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = store(folder.path());
        sign_in(&store, "one");
        store.adopt(PLACE, "one", &of("one"), false).expect("files");
        store.save(&paired("studio")).expect("saved");
        assert_eq!(ways(&store), [paired("studio").origin, of("one").origin]);
        assert_eq!(store.load(), Some(paired("studio")));
        store.remove("studio").expect("removed");
        assert_eq!(store.machines(), []);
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
