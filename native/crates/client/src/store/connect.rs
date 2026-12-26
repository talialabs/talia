//! What Talia Connect keeps: this device's key and the account's sign-in, for each service apart.
//! One file beside the sessions, readable by its owner alone. Where the store has a Keychain, the
//! two secrets are there and the file has an empty one in their place, as with the sessions.
//!
//! The file names its Keychain entries itself, before they are made: `keychain-entries` belongs to
//! the sessions, and an older version of this app removes every entry there that no session names.
//!
//! A token that renews is good once, so whoever renews holds [`Store::hold_connect`] from before it
//! is read until the next one is written. That can take as long as the service does, and is another
//! lock than that of the sessions.
//!
//! A talia that may not use the Keychain (one that a person built, or whose signature could not be
//! checked) has the same folder. What is in the Keychain is there all the same, so it changes
//! nothing of it and has no account: [`Trouble::Elsewhere`].

use std::fs::TryLockError;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::{Store, beside, bytes_of, remove, write_private};

/// Between two looks whether the lock is free.
const LOOK: Duration = Duration::from_millis(20);

/// Why the sign-in or the key cannot be had. It says nothing of what they are.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Trouble {
    #[error("It is in the Keychain of the signed talia.")]
    Elsewhere,
    #[error("connect.json cannot be understood.")]
    Damaged,
    #[error("Another running talia is using it.")]
    Busy,
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// A sign-in that is kept, without what opens the account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Kept {
    /// Another one for each sign-in, so that another running app sees that it is a new one.
    pub(crate) id: String,
    #[serde(default)]
    pub(crate) user: Option<String>,
    #[serde(default)]
    pub(crate) identity: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct File {
    places: Vec<Of>,
}

/// What is kept for one service.
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Of {
    place: String,
    /// None: no key yet. Empty: in the Keychain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sign_in: Option<SignIn>,
    /// The Keychain did not give up the last sign-in: it is asked again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    left: bool,
}

impl Of {
    /// Whether something of it is in a Keychain.
    fn in_keychain(&self) -> bool {
        let key = self.key.as_ref().is_some_and(String::is_empty);
        let sign_in = { self.sign_in.as_ref() }.is_some_and(|it| it.secret.is_empty());
        key || sign_in || self.left
    }
}

#[derive(Serialize, Deserialize)]
struct SignIn {
    #[serde(flatten)]
    kept: Kept,
    /// Empty: in the Keychain.
    secret: String,
}

fn key_entry(place: &str) -> String {
    format!("talia-connect-key {place}")
}

fn sign_in_entry(place: &str) -> String {
    format!("talia-connect-sign-in {place}")
}

/// Held by one running app at a time.
pub(crate) struct Held {
    store: Store,
    _lock: std::fs::File,
}

impl Store {
    fn connect_file(&self) -> PathBuf {
        self.folder.join("connect.json")
    }

    fn read_connect(&self) -> Result<File, Trouble> {
        let Some(bytes) = bytes_of(&self.connect_file())? else {
            return Ok(File::default());
        };
        // Not the parser's words, which can hold a piece of the file.
        serde_json::from_slice(&bytes).map_err(|_| Trouble::Damaged)
    }

    /// The place as it is kept, for a store that may have all of it.
    fn read_place(&self, place: &str) -> Result<Option<Of>, Trouble> {
        let mut places = self.read_connect()?.places.into_iter();
        let found = places.find(|of| of.place == place);
        if self.vault.is_none() && found.as_ref().is_some_and(Of::in_keychain) {
            return Err(Trouble::Elsewhere);
        }
        Ok(found)
    }

    /// Whether somebody could sign in at `place`. A damaged file is replaced then.
    pub(crate) fn connect_usable(&self, place: &str) -> Result<(), Trouble> {
        match self.read_place(place) {
            Ok(_) | Err(Trouble::Damaged) => Ok(()),
            Err(trouble) => Err(trouble),
        }
    }

    /// Who is signed in at `place`. Asks no Keychain.
    pub(crate) fn connect_sign_in(&self, place: &str) -> Result<Option<Kept>, Trouble> {
        let found = self.read_place(place)?;
        Ok(found.and_then(|of| of.sign_in).map(|sign_in| sign_in.kept))
    }

