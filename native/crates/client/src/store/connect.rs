//! What Talia Connect keeps: the account's sign-in, for each service apart, and this device's key,
//! which is one for all of them. Two files beside the sessions, readable by their owner alone. Where
//! the store has a Keychain, the secrets are there and the files have an empty one in their place, as
//! with the sessions.
//!
//! The key opens the servers that were paired by their address, too, and those have nothing to do
//! with a service. So it is in a file of its own, which neither another service, nor a sign-out here,
//! nor a damaged `connect.json` changes. Only when this app was signed out from another device is it
//! removed ([`Held::forget_key`]), and those servers have to be paired again. An app from before had a key for each service in
//! `connect.json`: the one of the service in use is taken over, and stays there for that app.
//!
//! With the sign-in, and as it, are kept the sessions that machines of the account go on with while the
//! account service is out ([`Lasting`]). They go with it.
//!
//! The files name their Keychain entries themselves, before they are made: `keychain-entries` belongs to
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
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::{Store, Token, beside, bytes_of, remove, write_private};
use crate::time::Millis;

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
    /// The Keychain itself: it was refused, is locked, or cannot be reached.
    #[error(transparent)]
    Keychain(io::Error),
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
    /// Only an app from before writes it. Empty: in the Keychain.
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
    /// [`AllLasting`], as text. Empty: in the Keychain. An app from before drops it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sessions: Option<String>,
}

/// A session with a machine of the account that this device may still go on with while the account
/// service is out. It opens the machine only together with this device's key.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Lasting {
    pub(crate) environment_id: String,
    /// It is sent nowhere else.
    pub(crate) origin: String,
    /// The account gave that address: it is the machine's tunnel. Otherwise the machine told it. After a
    /// start of the app nothing else says where the tunnel is while the service is out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) of_account: bool,
    /// The thumbprint of the key that it is bound to.
    pub(crate) key: String,
    #[serde(serialize_with = "as_text")]
    pub(crate) token: Token,
    pub(crate) until: Millis,
}

fn as_text<S: serde::Serializer>(token: &Token, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&token.0)
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AllLasting {
    /// With which sign-in they came: the Keychain can have those of the one before.
    sign_in: String,
    sessions: Vec<Lasting>,
}

/// This device's key, as the file has it.
#[derive(Serialize, Deserialize)]
struct Device {
    /// Empty: in the Keychain.
    key: String,
}

const KEY_ENTRY: &str = "talia-device-key";

/// Where an app from before has the key of one service.
fn key_entry(place: &str) -> String {
    format!("talia-connect-key {place}")
}

fn sign_in_entry(place: &str) -> String {
    format!("talia-connect-sign-in {place}")
}

fn lasting_entry(place: &str) -> String {
    format!("talia-connect-sessions {place}")
}

fn put(to: &Path, value: &serde_json::Value) -> io::Result<()> {
    let new = beside(to, "new");
    // What an interrupted write left.
    remove(&new)?;
    write_private(&new, value)?;
    std::fs::rename(new, to)
}

/// Held by one running app at a time.
pub(crate) struct Held {
    store: Store,
    _lock: Lock,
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

    fn key_file(&self) -> PathBuf {
        self.folder.join("device-key.json")
    }

    /// The key as the file has it. One that cannot be understood holds none that could be used.
    fn read_key(&self) -> io::Result<Option<String>> {
        let bytes = bytes_of(&self.key_file())?;
        let read = bytes.and_then(|bytes| serde_json::from_slice::<Device>(&bytes).ok());
        Ok(read.map(|device| device.key))
    }

    /// The keys that an app from before had, with their services: that of `place` first.
    fn keys_before(&self, place: &str) -> Result<Vec<(String, String)>, Trouble> {
        let mut places = self.read_connect()?.places;
        places.sort_by_key(|of| of.place != place);
        let keys = places.into_iter();
        Ok(keys.filter_map(|of| Some((of.place, of.key?))).collect())
    }

