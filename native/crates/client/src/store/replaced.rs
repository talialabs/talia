//! One sign-in at a server in the place of another, for every way that goes by it, and the sessions
//! that were replaced and are not ended yet. The one before stays good until it is ended: the list
//! says which it is, so that it is tried again at a later connection, also after a restart. It has
//! ids of sessions and nothing that opens a server.

use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;

use super::{Session, Store, Token, account, beside, bytes_of, remove, write_private};

/// By the server's id.
type Sessions = BTreeMap<String, Vec<String>>;

/// What came of it.
#[derive(Debug)]
pub(crate) struct Replaced {
    /// The ways that go by the new sign-in now. None: nothing was changed.
    pub(crate) renewed: Vec<Session>,
    /// No way goes by the one before, so that it can be ended.
    pub(crate) whole: bool,
}

impl Store {
    /// Whether the server's own ways, or one of them, go by this token.
    pub(crate) fn goes_by(&self, environment_id: &str, token: &Token) -> bool {
        let ways = self.own_ways(environment_id);
        ways.is_ok_and(|ways| ways.iter().flatten().any(|way| way.token == *token))
    }

    /// Whether this way is saved with this token.
    #[must_use]
    pub fn has(&self, session: &Session) -> bool {
        let ways = self.own_ways(&session.environment_id);
        let mut ways = ways.into_iter().flatten().flatten();
        ways.any(|way| way.origin == session.origin && way.token == session.token)
    }

    /// Each way of the server's own with its token. None for one that is not to be had.
    fn own_ways(&self, environment_id: &str) -> io::Result<Vec<Option<Session>>> {
        let all = self.read()?;
        let own = all.of(environment_id).map(super::Entry::own);
        let own = own.unwrap_or_default().into_iter();
        Ok(own.map(|way| self.opened(way).ok()).collect())
    }

    /// Keeps `new` for every way that goes by `old`. The session `ended` of the one before is
    /// written down as one to end when all of them do.
    ///
    /// # Errors
    /// When nothing could be changed: the one before counts, for every way.
    pub(crate) fn replace_sign_in(
        &self,
        environment_id: &str,
        old: &Token,
        new: &Token,
        ended: &str,
    ) -> io::Result<Replaced> {
        let _lock = self.lock()?;
        let before = self.own_ways(environment_id)?;
        let goes: Vec<&Session> = { before.iter().flatten() }
            .filter(|way| way.token == *old)
            .collect();
        let mut failed = None;
        if !goes.is_empty() {
            failed = self.put_all(environment_id, &goes, new).err();
        }
        // It can fail in the middle, and also after the new file is in place.
        let now = self.own_ways(environment_id)?;
        let whole = now.iter().flatten().count() == now.len()
            && !now.iter().flatten().any(|way| way.token == *old);
        let renewed: Vec<Session> = { now.into_iter().flatten() }
            .filter(|way| way.token == *new)
            .collect();
        if let Some(error) = failed.filter(|_| renewed.is_empty()) {
            return Err(error);
        }
        if whole && !renewed.is_empty() {
            // Where it cannot be written the session stays listed among the server's clients.
            let mut all = self.replaced();
            all.entry(environment_id.to_owned())
                .or_default()
                .push(ended.to_owned());
            let _ = self.write_replaced(&all);
        }
        Ok(Replaced { renewed, whole })
    }

    fn put_all(&self, environment_id: &str, ways: &[&Session], new: &Token) -> io::Result<()> {
        let mut all = self.read()?;
        let mut changed = false;
        if let Some(entry) = all.of_mut(environment_id) {
            for (origin, token) in entry.tokens() {
                if !ways.iter().any(|way| way.origin == origin) {
                    continue;
                }
                if let Some(vault) = &self.vault {
                    // Never in the file in its stead, as in `renew`.
                    let account = account(environment_id, origin);
                    self.put(&**vault, &account, &new.0)?;
                    changed |= !std::mem::take(token).is_empty();
                } else {
                    token.clone_from(new);
                    changed = true;
                }
            }
        }
        if changed {
            self.write(&mut all, true)?;
        }
        Ok(())
    }

    fn replaced_file(&self) -> PathBuf {
        self.folder.join("replaced-sign-ins.json")
    }

    fn replaced(&self) -> Sessions {
        let bytes = bytes_of(&self.replaced_file()).ok().flatten();
        let kept = bytes.and_then(|bytes| serde_json::from_slice(&bytes).ok());
        kept.unwrap_or_default()
    }

    fn write_replaced(&self, all: &Sessions) -> io::Result<()> {
        let file = self.replaced_file();
        if all.is_empty() {
            return remove(&file);
        }
        let new = beside(&file, "new");
        remove(&new)?;
        write_private(&new, &serde_json::to_value(all)?)?;
        std::fs::rename(new, file)
    }