    /// Waits until no other running app renews or changes the sign-in, and [`Trouble::Busy`] when
    /// that takes longer than `patience`: the other one may be waiting for an answer to a question
    /// of the Keychain that nobody sees.
    pub(crate) fn hold_connect(&self, patience: Duration) -> Result<Held, Trouble> {
        self.make_folder()?;
        let mut options = std::fs::File::options();
        options.create(true).truncate(false).write(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let file = options.open(self.folder.join("connect.lock"))?;
        let since = Instant::now();
        while let Err(error) = file.try_lock() {
            match error {
                TryLockError::WouldBlock if since.elapsed() >= patience => {
                    return Err(Trouble::Busy);
                }
                TryLockError::WouldBlock => std::thread::sleep(LOOK),
                // Where there are no locks it goes on without one, as the sessions do.
                TryLockError::Error(_) => break,
            }
        }
        Ok(Held {
            store: self.clone(),
            _lock: file,
        })
    }
}

impl Held {
    fn write(&self, file: &File) -> io::Result<()> {
        let to = self.store.connect_file();
        let new = beside(&to, "new");
        // What an interrupted write left.
        remove(&new)?;
        write_private(&new, &serde_json::to_value(file)?)?;
        std::fs::rename(new, to)
    }

    /// The file and where in it `place` is, which it then has. Every change begins here, so none is
    /// made to what is in a Keychain that this app may not use.
    fn at(&self, place: &str) -> Result<(File, usize), Trouble> {
        self.store.read_place(place)?;
        let mut file = self.store.read_connect()?;
        let found = file.places.iter().position(|of| of.place == place);
        let at = found.unwrap_or_else(|| {
            file.places.push(Of {
                place: place.to_owned(),
                ..Of::default()
            });
            file.places.len() - 1
        });
        Ok((file, at))
    }

    /// What was put in the file or, where that is empty, in the Keychain. None when it is in
    /// neither any more.
    fn secret(&self, inline: String, entry: &str) -> Result<Option<String>, Trouble> {
        if !inline.is_empty() {
            return Ok(Some(inline));
        }
        let vault = self.store.vault.as_ref().ok_or(Trouble::Elsewhere)?;
        Ok(vault.get(entry)?.filter(|secret| !secret.is_empty()))
    }

    /// This device's key for `place`, made the first time it is asked for.
    pub(crate) fn key(
        &self,
        place: &str,
        make: impl FnOnce() -> io::Result<String>,
    ) -> Result<String, Trouble> {
        let (mut file, at) = self.at(place)?;
        let entry = key_entry(place);
        if let Some(inline) = file.places[at].key.clone()
            && let Some(key) = self.secret(inline, &entry)?
        {
            return Ok(key);
        }
        let key = make()?;
        let vault = self.store.vault.as_ref();
        let inline = if vault.is_some() { "" } else { key.as_str() };
        file.places[at].key = Some(inline.to_owned());
        self.write(&file)?;
        if let Some(vault) = vault {
            vault.set(&entry, &key)?;
        }
        Ok(key)
    }

    /// The sign-in with what opens the account.
    pub(crate) fn tokens(&self, place: &str) -> Result<Option<(Kept, String)>, Trouble> {
        let (mut file, at) = self.at(place)?;
        let Some(sign_in) = file.places[at].sign_in.take() else {
            return Ok(None);
        };
        let secret = self.secret(sign_in.secret, &sign_in_entry(place))?;
        Ok(secret.map(|secret| (sign_in.kept, secret)))
    }

    /// Keeps a sign-in, or the next tokens of the one that is kept.
    ///
    /// The place of a file that cannot be understood is taken: it is of no more use, and may hold
    /// a sign-in that nobody could end.
    pub(crate) fn keep(&self, place: &str, kept: &Kept, secret: &str) -> Result<(), Trouble> {
        let found = match self.at(place) {
            Err(Trouble::Damaged) => {
                remove(&self.store.connect_file())?;
                self.at(place)
            }
            found => found,
        };
        let (mut file, at) = found?;
        let vault = self.store.vault.as_ref();
        let inline = if vault.is_some() { "" } else { secret };
        file.places[at].sign_in = Some(SignIn {
            kept: kept.clone(),
            secret: inline.to_owned(),
        });
        file.places[at].left = false;
        self.write(&file)?;
        if let Some(vault) = vault {
            vault.set(&sign_in_entry(place), secret)?;
        }
        Ok(())
    }

    /// Forgets the sign-in at `place`, and not the key: a machine that approved this device knows
    /// it again. When the Keychain does not give the tokens up, nobody is signed in all the same,
    /// and [`Held::clear`] tries it again.
    pub(crate) fn forget(&self, place: &str) -> Result<(), Trouble> {
        let (mut file, at) = self.at(place)?;
        let of = &mut file.places[at];
        let had = of.sign_in.take().is_some() || of.left;
        if !had {
            return Ok(());
        }
        of.left = self.store.vault.is_some();
        self.write(&file)?;
        self.clear(place)
    }