    /// Whether this device's key is in a Keychain that this app may not use. It makes no other then.
    fn key_is_elsewhere(&self, place: &str) -> Result<bool, Trouble> {
        if self.vault.is_some() {
            return Ok(false);
        }
        if let Some(key) = self.read_key()? {
            return Ok(key.is_empty());
        }
        let before = self.keys_before(place)?;
        let own = { before.first() }.is_some_and(|(at, key)| at == place && !key.is_empty());
        Ok(!own && before.iter().any(|(_, key)| key.is_empty()))
    }

    /// The place as it is kept, for a store that may have all of it.
    fn read_place(&self, place: &str) -> Result<Option<Of>, Trouble> {
        if self.key_is_elsewhere(place)? {
            return Err(Trouble::Elsewhere);
        }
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

    /// What was put in the file or, where that is empty, in the Keychain. None when it is in
    /// neither any more.
    fn secret(&self, inline: String, entry: &str) -> Result<Option<String>, Trouble> {
        if !inline.is_empty() {
            return Ok(Some(inline));
        }
        let vault = self.vault.as_ref().ok_or(Trouble::Elsewhere)?;
        let secret = vault.get(entry).map_err(Trouble::Keychain)?;
        Ok(secret.filter(|secret| !secret.is_empty()))
    }

    /// The sessions that were kept with the sign-in called `sign_in`.
    pub(crate) fn lasting(&self, place: &str, sign_in: &str) -> Result<Vec<Lasting>, Trouble> {
        let kept = self.read_place(place)?.and_then(|of| of.sign_in);
        let inline = kept
            .filter(|kept| kept.kept.id == sign_in)
            .and_then(|kept| kept.sessions);
        let Some(inline) = inline else {
            return Ok(Vec::new());
        };
        let text = self.secret(inline, &lasting_entry(place))?;
        let all = text.and_then(|text| serde_json::from_str::<AllLasting>(&text).ok());
        let all = all.filter(|all| all.sign_in == sign_in);
        Ok(all.map_or_else(Vec::new, |all| all.sessions))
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
            _lock: Lock(file),
        })
    }
}

/// Given back by hand: a process that is being started holds a copy of the file until it has begun,
/// and with it the lock.
struct Lock(std::fs::File);

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