    /// The sessions of this app at the server that another one has replaced, and that were not
    /// ended yet.
    #[must_use]
    pub fn replaced_sign_ins(&self, environment_id: &str) -> Vec<String> {
        self.replaced().remove(environment_id).unwrap_or_default()
    }

    /// This one was ended.
    ///
    /// # Errors
    /// When it cannot be written: then it is ended once more later, which changes nothing.
    pub fn replaced_is_ended(&self, environment_id: &str, session_id: &str) -> io::Result<()> {
        let _lock = self.lock()?;
        let mut all = self.replaced();
        if let Some(sessions) = all.get_mut(environment_id) {
            sessions.retain(|one| one != session_id);
        }
        all.retain(|_, sessions| !sessions.is_empty());
        self.write_replaced(&all)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::with_vault;
    use super::*;

    fn session(origin: &str, token: &str) -> Session {
        Session {
            origin: origin.to_owned(),
            environment_id: "a".to_owned(),
            label: "a".to_owned(),
            token: token.into(),
        }
    }

    const LAN: &str = "http://192.0.2.1:3773";
    const NAME: &str = "https://a.example.org";
    const OTHER: &str = "http://192.0.2.7:3773";

    /// Two ways by one sign-in, and one by another.
    fn saved(store: &Store) {
        store.save(&session(LAN, "old")).expect("saved");
        for way in [session(NAME, "old"), session(OTHER, "another")] {
            assert_eq!(
                store.add_way(&way).expect("added"),
                super::super::Added::Saved
            );
        }
    }

    fn tokens(store: &Store) -> Vec<(String, String)> {
        let ways = store.own_ways("a").expect("the file");
        let mut all: Vec<_> = { ways.into_iter().flatten() }
            .map(|way| (way.origin, way.token.0))
            .collect();
        all.sort();
        all
    }

    fn expected(first: &str, second: &str) -> Vec<(String, String)> {
        let mut all = [(LAN, first), (NAME, second), (OTHER, "another")]
            .map(|(origin, token)| (origin.to_owned(), token.to_owned()));
        all.sort();
        all.to_vec()
    }

    #[test]
    fn every_way_by_the_old_sign_in_goes_by_the_new_one_and_no_other() {
        let folder = tempfile::tempdir().expect("a folder");
        let plain = Store::new(folder.path().join("app"));
        let (_home, vaulted, ..) = with_vault();
        for store in [plain, vaulted] {
            saved(&store);
            assert!(store.goes_by("a", &"old".into()));
            let done = store
                .replace_sign_in("a", &"old".into(), &"new".into(), "session-1")
                .expect("replaced");
            assert!(done.whole);
            assert_eq!(done.renewed.len(), 2);
            assert_eq!(tokens(&store), expected("new", "new"));
            assert!(!store.goes_by("a", &"old".into()));

            // Which to end is known after a restart, until it was.
            assert_eq!(store.replaced_sign_ins("a"), ["session-1"]);
            assert!(store.replaced_sign_ins("b").is_empty());
            store.replaced_is_ended("a", "session-1").expect("written");
            assert!(store.replaced_sign_ins("a").is_empty());
            assert!(!store.replaced_file().exists());

            // Somebody paired it anew meanwhile: that one stays.
            let late = store.replace_sign_in("a", &"old".into(), &"late".into(), "session-2");
            assert!(late.expect("nothing to do").renewed.is_empty());
            assert_eq!(tokens(&store), expected("new", "new"));
            assert!(store.replaced_sign_ins("a").is_empty());
        }
    }

    #[test]
    fn a_vault_that_says_no_changes_nothing_and_ends_nothing() {
        let (_home, store, _, vault) = with_vault();
        saved(&store);
        vault.refuse("set");
        let done = store.replace_sign_in("a", &"old".into(), &"new".into(), "session-1");
        assert!(done.is_err());
        vault.allow();
        assert_eq!(tokens(&store), expected("old", "old"));
        assert!(store.replaced_sign_ins("a").is_empty());
    }

    /// A way whose token is not to be had may go by the old one.
    #[test]
    fn a_way_that_cannot_be_read_keeps_the_old_session() {
        let (_home, store, _, vault) = with_vault();
        saved(&store);
        vault.entries.lock().unwrap().remove(&account("a", OTHER));
        let done = store
            .replace_sign_in("a", &"old".into(), &"new".into(), "session-1")
            .expect("replaced");
        assert_eq!((done.renewed.len(), done.whole), (2, false));
        assert!(store.replaced_sign_ins("a").is_empty());
    }
}