    /// Removes what [`Held::forget`] had to leave.
    pub(crate) fn clear(&self, place: &str) -> Result<(), Trouble> {
        remove(&beside(&self.store.connect_file(), "new"))?;
        let (mut file, at) = self.at(place)?;
        let of = &mut file.places[at];
        if !of.left || of.sign_in.is_some() {
            return Ok(());
        }
        let Some(vault) = &self.store.vault else {
            return Ok(());
        };
        if vault.delete(&sign_in_entry(place))? {
            of.left = false;
            self.write(&file)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    use super::super::Vault;
    use super::*;

    /// A Keychain of a test's own, which can be locked.
    #[derive(Debug, Default)]
    struct Ring {
        entries: Mutex<BTreeMap<String, String>>,
        locked: std::sync::atomic::AtomicBool,
    }

    impl Ring {
        fn open(&self) -> io::Result<std::sync::MutexGuard<'_, BTreeMap<String, String>>> {
            if self.locked.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(io::Error::other("locked"));
            }
            Ok(self.entries.lock().expect("the entries"))
        }

        fn lock(&self, locked: bool) {
            self.locked
                .store(locked, std::sync::atomic::Ordering::SeqCst);
        }
    }

    impl Vault for Ring {
        fn get(&self, account: &str) -> io::Result<Option<String>> {
            Ok(self.open()?.get(account).cloned())
        }

        fn set(&self, account: &str, token: &str) -> io::Result<()> {
            self.open()?.insert(account.to_owned(), token.to_owned());
            Ok(())
        }

        fn delete(&self, account: &str) -> io::Result<bool> {
            self.open()?.remove(account);
            Ok(true)
        }
    }

    const PLACE: &str = "https://relay.example.org https://clerk.example.org client";

    fn kept(id: &str) -> Kept {
        Kept {
            id: id.to_owned(),
            user: Some("user_1".to_owned()),
            identity: None,
        }
    }

    fn text(store: &Store) -> String {
        std::fs::read_to_string(store.connect_file()).expect("the file")
    }

    #[test]
    fn a_sign_in_and_the_key_are_kept_for_their_owner_and_their_service() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        assert_eq!(store.connect_sign_in(PLACE).expect("none"), None);
        let held = store.hold_connect(Duration::ZERO).expect("the lock");
        let made = held.key(PLACE, || Ok("made-up key".to_owned()));
        assert_eq!(made.expect("a key"), "made-up key");
        let again = held.key(PLACE, || panic!("there is one"));
        assert_eq!(again.expect("the same"), "made-up key");
        held.keep(PLACE, &kept("a"), "made-up tokens")
            .expect("kept");
        assert_eq!(store.connect_sign_in(PLACE).expect("it"), Some(kept("a")));
        let tokens = held.tokens(PLACE).expect("read").expect("it");
        assert_eq!(tokens, (kept("a"), "made-up tokens".to_owned()));
        assert_eq!(store.connect_sign_in("elsewhere").expect("none"), None);
        let other = held.key("elsewhere", || Ok("another".to_owned()));
        assert_eq!(other.expect("a key"), "another");
        #[cfg(unix)]
        for name in ["connect.json", "connect.lock"] {
            use std::os::unix::fs::PermissionsExt as _;
            let file = std::fs::metadata(store.folder.join(name)).expect("a file");
            assert_eq!(file.permissions().mode() & 0o777, 0o600, "{name}");
        }

        held.forget(PLACE).expect("forgotten");
        assert_eq!(held.tokens(PLACE).expect("read"), None);
        assert!(!text(&store).contains("made-up tokens"));
        let still = held.key(PLACE, || panic!("the key stays"));
        assert_eq!(still.expect("the same"), "made-up key");
    }