impl Held {
    fn write(&self, file: &File) -> io::Result<()> {
        put(&self.store.connect_file(), &serde_json::to_value(file)?)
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

    fn secret(&self, inline: String, entry: &str) -> Result<Option<String>, Trouble> {
        self.store.secret(inline, entry)
    }

    /// This device's key, made the first time it is asked for: never while there is one, also where
    /// that is the key an app from before had for a service. That of `place` is the first of those.
    pub(crate) fn key(
        &self,
        place: &str,
        make: impl FnOnce() -> io::Result<String>,
    ) -> Result<String, Trouble> {
        if self.store.key_is_elsewhere(place)? {
            return Err(Trouble::Elsewhere);
        }
        let named = self.store.read_key()?;
        if let Some(key) = named.clone().filter(|key| !key.is_empty()) {
            return Ok(key);
        }
        let vault = self.store.vault.as_ref();
        // Also where no file says that it is there.
        if vault.is_some()
            && let Some(key) = self.secret(String::new(), KEY_ENTRY)?
        {
            if named.is_none() {
                self.name_key("")?;
            }
            return Ok(key);
        }
        let (mut before, damaged) = match self.store.keys_before(place) {
            Ok(before) => (before, None),
            Err(Trouble::Damaged) => (Vec::new(), Some(Trouble::Damaged)),
            Err(trouble) => return Err(trouble),
        };
        if vault.is_none() && before.iter().any(|(_, key)| key.is_empty()) {
            // The first is of `place`. The signed talia has one as well, and says which it is.
            return Ok(before.swap_remove(0).1);
        }
        if vault.is_some() && before.first().is_none_or(|(at, _)| at != place) {
            before.insert(0, (place.to_owned(), String::new()));
        }
        let mut found = None;
        for (at, inline) in before {
            found = self.secret(inline, &key_entry(&at))?;
            if found.is_some() {
                break;
            }
        }
        let key = match (found, damaged) {
            (Some(key), _) => key,
            // It may have been in there.
            (None, Some(damaged)) => return Err(damaged),
            (None, None) => make()?,
        };
        self.name_key(if vault.is_some() { "" } else { &key })?;
        if let Some(vault) = vault {
            vault.set(KEY_ENTRY, &key)?;
        }
        Ok(key)
    }

    /// Forgets this device's key, if it is still this one: nothing takes it any more. The copies that
    /// an app from before left are the same one, and would be taken over again.
    pub(crate) fn forget_key(&self, place: &str, key: &str) -> Result<(), Trouble> {
        if self.store.key_is_elsewhere(place)? {
            return Err(Trouble::Elsewhere);
        }
        let mut file = match self.store.read_connect() {
            // `keep` replaces one that cannot be understood.
            Err(Trouble::Damaged) => File::default(),
            file => file?,
        };
        let mut left = false;
        if let Some(vault) = &self.store.vault {
            let entries = { file.places.iter() }.map(|of| key_entry(&of.place));
            for entry in entries.chain([key_entry(place), KEY_ENTRY.to_owned()]) {
                if vault.get(&entry)?.as_deref() == Some(key) {
                    left |= !vault.delete(&entry)?;
                }
            }
        }
        let mut changed = false;
        for of in &mut file.places {
            if of.key.as_deref() == Some(key) {
                of.key = None;
                changed = true;
            }
        }
        if changed {
            self.write(&file)?;
        }
        if self.store.read_key()?.as_deref() == Some(key) {
            remove(&self.store.key_file())?;
        }
        if left {
            return Err(io::Error::other("the Keychain cannot be reached.").into());
        }
        Ok(())
    }

    fn name_key(&self, inline: &str) -> io::Result<()> {
        let key = inline.to_owned();
        put(
            &self.store.key_file(),
            &serde_json::to_value(Device { key })?,
        )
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
        let before = file.places[at].sign_in.take();
        let before = before.filter(|before| before.kept.id == kept.id);
        let is_new = before.is_none();
        file.places[at].sign_in = Some(SignIn {
            kept: kept.clone(),
            secret: inline.to_owned(),
            sessions: before.and_then(|before| before.sessions),
        });
        file.places[at].left = false;
        self.write(&file)?;
        if let Some(vault) = vault {
            vault.set(&sign_in_entry(place), secret)?;
            if is_new {
                // One that stays names the sign-in that it was for, and is not used.
                let _ = vault.delete(&lasting_entry(place));
            }
        }
        Ok(())
    }

    /// Keeps these instead of those there are, unless that sign-in is over.
    pub(crate) fn keep_lasting(
        &self,
        place: &str,
        sign_in: &str,
        all: &[Lasting],
    ) -> Result<(), Trouble> {
        let (mut file, at) = self.at(place)?;
        let now = file.places[at].sign_in.as_mut();
        let Some(now) = now.filter(|now| now.kept.id == sign_in) else {
            return Ok(());
        };
        let (vault, entry) = (self.store.vault.as_ref(), lasting_entry(place));
        if all.is_empty() {
            if let Some(vault) = vault
                && !vault.delete(&entry).map_err(Trouble::Keychain)?
            {
                let error = io::Error::other("the Keychain cannot be reached.");
                return Err(Trouble::Keychain(error));
            }
            now.sessions = None;
            return Ok(self.write(&file)?);
        }
        let all = AllLasting {
            sign_in: sign_in.to_owned(),
            sessions: all.to_vec(),
        };
        let text = talia_json::stringify(&serde_json::to_value(all).map_err(io::Error::from)?);
        let inline = if vault.is_some() { "" } else { &*text };
        now.sessions = Some(inline.to_owned());
        self.write(&file)?;
        if let Some(vault) = vault {
            vault.set(&entry, &text).map_err(Trouble::Keychain)?;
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
        let tokens = vault.delete(&sign_in_entry(place))?;
        // This one also where the first stays.
        if vault.delete(&lasting_entry(place))? && tokens {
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
        let other = held.key("elsewhere", || panic!("one for all of them"));
        assert_eq!(other.expect("a key"), "made-up key");
        #[cfg(unix)]
        for name in ["connect.json", "connect.lock", "device-key.json"] {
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
    fn a_key_that_is_forgotten_is_nowhere_any_more() {
        for keychain in [false, true] {
            let folder = tempfile::tempdir().expect("a folder");
            let ring = Arc::new(Ring::default());
            let mut store = Store::new(folder.path());
            if keychain {
                store = store.kept_in(ring.clone());
            }
            // As an app from before left it: a key for each service.
            let inline = |key: &str| Some(if keychain { "" } else { key }.to_owned());
            let places = [(PLACE, "made-up key"), ("elsewhere", "made-up other")];
            let of = |(place, key): (&str, &str)| Of {
                place: place.to_owned(),
                key: inline(key),
                ..Of::default()
            };
            let held = store.hold_connect(Duration::ZERO).expect("the lock");
            let file = File {
                places: places.map(of).into(),
            };
            held.write(&file).expect("written");
            for (place, key) in places {
                ring.set(&key_entry(place), key).expect("set");
            }
            let key = held.key(PLACE, || panic!("it is taken over"));
            assert_eq!(key.expect("a key"), "made-up key");

            held.forget_key(PLACE, "another").expect("nothing to do");
            let key = held.key(PLACE, || panic!("it is there"));
            assert_eq!(key.expect("a key"), "made-up key");
            held.forget_key(PLACE, "made-up key").expect("forgotten");
            assert!(!text(&store).contains("made-up key"));
            if keychain {
                let entries = ring.open().expect("open");
                assert!(entries.values().all(|key| key != "made-up key"));
            }
            // The other service's is another one, as it was.
            let key = held.key(PLACE, || panic!("there is one left"));
            assert_eq!(key.expect("a key"), "made-up other");
            held.forget_key(PLACE, "made-up other").expect("forgotten");
            let key = held.key(PLACE, || Ok("made-up new".to_owned()));
            assert_eq!(key.expect("a key"), "made-up new");
        }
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
        let file = std::fs::read_to_string(store.key_file()).expect("the file");
        assert_eq!(file, r#"{"key":""}"#);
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
        assert_eq!(left, [KEY_ENTRY]);
        drop(held);
    }

    fn lasting(machine: &str) -> Lasting {
        Lasting {
            environment_id: machine.to_owned(),
            origin: "http://192.0.2.10:4773".to_owned(),
            of_account: false,
            key: "a thumbprint".to_owned(),
            token: "made-up session".into(),
            until: 1,
        }
    }

    #[test]
    fn a_session_that_an_older_app_kept_is_of_an_address_that_the_machine_told() {
        let text = serde_json::to_string(&lasting("one")).expect("text");
        assert!(!text.contains("ofAccount"), "{text}");
        assert!(serde_json::from_str::<Lasting>(&text).expect("read") == lasting("one"));
        let tunnel = Lasting {
            of_account: true,
            ..lasting("one")
        };
        let text = serde_json::to_string(&tunnel).expect("text");
        assert!(serde_json::from_str::<Lasting>(&text).expect("read") == tunnel);
    }

    /// In the file only where the sign-in is there, too.
    #[test]
    fn the_sessions_for_an_outage_lie_with_the_sign_in_and_go_with_it() {
        for keychain in [false, true] {
            let folder = tempfile::tempdir().expect("a folder");
            let ring = Arc::new(Ring::default());
            let mut store = Store::new(folder.path());
            if keychain {
                store = store.kept_in(ring.clone());
            }
            let held = store.hold_connect(Duration::ZERO).expect("the lock");
            let count = |id: &str| store.lasting(PLACE, id).expect("read").len();
            let is_kept = || {
                let entries = ring.open().expect("open");
                let is_in_ring = entries.values().any(|one| one.contains("made-up session"));
                assert!(!is_in_ring || keychain);
                let is_in_file = text(&store).contains("made-up session");
                assert!(!is_in_file || !keychain);
                is_in_ring || is_in_file
            };
            // Nobody is signed in.
            held.keep_lasting(PLACE, "a", &[lasting("one")])
                .expect("nothing to do");
            assert_eq!(count("a"), 0);
            held.keep(PLACE, &kept("a"), "tokens").expect("kept");
            assert!(!is_kept());
            let two = [lasting("one"), lasting("two")];
            held.keep_lasting(PLACE, "a", &two).expect("kept");
            assert!(is_kept());
            assert!(store.lasting(PLACE, "a").expect("read") == two);
            // The next tokens of the same sign-in leave them, and another sign-in has none of them.
            held.keep(PLACE, &kept("a"), "the next").expect("kept");
            assert_eq!((count("a"), count("b")), (2, 0));
            held.keep_lasting(PLACE, "b", &[]).expect("nothing to do");
            assert_eq!(count("a"), 2);
            held.keep_lasting(PLACE, "a", &[]).expect("forgotten");
            assert!(!is_kept() && count("a") == 0);

            held.keep_lasting(PLACE, "a", &two).expect("kept");
            held.keep(PLACE, &kept("b"), "others").expect("kept");
            assert!(!is_kept() && count("b") == 0);
            held.keep_lasting(PLACE, "b", &two).expect("kept");
            held.forget(PLACE).expect("forgotten");
            assert!(!is_kept() && count("b") == 0);
        }
    }

    #[test]
    fn a_locked_keychain_gives_up_the_sessions_for_an_outage_later() {
        let folder = tempfile::tempdir().expect("a folder");
        let ring = Arc::new(Ring::default());
        let store = Store::new(folder.path()).kept_in(ring.clone());
        let held = store.hold_connect(Duration::ZERO).expect("the lock");
        held.keep(PLACE, &kept("a"), "tokens").expect("kept");
        held.keep_lasting(PLACE, "a", &[lasting("one")])
            .expect("kept");
        ring.lock(true);
        assert!(store.lasting(PLACE, "a").is_err());
        assert!(held.forget(PLACE).is_err());
        assert!(store.lasting(PLACE, "a").expect("nobody").is_empty());
        ring.lock(false);
        held.clear(PLACE).expect("cleared");
        assert!(ring.open().expect("open").is_empty());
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
            // Nor is another key made for another service.
            elsewhere(plain.connect_usable("elsewhere").expect_err("no key"));
            elsewhere({ held.key("elsewhere", || panic!("there is one")) }.expect_err("it"));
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

    /// A process that is being started has a copy of the file until it has begun.
    #[test]
    fn a_copy_of_the_lock_keeps_nobody_out_once_it_is_let_go() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path());
        let held = store.hold_connect(Duration::ZERO).expect("the lock");
        let Held {
            _lock: Lock(file), ..
        } = &held;
        let _copy = file.try_clone().expect("a copy");
        drop(held);
        store.hold_connect(Duration::ZERO).expect("free again");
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

    /// The files as an app from before left them, whose code for them was this one's: a key for each
    /// service, and a sign-in at one.
    fn from_before(store: &Store, keys: &[(&str, &str)]) -> String {
        let has_ring = store.vault.is_some();
        let places = keys.iter().map(|(place, key)| {
            if let Some(vault) = &store.vault {
                vault.set(&key_entry(place), key).expect("kept");
            }
            Of {
                place: (*place).to_owned(),
                key: Some(if has_ring { "" } else { key }.to_owned()),
                ..Of::default()
            }
        });
        let file = File {
            places: places.collect(),
        };
        store.make_folder().expect("a folder");
        let value = serde_json::to_value(file).expect("JSON");
        put(&store.connect_file(), &value).expect("written");
        let held = store.hold_connect(Duration::ZERO).expect("the lock");
        held.keep(PLACE, &kept("a"), "made-up tokens")
            .expect("signed in");
        text(store)
    }

    #[test]
    fn the_key_of_an_app_from_before_is_taken_over_and_stays_there_for_it() {
        for with_ring in [false, true] {
            let folder = tempfile::tempdir().expect("a folder");
            let mut store = Store::new(folder.path());
            if with_ring {
                store = store.kept_in(Arc::new(Ring::default()));
            }
            let before = from_before(&store, &[("another", "its key"), (PLACE, "the key")]);
            let held = store.hold_connect(Duration::ZERO).expect("the lock");
            for place in [PLACE, "another", "a new one"] {
                let key = held.key(place, || panic!("there is one"));
                assert_eq!(key.expect("it"), "the key", "{place}");
            }
            // An app from before finds its keys and its sign-in as it left them.
            assert_eq!(text(&store), before);
            for (place, key) in [("another", "its key"), (PLACE, "the key")] {
                let inline = if with_ring { "" } else { key }.to_owned();
                let found = held.secret(inline, &key_entry(place)).expect("read");
                assert_eq!(found.as_deref(), Some(key));
            }
            let tokens = held.tokens(PLACE).expect("read").expect("it");
            assert_eq!(tokens.1, "made-up tokens");
        }
        // Where the service in use had none, that of another is this device's all the same.
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path());
        from_before(&store, &[("another", "its key")]);
        let held = store.hold_connect(Duration::ZERO).expect("the lock");
        let key = held.key(PLACE, || panic!("there is one"));
        assert_eq!(key.expect("it"), "its key");
    }

    /// One that the Keychain does not give now is no reason to make another.
    #[test]
    fn no_key_is_made_while_that_of_before_cannot_be_read() {
        let folder = tempfile::tempdir().expect("a folder");
        let ring = Arc::new(Ring::default());
        let store = Store::new(folder.path()).kept_in(ring.clone());
        from_before(&store, &[(PLACE, "the key")]);
        let held = store.hold_connect(Duration::ZERO).expect("the lock");
        ring.lock(true);
        assert!(held.key(PLACE, || panic!("there is one")).is_err());
        assert!(!store.key_file().exists());
        ring.lock(false);
        let key = held.key(PLACE, || panic!("there is one"));
        assert_eq!(key.expect("it"), "the key");
    }

    #[test]
    fn two_apps_that_start_at_once_make_one_key() {
        let folder = tempfile::tempdir().expect("a folder");
        let start = Arc::new(std::sync::Barrier::new(2));
        let apps = ["one", "two"].map(|name| {
            let (store, start) = (Store::new(folder.path()), Arc::clone(&start));
            std::thread::spawn(move || {
                start.wait();
                let held = store.hold_connect(Duration::from_secs(20));
                let key = held.expect("the lock").key(PLACE, || Ok(name.to_owned()));
                key.expect("a key")
            })
        });
        let [one, two] = apps.map(|app| app.join().expect("a key"));
        assert_eq!(one, two);
    }

    #[test]
    fn a_sign_in_in_the_place_of_a_damaged_file_and_a_sign_out_leave_the_key() {
        for with_ring in [false, true] {
            let folder = tempfile::tempdir().expect("a folder");
            let mut store = Store::new(folder.path());
            if with_ring {
                store = store.kept_in(Arc::new(Ring::default()));
            }
            let held = store.hold_connect(Duration::ZERO).expect("the lock");
            held.key(PLACE, || Ok("the key".to_owned())).expect("a key");
            let is_there = || {
                let key = held.key(PLACE, || panic!("there is one"));
                assert_eq!(key.expect("it"), "the key");
            };
            std::fs::write(store.connect_file(), "{ no").expect("damaged");
            is_there();
            held.keep(PLACE, &kept("a"), "tokens").expect("kept");
            is_there();
            held.forget(PLACE).expect("forgotten");
            is_there();
            // The Keychain has it, also when the file that says so is gone.
            if with_ring {
                std::fs::remove_file(store.key_file()).expect("gone");
                is_there();
                assert!(store.key_file().exists());
            }
        }
    }
}