    #[test]
    fn with_a_keychain_the_file_has_no_secret() {
        let folder = tempfile::tempdir().expect("a folder");
        let ring = Arc::new(Ring::default());
        let plain = Store::new(folder.path());
        let store = plain.clone().kept_in(ring.clone());
        let held = store.hold_connect(Duration::ZERO).expect("the lock");
        held.key(PLACE, || Ok("made-up key".to_owned()))
            .expect("a key");
        held.keep(PLACE, &kept("a"), "made-up tokens")
            .expect("kept");
        assert!(!text(&store).contains("made-up"));
        let tokens = held.tokens(PLACE).expect("read").expect("it");
        assert_eq!(tokens.1, "made-up tokens");
        // The sessions are put in order without taking these for something left over.
        store.settle().expect("settled");
        assert_eq!(ring.open().expect("open").len(), 2);

        ring.lock(true);
        assert!(held.tokens(PLACE).is_err());
        assert!(
            held.key(PLACE, || panic!("it is there, only locked"))
                .is_err()
        );
        assert!(held.forget(PLACE).is_err());
        assert_eq!(store.connect_sign_in(PLACE).expect("nobody"), None);
        ring.lock(false);
        held.clear(PLACE).expect("cleared");
        let left: Vec<_> = ring.open().expect("open").keys().cloned().collect();
        assert_eq!(left, [key_entry(PLACE)]);
        drop(held);
    }

    #[test]
    fn an_app_without_the_keychain_loses_nothing_of_one_that_has_it() {
        let folder = tempfile::tempdir().expect("a folder");
        let ring = Arc::new(Ring::default());
        let plain = Store::new(folder.path());
        let signed = plain.clone().kept_in(ring.clone());
        let look = || (text(&signed), ring.open().expect("open").clone());
        // Nobody is the same in both: signed in, signed out with the key left, and signed out
        // while the Keychain was locked.
        for step in 0..3 {
            let held = signed.hold_connect(Duration::ZERO).expect("the lock");
            match step {
                0 => {
                    held.key(PLACE, || Ok("made-up key".to_owned()))
                        .expect("a key");
                    held.keep(PLACE, &kept("a"), "made-up tokens")
                        .expect("kept");
                }
                1 => {
                    ring.lock(true);
                    held.forget(PLACE).expect_err("locked");
                    ring.lock(false);
                }
                _ => held.clear(PLACE).expect("cleared"),
            }
            drop(held);
            let before = look();
            let elsewhere =
                |trouble: Trouble| assert!(matches!(trouble, Trouble::Elsewhere), "{trouble}");
            elsewhere(plain.connect_sign_in(PLACE).expect_err("elsewhere"));
            elsewhere(plain.connect_usable(PLACE).expect_err("elsewhere"));
            let held = plain.hold_connect(Duration::ZERO).expect("the lock");
            elsewhere(held.tokens(PLACE).expect_err("elsewhere"));
            elsewhere(held.key(PLACE, || panic!("it has one")).expect_err("it"));
            elsewhere(held.keep(PLACE, &kept("b"), "others").expect_err("it"));
            elsewhere(held.forget(PLACE).expect_err("elsewhere"));
            elsewhere(held.clear(PLACE).expect_err("elsewhere"));
            assert_eq!(look(), before);
            // Another service has nothing there.
            held.key("elsewhere", || Ok("another".to_owned()))
                .expect("a key");
            held.keep("elsewhere", &kept("c"), "its own").expect("kept");
            held.forget("elsewhere").expect("forgotten");
        }
        let held = signed.hold_connect(Duration::ZERO).expect("the lock");
        let key = held.key(PLACE, || panic!("it is there"));
        assert_eq!(key.expect("the same"), "made-up key");
    }

    #[test]
    fn a_damaged_file_is_said_without_what_it_holds_and_replaced_by_a_sign_in() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path());
        std::fs::write(store.connect_file(), "{\"places\": \"made-up token\"}").expect("a file");
        let error = store.connect_sign_in(PLACE).expect_err("damaged");
        assert_eq!(error.to_string(), "connect.json cannot be understood.");
        let held = store.hold_connect(Duration::ZERO).expect("the lock");
        assert!(held.key(PLACE, || Ok("key".to_owned())).is_err());
        held.keep(PLACE, &kept("a"), "tokens").expect("kept");
        assert_eq!(store.connect_sign_in(PLACE).expect("it"), Some(kept("a")));
    }

    #[test]
    fn one_running_app_renews_at_a_time() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path());
        let held = store.hold_connect(Duration::ZERO).expect("the lock");
        let busy = store.hold_connect(Duration::ZERO).err();
        assert!(matches!(busy, Some(Trouble::Busy)));
        let other = store.clone();
        let waiting = std::thread::spawn(move || {
            let held = other.hold_connect(Duration::from_secs(20));
            held.expect("the lock").tokens(PLACE).expect("read")
        });
        held.keep(PLACE, &kept("a"), "the next tokens")
            .expect("kept");
        drop(held);
        let read = waiting.join().expect("the other").expect("a sign-in");
        assert_eq!(read.1, "the next tokens");
    }
}
