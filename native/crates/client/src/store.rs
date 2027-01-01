//! The sessions on disk: one file with every paired server, readable by its owner alone. All that
//! keeps a token is here.
//!
//! In the app a person runs on a Mac ([`Store::of_user`]), when that app is signed with talia's
//! Developer ID, the tokens are in the login Keychain and the file has an empty one in their place.
//! An empty token in the file always means "in the Keychain": no session is given out, and nothing
//! is connected to, without one ([`Locked`] says why). A token is kept under the server's id and
//! address, so that an address changed in the file finds none. Which entries were made from this
//! folder is written down before each is made, so that one left over is found, and nothing else is
//! ever removed. Every change holds a lock on the folder, so that two running apps take turns. A
//! server can have several ways to it (`ways`), each with a token of its own.
//!
//! A call of a store with a Keychain ([`Store::asks`]) may wait for the user to answer the system,
//! and a call that changes something for another app that holds the lock ([`Store::try_hold`]).

use std::collections::HashMap;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::connect::{no_token, over_connect};
use crate::routes::gives_way;
use crate::time::Millis;

/// What Talia Connect keeps. A child, so that its files are written as the sessions are.
pub(crate) mod connect;
/// What this device was given at other addresses of the account's machines. A child for the same
/// reason.
mod direct;
/// What went from the account. A child for the same reason.
mod dropped;
/// Connections that wait for the next request. A child, as `keys` alone uses them.
mod idle;
/// The one place that sends the token. A child of this module, so that it can read it.
pub(crate) mod keys;
/// And at those of a server that was paired by its address.
mod learned;
/// The machines of an account. A child for the same reason.
mod of_account;
/// What a person removed. A child for the same reason.
mod removed;
/// What a person switched off. A child for the same reason.
mod switched_off;
/// Several ways to one server. A child for the same reason.
mod unencrypted;
mod ways;

pub(crate) use direct::{Direct, DirectWays};
pub use dropped::Dropped;
pub(crate) use learned::{AfterEnd, GivenBy, Learned, PutAway};
pub use of_account::{Adopted, Left};
pub use ways::Added;
use ways::Entry;

/// What a server gave for one device. Only the store, which keeps it, and `keys`, which sends it,
/// can read it: whoever else holds a session hands it to one of them. One that is good with this
/// device's key alone is also given out to be renewed ([`Token::renewal`]). An empty one was not given by
/// the Keychain ([`Unopened::session`]).
#[derive(Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(transparent)]
pub struct Token(String);

impl Token {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The name of what is kept for this token, which does not give it away.
    pub(crate) fn digest(&self) -> String {
        crate::offline::digest(&self.0)
    }

    /// `token` as it is saved for a server that was paired by its address, where it is good with this
    /// device's key alone. An app from before sends all of it as a plain one, which no server takes.
    pub(crate) fn bound(token: &Self, ends: Ends) -> Self {
        Self(format!("{}{}", ends.mark(), token.0))
    }

    /// What [`Token::bound`] was made of. None: it is a plain one.
    pub(crate) fn as_bound(&self) -> Option<(Self, Ends)> {
        { [Ends::Unused, Ends::InAnHour].into_iter() }
            .find_map(|ends| Some((self.0.strip_prefix(ends.mark())?.into(), ends)))
    }

    /// What the machine is sent for the next one, to be proven with the key it is bound to.
    pub(crate) fn renewal(&self) -> [(&'static str, &str); 4] {
        const ACCESS: &str = "urn:ietf:params:oauth:token-type:access_token";
        [
            (
                "grant_type",
                "urn:ietf:params:oauth:grant-type:token-exchange",
            ),
            ("subject_token", &self.0),
            ("subject_token_type", ACCESS),
            ("requested_token_type", ACCESS),
        ]
    }
}

/// When a session ends that is bound to this device's key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ends {
    /// Once it was not renewed for as long as the server says, which is thirty days.
    Unused,
    /// An hour after it was made: the server does not renew it.
    InAnHour,
}

impl Ends {
    fn mark(self) -> &'static str {
        match self {
            Self::Unused => "DPoP ",
            Self::InAnHour => "DPoP-hour ",
        }
    }
}

impl From<String> for Token {
    fn from(token: String) -> Self {
        Self(token)
    }
}

impl From<&str> for Token {
    fn from(token: &str) -> Self {
        Self(token.to_owned())
    }
}

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(..)")
    }
}

/// What opens a server without pairing again.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub origin: String,
    /// The server that gave the token. Another one at the same address must not get it.
    pub environment_id: String,
    pub label: String,
    pub token: Token,
}

impl Session {
    /// Whether the server gave it for an hour and does not renew it, so that the person has to pair
    /// once more after that.
    #[must_use]
    pub fn ends_in_an_hour(&self) -> bool {
        let bound = self.token.as_bound();
        bound.is_some_and(|(_, ends)| ends == Ends::InAnHour)
    }
}

/// Never shows the token, so that a session can be logged.
impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("origin", &self.origin)
            .field("environment_id", &self.environment_id)
            .finish_non_exhaustive()
    }
}

/// A paired server without what opens it, for a list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Machine {
    pub environment_id: String,
    pub label: String,
    pub origin: String,
    /// The one that was shown last.
    pub current: bool,
}

/// The file with every paired server.
#[derive(Default, Serialize)]
struct Sessions {
    /// The environment id of the one shown last.
    current: String,
    /// In the order they were paired.
    sessions: Vec<Entry>,
}

impl Sessions {
    fn of(&self, environment_id: &str) -> Option<&Entry> {
        let mut all = self.sessions.iter();
        all.find(|entry| entry.session.environment_id == environment_id)
    }

    fn of_mut(&mut self, environment_id: &str) -> Option<&mut Entry> {
        let mut all = self.sessions.iter_mut();
        all.find(|entry| entry.session.environment_id == environment_id)
    }

    fn remove(&mut self, environment_id: &str) {
        self.sessions
            .retain(|entry| entry.session.environment_id != environment_id);
        if self.current == environment_id {
            let first = self.sessions.first();
            self.current =
                first.map_or_else(String::new, |entry| entry.session.environment_id.clone());
        }
    }
}

/// Keeps tokens somewhere else than the file. Every call may wait for the user.
pub trait Vault: std::fmt::Debug + Send + Sync {
    /// None when nothing is kept under this name.
    ///
    /// # Errors
    /// When it cannot be read: refused, or locked.
    fn get(&self, account: &str) -> io::Result<Option<String>>;
    /// # Errors
    /// When it is not taken.
    fn set(&self, account: &str, token: &str) -> io::Result<()>;
    /// Nothing to delete is no error. False when there was nowhere to look, so that the entry may
    /// still be there later.
    ///
    /// # Errors
    /// When what is there is not given up.
    fn delete(&self, account: &str) -> io::Result<bool>;
}

/// Why a token cannot be taken away by a copy of this app that has no Keychain.
const TOKEN_ELSEWHERE: &str = "Its token is in the Keychain of the signed talia: remove it there.";

/// The name a server's token is kept under.
fn account(environment_id: &str, origin: &str) -> String {
    format!("{environment_id} {origin}")
}

/// Why a paired server's token cannot be had. The server stays listed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Locked {
    #[error("The Keychain did not give the token: {0}")]
    Refused(String),
    /// This app keeps no tokens in a Keychain, and the file says the token is in one.
    #[error("Its token is in the Keychain of the signed talia.")]
    ElsewhereKept,
    #[error("Its token is not in the Keychain any more. Pair it again.")]
    Gone,
}

impl Locked {
    /// The same, when the Keychain said no and is not to be asked for another token now.
    #[must_use]
    pub fn refusal(&self) -> Option<Self> {
        matches!(self, Self::Refused(_)).then(|| self.clone())
    }
}

/// A paired server that cannot be opened now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unopened {
    /// The address of its own way.
    pub origin: String,
    pub environment_id: String,
    pub label: String,
    pub why: Locked,
}

impl Unopened {
    /// The session without its token, which opens nothing.
    #[must_use]
    pub fn session(self) -> Session {
        Session {
            origin: self.origin,
            environment_id: self.environment_id,
            label: self.label,
            token: Token::default(),
        }
    }
}

/// A paired server: with its token, or why not.
pub type Opened = Result<Session, Unopened>;

/// The paired servers, and the addresses of every way to each by its environment id.
pub type MachinesByWay = (Vec<Machine>, HashMap<String, Vec<String>>);

#[derive(Clone, Debug)]
pub struct Store {
    folder: PathBuf,
    /// Where the tokens are, if not in the file.
    vault: Option<Arc<dyn Vault>>,
    /// Set in what [`Store::try_hold`] gave: the lock it holds, none where there are no locks.
    held: Option<Arc<std::fs::File>>,
    /// See [`Store::choices_kept`].
    kept: Arc<std::sync::atomic::AtomicU64>,
}

impl Store {
    #[must_use]
    pub fn new(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: folder.into(),
            vault: None,
            held: None,
            kept: Arc::default(),
        }
    }

    /// The app's own folder in a home folder.
    #[must_use]
    pub fn in_home(home: &Path) -> Self {
        Self::new(if cfg!(target_os = "macos") {
            home.join("Library/Application Support/talia desktop")
        } else {
            home.join(".local/share/talia-desktop")
        })
    }

    /// The store of the app a person runs: [`Store::in_home`], with the tokens in the Keychain
    /// where this program is talia as signed for its users. Tests and pictures use the others, so
    /// that they leave no trace there.
    #[must_use]
    pub fn of_user(home: &Path) -> Self {
        Self::for_app(home, signed_by_developer(), system_vault)
    }

    /// The vault is only asked for by a program that may use it.
    fn for_app(home: &Path, signed: bool, vault: fn() -> Option<Arc<dyn Vault>>) -> Self {
        Self {
            vault: signed.then(vault).flatten(),
            ..Self::in_home(home)
        }
    }

    /// When talia was first on this computer: its folder is made by the first start and stays.
    #[must_use]
    pub fn since(&self) -> Option<Millis> {
        let made = std::fs::metadata(&self.folder).ok()?.created().ok()?;
        let since = made.duration_since(std::time::UNIX_EPOCH).ok()?;
        Millis::try_from(since.as_millis()).ok()
    }

    /// The same store with its tokens in a vault of a test's own.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn kept_in(mut self, vault: Arc<dyn Vault>) -> Self {
        self.vault = Some(vault);
        self
    }

    /// Whether a call may have to wait for the user: such calls do not belong on a thread that
    /// draws.
    #[must_use]
    pub fn asks(&self) -> bool {
        self.vault.is_some()
    }

    /// Held while something is changed, against another running app. Freed when dropped. Never
    /// taken twice by one call: the second would wait for the first.
    fn lock(&self) -> io::Result<Option<std::fs::File>> {
        self.make_folder()?;
        if self.held.is_some() {
            return Ok(None);
        }
        let file = self.lock_file()?;
        // Where there are no locks the change is made without one, as before there was one.
        let _ = file.lock();
        Ok(Some(file))
    }

    fn lock_file(&self) -> io::Result<std::fs::File> {
        let mut options = std::fs::File::options();
        options.create(true).truncate(false).write(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options.open(self.folder.join("lock"))
    }

    /// The same store with the lock taken, for a thread that must not wait for it. None while
    /// another holds it. Dropped, it lets go.
    #[must_use]
    pub fn try_hold(&self) -> Option<Self> {
        let mut store = self.clone();
        // With no folder nobody holds a lock in it, and where the lock cannot be opened or taken
        // the call finds that out itself.
        if self.folder.exists()
            && let Ok(file) = self.lock_file()
        {
            match file.try_lock() {
                Ok(()) => store.held = Some(Arc::new(file)),
                Err(std::fs::TryLockError::WouldBlock) => return None,
                Err(std::fs::TryLockError::Error(_)) => {}
            }
        }
        Some(store)
    }

    /// The accounts of the vault entries that were made from this folder.
    fn made(&self) -> io::Result<Vec<String>> {
        let Some(bytes) = bytes_of(&self.folder.join(MADE))? else {
            return Ok(Vec::new());
        };
        // Not taken for empty: what is written anew would forget entries.
        serde_json::from_slice(&bytes)
            .map_err(|error| io::Error::other(format!("{MADE} cannot be understood: {error}")))
    }

    fn write_made(&self, made: &[String]) -> io::Result<()> {
        let file = self.folder.join(MADE);
        if made.is_empty() {
            return remove(&file);
        }
        let new = beside(&file, "new");
        remove(&new)?;
        write_private(&new, &serde_json::to_value(made)?)?;
        std::fs::rename(new, file)
    }

    /// Writes down that there may be an entry, then makes it.
    fn put(&self, vault: &dyn Vault, account: &str, token: &str) -> io::Result<()> {
        let mut made = self.made()?;
        if !made.iter().any(|one| one == account) {
            made.push(account.to_owned());
            self.write_made(&made)?;
        }
        vault.set(account, token)
    }

    /// Removes an entry, and then the note of it.
    fn drop_entry(&self, vault: &dyn Vault, account: &str) -> io::Result<()> {
        if !vault.delete(account)? {
            return Ok(());
        }
        // The token is gone, whatever becomes of the note: one that stays is dropped later.
        if let Ok(mut made) = self.made() {
            let before = made.len();
            made.retain(|one| one != account);
            if made.len() < before {
                let _ = self.write_made(&made);
            }
        }
        Ok(())
    }

    /// The four files a server can be named in.
    fn files(&self) -> [PathBuf; 4] {
        [
            beside(&self.file(), "bad"),
            beside(&self.old_file(), "bad"),
            self.file(),
            self.old_file(),
        ]
    }

    /// Every account a file names, also in an entry that cannot be read as a session. None when a
    /// file is not of a shape known here, as a later version's may be: then nothing is known to be
    /// left over.
    fn named(&self) -> io::Result<Option<Vec<String>>> {
        let mut named = Vec::new();
        let older = [self.old_file(), beside(&self.old_file(), "bad")];
        for file in self.files() {
            let Some(bytes) = bytes_of(&file)? else {
                continue;
            };
            let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
                return Ok(None);
            };
            if !older.contains(&file) && !value["sessions"].is_array() {
                return Ok(None);
            }
            for entry in entries(&bytes) {
                let (Some(id), Some(addresses)) =
                    (entry["environmentId"].as_str(), ways::addresses(&entry))
                else {
                    return Ok(None);
                };
                let origins = addresses.iter().map(|(origin, _)| account(id, origin));
                named.extend(origins);
            }
        }
        Ok(Some(named))
    }

    pub(crate) fn kept_count(&self) -> &std::sync::atomic::AtomicU64 {
        &self.kept
    }

    /// Where this app keeps what is its own.
    pub(crate) fn folder(&self) -> &Path {
        &self.folder
    }

    fn file(&self) -> PathBuf {
        self.folder.join("sessions.json")
    }

    /// Where the one session of an older version of this app lies.
    fn old_file(&self) -> PathBuf {
        self.folder.join("session.json")
    }

    fn read(&self) -> io::Result<Sessions> {
        Ok(self.kept()?.all)
    }

    /// What is in the file: in this version's, else in the one an older version wrote. A file that
    /// is there and cannot be read is an error, so that it is not taken for none and removed.
    fn kept(&self) -> io::Result<Kept> {
        let file = self.file();
        if let Some(bytes) = bytes_of(&file)? {
            return Ok(Kept::list(file, &bytes));
        }
        let old = self.old_file();
        Ok(match bytes_of(&old)? {
            Some(bytes) => Kept::single(old, &bytes),
            None => Kept::default(),
        })
    }

    /// The folder, which only its owner can look into, also where it was there before.
    pub(crate) fn make_folder(&self) -> io::Result<()> {
        let mut folder = std::fs::DirBuilder::new();
        folder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o700);
        folder.create(&self.folder)?;
        #[cfg(unix)]
        std::fs::set_permissions(
            &self.folder,
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )?;
        Ok(())
    }

    /// Another set of addresses may lead to another server: what it was trusted with is forgotten
    /// before it is written, and does not come back with an address (`replaceRoutesLocked` in
    /// upstream's `connection/registry.ts`). Another order changes nothing.
    fn drop_trust(&self, all: &Sessions) -> io::Result<()> {
        let sorted = |entry: &Entry| {
            let mut ways = entry.origins();
            ways.sort();
            ways
        };
        for before in &self.read()?.sessions {
            let id = &before.session.environment_id;
            let now = all.of(id);
            if now.is_some_and(|now| sorted(now) != sorted(before)) {
                self.forget_pull_sharing(id)?;
            }
        }
        Ok(())
    }

    /// Writes the servers down, and lets go of what was theirs beside them.
    fn write(&self, all: &mut Sessions, set_aside: bool) -> io::Result<()> {
        self.write_servers(all, set_aside)?;
        // One left behind is not used ([`Store::direct_ways`]), and goes at the next change. With the
        // last way over the account all of them go, read or not.
        let _ = self.tidy_direct(all);
        let _ = self.tidy_learned(all);
        Ok(())
    }

    /// Writes the new file whole before the old one goes. `set_aside` keeps a copy of a file of
    /// which not all could be understood.
    fn write_servers(&self, all: &mut Sessions, set_aside: bool) -> io::Result<()> {
        if let Some(vault) = &self.vault {
            for entry in &mut all.sessions {
                let id = entry.session.environment_id.clone();
                for (origin, token) in entry.tokens().filter(|(_, token)| !token.is_empty()) {
                    // One that cannot be moved stays in the file rather than be lost.
                    if self.put(&**vault, &account(&id, origin), &token.0).is_ok() {
                        *token = Token::default();
                    }
                }
            }
        }
        self.drop_trust(all)?;
        // What an interrupted write of this or an older version left holds tokens.
        let new = beside(&self.file(), "new");
        remove(&new)?;
        remove(&beside(&self.old_file(), "new"))?;
        remove(&beside(&beside(&self.file(), "bad"), "new"))?;
        let lossy = if set_aside { self.kept()?.lossy } else { None };
        let empty = all.sessions.is_empty();
        if !empty {
            self.make_folder()?;
            write_private(&new, &serde_json::to_value(&*all)?)?;
        }
        // Beside: the file stays where it is until the new one takes its place.
        if let Some(file) = lossy {
            keep_aside(&file)?;
        }
        if empty {
            // The older file first: were it left alone, it would count again.
            remove(&self.old_file())?;
            return remove(&self.file());
        }
        std::fs::rename(new, self.file())?;
        // Its token is in the new file now, or the server was removed.
        remove(&self.old_file())
    }

    /// What could not be understood of other servers stays set aside; of this one, and of what
    /// does not say whose it is, nothing.
    fn set_aside_without(&self, environment_id: &str) -> io::Result<()> {
        let bad = beside(&self.file(), "bad");
        let old_bad = beside(&self.old_file(), "bad");
        let mut others = Vec::new();
        for file in [&bad, &old_bad, &self.file(), &self.old_file()] {
            let Some(bytes) = bytes_of(file)? else {
                continue;
            };
            others.extend(entries(&bytes).into_iter().filter(|entry| {
                let of = entry["environmentId"].as_str();
                of.is_some_and(|of| of != environment_id)
                    && serde_json::from_value::<Session>(entry.clone()).is_err()
            }));
        }
        let mut seen = Vec::new();
        others.retain(|entry| {
            let new = !seen.contains(entry);
            seen.push(entry.clone());
            new
        });
        if others.is_empty() {
            remove(&bad)?;
        } else {
            let new = beside(&bad, "new");
            remove(&new)?;
            write_private(&new, &serde_json::json!({ "sessions": others }))?;
            std::fs::rename(new, &bad)?;
        }
        remove(&old_bad)
    }

    /// The session of the server that was shown last, if its token can be had.
    #[must_use]
    pub fn load(&self) -> Option<Session> {
        self.current().and_then(Result::ok)
    }

    /// The server that was shown last, or another one when that is switched off
    /// ([`Store::switched_off`]). None when all are.
    #[must_use]
    pub fn current(&self) -> Option<Opened> {
        let all = self.read().ok()?;
        Some(self.opened(all.current_but(&self.switched_off())?.clone()))
    }

    /// A paired server, with its token.
    #[must_use]
    pub fn open(&self, environment_id: &str) -> Option<Opened> {
        let all = self.read().ok()?;
        Some(self.opened(all.of(environment_id)?.session.clone()))
    }

    /// [`Store::open`] without a word to the Keychain, which has just said no for the reason `why`:
    /// that is then why another token of its is not had either.
    #[must_use]
    pub fn open_unasked(&self, environment_id: &str, why: Locked) -> Option<Opened> {
        let plain = Self {
            vault: None,
            ..self.clone()
        };
        let opened = plain.open(environment_id)?;
        Some(opened.map_err(|unopened| Unopened { why, ..unopened }))
    }

    /// Every way of a server's own but those `known`, each with its token, in the order they are
    /// tried. A Keychain that says no to one is not asked for the rest, nor when it has just said
    /// no for the reason `refused`. None when no such server is saved.
    #[must_use]
    pub fn open_ways(
        &self,
        environment_id: &str,
        known: &[String],
        mut refused: Option<Locked>,
    ) -> Option<Vec<Opened>> {
        let all = self.read().ok()?;
        let unasking = Self {
            vault: None,
            ..self.clone()
        };
        let own = all.of(environment_id)?.own().into_iter();
        let opened =
            own.filter(|one| !known.contains(&one.origin))
                .map(|session| match refused.clone() {
                    Some(why) => { unasking.opened(session) }
                        .map_err(|unopened| Unopened { why, ..unopened }),
                    None => {
                        let opened = self.opened(session);
                        refused = { opened.as_ref().err() }.and_then(|one| one.why.refusal());
                        opened
                    }
                });
        Some(opened.collect())
    }

    fn opened(&self, mut session: Session) -> Opened {
        if !session.token.is_empty() {
            return Ok(session);
        }
        // It never had one. A version from before Talia Connect moved the word in its place away.
        if over_connect(&session.origin) {
            session.token = no_token();
            return Ok(session);
        }
        let account = account(&session.environment_id, &session.origin);
        let why = match self.vault.as_ref().map(|vault| vault.get(&account)) {
            None => Locked::ElsewhereKept,
            Some(Ok(Some(token))) if !token.is_empty() => {
                session.token = token.into();
                return Ok(session);
            }
            Some(Ok(_)) => Locked::Gone,
            Some(Err(error)) => Locked::Refused(error.to_string()),
        };
        Err(Unopened {
            origin: session.origin,
            environment_id: session.environment_id,
            label: session.label,
            why,
        })
    }

    /// Whether the file with the paired servers is there and not all of it can be understood, so
    /// that fewer servers are listed than were paired. The file, or what was not understood of
    /// it, stays beside the next one.
    #[must_use]
    pub fn machines_damaged(&self) -> bool {
        self.kept().map_or(true, |kept| kept.lossy.is_some())
    }

    /// Every paired server, in the order they were paired.
    #[must_use]
    pub fn machines(&self) -> Vec<Machine> {
        self.machines_by_way().0
    }

    /// [`Store::machines`], and the addresses of every way to each of them by its environment id,
    /// in the order they are tried. [`Machine::origin`] is one of them.
    #[must_use]
    pub fn machines_by_way(&self) -> MachinesByWay {
        self.by_way(self.read().unwrap_or_default())
    }

    /// [`Store::machines_by_way`]. None when the file cannot be read or not all of it can be
    /// understood: a machine or a way that is not in it may be there all the same.
    #[must_use]
    pub fn all_machines_by_way(&self) -> Option<MachinesByWay> {
        let kept = self.kept().ok().filter(|kept| kept.lossy.is_none())?;
        Some(self.by_way(kept.all))
    }

    fn by_way(&self, all: Sessions) -> MachinesByWay {
        let current =
            { all.current_but(&self.switched_off()) }.map(|session| session.environment_id.clone());
        { all.sessions.into_iter() }
            .map(|entry| {
                let origins = entry.origins();
                let session = entry.session;
                let id = session.environment_id.clone();
                let machine = Machine {
                    current: current.as_ref() == Some(&id),
                    environment_id: session.environment_id,
                    label: session.label,
                    origin: session.origin,
                };
                (machine, (id, origins))
            })
            .unzip()
    }

    /// Adds a server, or replaces the way by which it was paired, and makes it the current one. A
    /// way over the account beside that stays. When it fails, what the file names still has its
    /// token.
    ///
    /// # Errors
    /// When the file cannot be read or written, or the vault does not take the token.
    pub fn save(&self, session: &Session) -> io::Result<()> {
        self.save_for(session, None)
    }

    /// [`Store::save`], in the place of the way at the address that was `meant`, whatever others
    /// there are.
    ///
    /// # Errors
    /// As [`Store::save`].
    pub fn save_for(&self, session: &Session, meant: Option<&str>) -> io::Result<()> {
        let _lock = self.lock()?;
        let mut all = self.read()?;
        let id = &session.environment_id;
        let names = |all: &Sessions| {
            let origins = all.of(id).map(Entry::origins).unwrap_or_default();
            let names = origins.iter().map(|origin| account(id, origin));
            names.collect::<Vec<_>>()
        };
        let before = names(&all);
        let new = account(&session.environment_id, &session.origin);
        let mut kept = session.clone();
        if let Some(vault) = &self.vault
            && !over_connect(&session.origin)
        {
            self.put(&**vault, &new, &session.token.0)?;
            kept.token = Token::default();
        }
        match all.of_mut(id) {
            Some(known) => known.take(kept, meant),
            None => all.sessions.push(kept.into()),
        }
        all.current.clone_from(id);
        let after = names(&all);
        let written = self.write(&mut all, true);
        if written.is_ok() {
            self.is_back(&session.environment_id);
            // One left behind is not used, and goes at the next start.
            let _ = self.leave_learned(session);
        }
        if let Some(vault) = &self.vault {
            if written.is_ok() {
                // The old address goes once the file names the new one. One that is not given up
                // now is left over, and goes at a later start.
                for before in before.iter().filter(|before| !after.contains(before)) {
                    let _ = self.drop_entry(&**vault, before);
                }
            } else {
                self.drop_unnamed(&**vault, &new);
            }
        }
        written
    }

    /// Keeps the token of another sign-in for the way that is saved at its address, and changes
    /// nothing else. False when there is no such way any more.
    ///
    /// # Errors
    /// When the file cannot be read or written, or the vault does not take the token. Then the one
    /// there was still counts.
    pub fn renew(&self, session: &Session) -> io::Result<bool> {
        let _lock = self.lock()?;
        let renewed = self.renew_held(session)?;
        if renewed {
            let _ = self.leave_learned(session);
        }
        Ok(renewed)
    }

    /// [`Store::renew`], with the lock held.
    fn renew_held(&self, session: &Session) -> io::Result<bool> {
        let mut all = self.read()?;
        let Some(entry) = all.of_mut(&session.environment_id) else {
            return Ok(false);
        };
        let mut tokens = entry.tokens();
        let Some((_, token)) = tokens.find(|(origin, _)| *origin == session.origin) else {
            return Ok(false);
        };
        if let Some(vault) = &self.vault {
            // Never in the file in its stead: this one may do more than the one before.
            let account = account(&session.environment_id, &session.origin);
            self.put(&**vault, &account, &session.token.0)?;
            // The file names the entry already, and has nothing to change.
            if std::mem::take(token).is_empty() {
                return Ok(true);
            }
        } else {
            token.clone_from(&session.token);
        }
        drop(tokens);
        self.write(&mut all, true).or_else(|error| {
            // It can fail also after the new file is in place.
            let now = self.open_way(&session.environment_id, &session.origin);
            let kept = now.is_some_and(|now| now.token == session.token);
            if kept { Ok(()) } else { Err(error) }
        })?;
        Ok(true)
    }

    /// The way at this address, with its token.
    fn open_way(&self, environment_id: &str, origin: &str) -> Option<Session> {
        let own = self.read().ok()?.of(environment_id)?.own();
        let way = own.into_iter().find(|way| way.origin == origin)?;
        self.opened(way).ok()
    }

    /// One more way to a saved server, which was paired at a new address. Nothing that is saved
    /// gives its place to it or changes, and neither does which server is the current one. When it
    /// fails, or is not added, its token is kept nowhere.
    ///
    /// # Errors
    /// When the file cannot be read or written, or the vault does not take the token.
    pub fn add_way(&self, session: &Session) -> io::Result<Added> {
        let _lock = self.lock()?;
        let mut all = self.read()?;
        let Some(entry) = all.of_mut(&session.environment_id) else {
            return Ok(Added::Gone);
        };
        if let Some(why) = entry.refuses(&session.origin) {
            return Ok(why);
        }
        let new = account(&session.environment_id, &session.origin);
        let mut kept = session.clone();
        if let Some(vault) = &self.vault {
            self.put(&**vault, &new, &session.token.0)?;
            kept.token = Token::default();
        }
        entry.add(kept);
        let written = self.write(&mut all, true);
        if written.is_ok() {
            let _ = self.leave_learned(session);
        }
        if written.is_err()
            && let Some(vault) = &self.vault
        {
            self.drop_unnamed(&**vault, &new);
        }
        written.map(|()| Added::Saved)
    }

    /// After a write that failed: only what no file names goes. A write can fail also after the new
    /// file is in place, and a server paired again at its address keeps the new token, which is
    /// good.
    fn drop_unnamed(&self, vault: &dyn Vault, account: &str) {
        if let Ok(Some(named)) = self.named()
            && !named.iter().any(|one| one == account)
        {
            let _ = self.drop_entry(vault, account);
        }
    }

    /// Keeps the name a paired server now says it has.
    ///
    /// # Errors
    /// When the file cannot be read or written.
    pub fn rename(&self, environment_id: &str, label: &str) -> io::Result<()> {
        let _lock = self.lock()?;
        let mut all = self.read()?;
        let Some(Entry { session, .. }) = all.of_mut(environment_id) else {
            return Ok(());
        };
        if session.label == label {
            return Ok(());
        }
        label.clone_into(&mut session.label);
        self.write(&mut all, true)
    }

    /// Makes a paired server the current one. False when there is none of this id.
    ///
    /// # Errors
    /// When the file cannot be read or written.
    pub fn choose(&self, environment_id: &str) -> io::Result<bool> {
        let _lock = self.lock()?;
        let mut all = self.read()?;
        if all.of(environment_id).is_none() {
            return Ok(false);
        }
        environment_id.clone_into(&mut all.current);
        self.write(&mut all, true)?;
        Ok(true)
    }

    /// [`Store::choose`], then [`Store::open`].
    ///
    /// # Errors
    /// When the file cannot be read or written.
    pub fn switch(&self, environment_id: &str) -> io::Result<Option<Opened>> {
        let chosen = self.choose(environment_id)?;
        Ok(if chosen {
            self.open(environment_id)
        } else {
            None
        })
    }

    /// After a start: clears what an interrupted write left, moves what is still in the file to the
    /// vault, and removes the entries made from this folder that no file names any more. True when
    /// the vault did not take a token, which stays in its file.
    ///
    /// # Errors
    /// When the files cannot be read or written.
    pub fn settle(&self) -> io::Result<bool> {
        if !self.folder.exists() {
            return Ok(false);
        }
        let _lock = self.lock()?;
        self.clear_left()?;
        // Where it cannot be, they are not used all the same, and the next start tries again.
        let _ = self.settle_direct();
        let _ = self.settle_learned();
        let Some(vault) = &self.vault else {
            return Ok(false);
        };
        let mut all = self.read()?;
        let in_file = |all: &mut Sessions| {
            { all.sessions.iter_mut() }.any(|one| one.tokens().any(|(_, token)| !token.is_empty()))
        };
        if in_file(&mut all) {
            self.write(&mut all, true)?;
        }
        if let Some(named) = self.named()? {
            for account in self.made()? {
                if !named.contains(&account) {
                    let _ = self.drop_entry(&**vault, &account);
                }
            }
        }
        Ok(in_file(&mut all))
    }

    /// What an interrupted write left, which may hold tokens.
    fn clear_left(&self) -> io::Result<()> {
        for file in [self.file(), self.old_file(), beside(&self.file(), "bad")] {
            remove(&beside(&file, "new"))?;
        }
        // The older file counts only while there is no new one.
        let listed = bytes_of(&self.file())?.is_some_and(|bytes| {
            serde_json::from_slice::<serde_json::Value>(&bytes)
                .is_ok_and(|value| value["sessions"].is_array())
        });
        if listed {
            remove(&self.old_file())?;
        }
        Ok(())
    }

    /// The address that a server of this session's id is saved under and that would be replaced by
    /// this one, when none of its ways is at this one. Whoever answers there can claim any id.
    #[must_use]
    pub fn elsewhere(&self, session: &Session) -> Option<String> {
        let all = self.read().ok()?;
        let known = all.of(&session.environment_id)?;
        let ways = known.origins();
        let first = || known.session.origin.clone();
        let gone = gives_way(&ways, &session.origin, None).map(str::to_owned);
        (!ways.contains(&session.origin)).then(|| gone.unwrap_or_else(first))
    }

    /// Takes one way to a server away, with its token and no other's. False when there is none at
    /// this address, and when it is the only one, which goes with the server ([`Store::remove`]).
    ///
    /// # Errors
    /// When the file cannot be read or written, or when the token is in a Keychain that this app
    /// does not use. Then the way is there as before.
    pub fn remove_way(&self, environment_id: &str, origin: &str) -> io::Result<bool> {
        let _lock = self.lock()?;
        let mut all = self.read()?;
        let Some(entry) = all.of_mut(environment_id) else {
            return Ok(false);
        };
        let kept = { entry.tokens() }.any(|(of, token)| of == origin && token.is_empty());
        if !entry.remove(origin) {
            return Ok(false);
        }
        if self.vault.is_none() && kept {
            return Err(io::Error::other(TOKEN_ELSEWHERE));
        }
        self.write(&mut all, true)?;
        if let Some(vault) = self.vault.as_ref().filter(|_| !over_connect(origin)) {
            // One that is not given up now is left over, and goes at a later start.
            let _ = self.drop_entry(&**vault, &account(environment_id, origin));
        }
        Ok(true)
    }

    /// The ways to a server are tried in this order from now on. False when it does not name each
    /// of them once, as another running app may have changed them.
    ///
    /// # Errors
    /// When the file cannot be read or written.
    pub fn order_ways(&self, environment_id: &str, origins: &[String]) -> io::Result<bool> {
        let _lock = self.lock()?;
        let mut all = self.read()?;
        let entry = all.of_mut(environment_id);
        if !entry.is_some_and(|entry| entry.order(origins)) {
            return Ok(false);
        }
        self.write(&mut all, true)?;
        Ok(true)
    }

    /// Forgets a paired server and its token.
    ///
    /// # Errors
    /// When the file cannot be read or written, when the vault does not give the token up, or when
    /// it is in a Keychain that this app does not use.
    pub fn remove(&self, environment_id: &str) -> io::Result<()> {
        let _lock = self.lock()?;
        let mut all = self.read()?;
        // First, so that no yes outlives the server.
        self.forget_unencrypted(environment_id)?;
        // Of every entry of this server, also of one that cannot be read as a session.
        let mut theirs = Vec::new();
        for file in self.files() {
            let Some(bytes) = bytes_of(&file)? else {
                continue;
            };
            theirs.extend(
                { entries(&bytes).into_iter() }
                    .filter(|entry| entry["environmentId"].as_str() == Some(environment_id)),
            );
        }
        match &self.vault {
            None if { theirs.iter() }
                .filter_map(ways::addresses)
                .any(|all| all.iter().any(|(_, elsewhere)| *elsewhere)) =>
            {
                return Err(io::Error::other(TOKEN_ELSEWHERE));
            }
            None => {}
            Some(vault) => {
                let origins = theirs.iter().filter_map(ways::addresses).flatten();
                let origins = origins.map(|(origin, _)| origin);
                // One over Talia Connect has no token of its own.
                for origin in origins.filter(|origin| !over_connect(origin)) {
                    self.drop_entry(&**vault, &account(environment_id, origin))?;
                }
            }
        }
        all.remove(environment_id);
        // First, so that no copy with the token outlives the server in the list.
        let written = self
            .set_aside_without(environment_id)
            .and_then(|()| self.write(&mut all, false));
        written.map_err(|error| {
            if self.vault.is_some() {
                let words = format!("Its token is gone, remove it again: {error}");
                io::Error::other(words)
            } else {
                error
            }
        })?;
        // Last, so that one that could not be removed is still off. One left behind does no harm,
        // and neither does a filter.
        let _ = self.forget_switched_off(environment_id);
        let _ = self.keep_project_scope(environment_id, &[]);
        Ok(())
    }
}

/// What a file held.
#[derive(Default)]
struct Kept {
    all: Sessions,
    /// The file, when not all of it could be understood.
    lossy: Option<PathBuf>,
}

impl Kept {
    /// Of the file with every server: each entry by itself, so that one does not lose the others.
    fn list(file: PathBuf, bytes: &[u8]) -> Self {
        let mut value = serde_json::from_slice::<serde_json::Value>(bytes).unwrap_or_default();
        let current = value["current"].as_str().unwrap_or_default().to_owned();
        let Some(serde_json::Value::Array(entries)) =
            value.get_mut("sessions").map(|list| list.take())
        else {
            return Self {
                all: Sessions::default(),
                lossy: Some(file),
            };
        };
        let count = entries.len();
        let sessions: Vec<_> = entries.into_iter().filter_map(Entry::read).collect();
        Self {
            lossy: (sessions.len() < count).then_some(file),
            all: Sessions { current, sessions },
        }
    }

    /// Of the older file, with one server.
    fn single(file: PathBuf, bytes: &[u8]) -> Self {
        match serde_json::from_slice::<Session>(bytes) {
            Ok(session) => Self {
                all: Sessions {
                    current: session.environment_id.clone(),
                    sessions: vec![session.into()],
                },
                lossy: None,
            },
            Err(_) => Self {
                all: Sessions::default(),
                lossy: Some(file),
            },
        }
    }
}

/// The entries of a file of either kind, as far as it can be taken apart.
fn entries(bytes: &[u8]) -> Vec<serde_json::Value> {
    let mut value = serde_json::from_slice::<serde_json::Value>(bytes).unwrap_or_default();
    match value.get_mut("sessions").map(serde_json::Value::take) {
        Some(serde_json::Value::Array(entries)) => entries,
        _ => vec![value],
    }
}

/// A new file that only its owner can read, on the disk when this returns.
fn write_private(file: &Path, value: &serde_json::Value) -> io::Result<()> {
    let mut to = private(file)?;
    to.write_all(talia_json::stringify(value).as_bytes())?;
    to.sync_all()
}

/// Beside a file of which not all can be understood: what was not, without the sessions that
/// were, so that no token that is moved or removed lives on there. A file that cannot be taken
/// apart is kept whole.
fn keep_aside(file: &Path) -> io::Result<()> {
    let bytes = std::fs::read(file)?;
    let bad = beside(file, "bad");
    let new = beside(&bad, "new");
    remove(&new)?;
    let listed = serde_json::from_slice::<serde_json::Value>(&bytes)
        .is_ok_and(|value| value["sessions"].is_array());
    if listed {
        let unread: Vec<_> = { entries(&bytes).into_iter() }
            .filter(|entry| serde_json::from_value::<Session>(entry.clone()).is_err())
            .collect();
        write_private(&new, &serde_json::json!({ "sessions": unread }))?;
    } else {
        copy_private(file, &new)?;
    }
    std::fs::rename(new, bad)
}

fn copy_private(file: &Path, copy: &Path) -> io::Result<()> {
    let bytes = std::fs::read(file)?;
    let mut to = private(copy)?;
    to.write_all(&bytes)?;
    to.sync_all()
}

fn private(file: &Path) -> io::Result<std::fs::File> {
    let mut options = std::fs::File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(file)
}

/// The file's content, or none when there is no file.
fn bytes_of(file: &Path) -> io::Result<Option<Vec<u8>>> {
    match std::fs::read(file) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// `sessions.json.new` for `sessions.json` and `new`.
fn beside(file: &Path, what: &str) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(".");
    name.push(what);
    name.into()
}

/// Removes a file that may not be there.
fn remove(file: &Path) -> io::Result<()> {
    match std::fs::remove_file(file) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// The vault entries made from this folder.
const MADE: &str = "keychain-entries";

/// The Developer ID team whose talia may use the Keychain, and whose versions the app installs. The
/// repository variable `APPLE_TEAM_ID` names the same one.
pub(crate) const TEAM: &str = "KMW2MBWU83";

/// What a program's signature has to satisfy to use the Keychain or to be installed as an update: signed by Apple's chain with a
/// Developer ID certificate of this team, under talia's identifier. A development certificate, an
/// ad-hoc signature or none does not, and the Keychain would ask about such a program again after
/// each build. None for what is not a team id.
pub(crate) fn requirement(team: &str) -> Option<String> {
    let named = team.len() == 10 && { team.bytes() }
        .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit());
    named.then(|| {
        format!(
            "anchor apple generic and identifier \"dev.talialabs.talia.native\" \
             and certificate 1[field.1.2.840.113635.100.6.2.6] exists \
             and certificate leaf[field.1.2.840.113635.100.6.1.13] exists \
             and certificate leaf[subject.OU] = \"{team}\""
        )
    })
}

/// What a delete that the system refused with this code still comes to: true when there is no such
/// entry, false when there is no such keychain or no default one, none for any other refusal.
#[cfg_attr(
    not(any(test, target_os = "macos")),
    expect(dead_code, reason = "a Mac's")
)]
const fn nothing_there(code: i32) -> Option<bool> {
    match code {
        -25_300 => Some(true),
        -25_294 | -25_307 => Some(false),
        _ => None,
    }
}

/// Any failure counts as no: then the Keychain is not called at all.
#[cfg(target_os = "macos")]
fn signed_by_developer() -> bool {
    use security_framework::os::macos::code_signing::{Flags, SecCode, SecRequirement};

    let Some(requirement) = requirement(TEAM) else {
        return false;
    };
    let Ok(requirement) = requirement.parse::<SecRequirement>() else {
        return false;
    };
    SecCode::for_self(Flags::NONE)
        .and_then(|code| code.check_validity(Flags::NONE, &requirement))
        .is_ok()
}

#[cfg(not(target_os = "macos"))]
fn signed_by_developer() -> bool {
    false
}

/// The login Keychain: one generic password a server.
#[cfg(target_os = "macos")]
mod keychain {
    use std::io;

    use security_framework::passwords::{
        delete_generic_password, get_generic_password, set_generic_password,
    };

    use super::nothing_there;

    const SERVICE: &str = "dev.talialabs.talia.native";
    /// `errSecItemNotFound`.
    const NOT_FOUND: i32 = -25_300;

    #[derive(Debug)]
    pub(super) struct Keychain;

    fn failed(error: &security_framework::base::Error) -> io::Error {
        io::Error::other(error.to_string())
    }

    impl super::Vault for Keychain {
        fn get(&self, account: &str) -> io::Result<Option<String>> {
            match get_generic_password(SERVICE, account) {
                // Not the error of the conversion, which would carry the token's bytes.
                Ok(bytes) => String::from_utf8(bytes)
                    .map(Some)
                    .map_err(|_| io::Error::other("The entry holds no text.")),
                Err(error) if error.code() == NOT_FOUND => Ok(None),
                Err(error) => Err(failed(&error)),
            }
        }

        fn set(&self, account: &str, token: &str) -> io::Result<()> {
            set_generic_password(SERVICE, account, token.as_bytes()).map_err(|error| failed(&error))
        }

        fn delete(&self, account: &str) -> io::Result<bool> {
            match delete_generic_password(SERVICE, account) {
                Ok(()) => Ok(true),
                Err(error) => nothing_there(error.code()).ok_or_else(|| failed(&error)),
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn system_vault() -> Option<Arc<dyn Vault>> {
    Some(Arc::new(keychain::Keychain))
}

#[cfg(not(target_os = "macos"))]
fn system_vault() -> Option<Arc<dyn Vault>> {
    None
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use super::*;

    fn session(name: &str) -> Session {
        Session {
            origin: format!("https://{name}.example"),
            environment_id: format!("environment-{name}"),
            label: format!("Machine {name}"),
            token: format!("made-up token of {name}").into(),
        }
    }

    #[test]
    fn a_new_name_is_kept_with_the_server_it_belongs_to() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::new(folder.path());
        store.save(&session("a")).unwrap();
        store.save(&session("b")).unwrap();
        store.rename("environment-a", "Attic").unwrap();
        store.rename("environment-none", "Nobody").unwrap();
        let machines = store.machines();
        let labels: Vec<&str> = machines.iter().map(|one| one.label.as_str()).collect();
        assert_eq!(labels, ["Attic", "Machine b"]);
        // The other one is still the current one, and the token is still there.
        assert!(machines[1].current);
        let opened = store.open("environment-a").unwrap().ok().unwrap();
        assert_eq!(opened.token, session("a").token);
    }

    #[test]
    fn a_renewed_token_changes_nothing_else() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::new(folder.path());
        store.save(&session("a")).unwrap();
        store.save(&session("b")).unwrap();
        let renewed = Session {
            label: "Another name".to_owned(),
            token: "a newer one".into(),
            ..session("a")
        };
        assert!(store.renew(&renewed).unwrap());
        let opened = store.open("environment-a").unwrap().unwrap();
        assert_eq!(opened.token, renewed.token);
        assert_eq!(opened.label, "Machine a");
        assert_eq!(
            store.load(),
            Some(session("b")),
            "it is still the shown one"
        );

        // Moved or removed meanwhile: it does not come back.
        let moved = Session {
            origin: "https://elsewhere.example".to_owned(),
            ..renewed
        };
        assert!(!store.renew(&moved).unwrap());
        store.remove("environment-a").unwrap();
        assert!(!store.renew(&session("a")).unwrap());
        assert_eq!(store.machines().len(), 1);
    }

    fn files(store: &Store) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&store.folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            // Held while something changes; they have nothing in them.
            .filter(|name| name != "lock" && name != "choices.lock")
            .collect();
        names.sort();
        names
    }

    #[cfg(unix)]
    #[test]
    fn the_sessions_are_kept_where_only_their_owner_can_read_them() {
        use std::os::unix::fs::PermissionsExt as _;

        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        assert_eq!(store.load(), None);
        assert_eq!(store.machines(), []);
        store.save(&session("a")).unwrap();
        store.save(&session("a")).unwrap();
        assert_eq!(store.load(), Some(session("a")));
        let mode = std::fs::metadata(store.file())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(files(&store), ["sessions.json"]);
        assert!(!format!("{:?}", session("a")).contains("made-up"));
        assert!(!format!("{:?}", store.machines()).contains("made-up"));
    }

    #[test]
    fn servers_are_added_switched_and_removed() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        store.save(&session("a")).unwrap();
        store.save(&session("b")).unwrap();
        let listed = |store: &Store| -> Vec<(String, bool)> {
            let machines = store.machines().into_iter();
            machines.map(|one| (one.label, one.current)).collect()
        };
        let of = |name: &str, current| (format!("Machine {name}"), current);
        assert_eq!(listed(&store), [of("a", false), of("b", true)]);
        assert_eq!(
            store.switch("environment-a").unwrap(),
            Some(Ok(session("a")))
        );
        assert_eq!(store.switch("environment-z").unwrap(), None);
        assert_eq!(store.load(), Some(session("a")));
        // Paired again, a server keeps its place and takes the new token.
        let mut again = session("a");
        again.token = "another made-up token".into();
        store.save(&again).unwrap();
        assert_eq!(listed(&store), [of("a", true), of("b", false)]);
        assert_eq!(store.load(), Some(again));
        store.remove("environment-a").unwrap();
        assert_eq!(listed(&store), [of("b", true)]);
        let kept = std::fs::read_to_string(store.file()).unwrap();
        assert!(
            !kept.contains("token of a") && !kept.contains("another"),
            "{kept}"
        );
        store.remove("environment-b").unwrap();
        assert_eq!(store.load(), None);
        assert_eq!(files(&store), Vec::<String>::new());
    }

    fn as_the_older_version_wrote(session: &Session) -> String {
        serde_json::to_string(&Entry::from(session.clone())).unwrap()
    }

    #[test]
    fn the_session_of_an_older_version_goes_on_working() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        std::fs::create_dir_all(&store.folder).unwrap();
        let old = as_the_older_version_wrote(&session("a"));
        std::fs::write(store.old_file(), old).unwrap();
        assert_eq!(store.load(), Some(session("a")));
        assert_eq!(store.machines().len(), 1);
        // Reading changes nothing.
        assert_eq!(files(&store), ["session.json"]);
        store.save(&session("b")).unwrap();
        assert_eq!(files(&store), ["sessions.json"]);
        assert_eq!(store.machines().len(), 2);
        assert_eq!(
            store.switch("environment-a").unwrap(),
            Some(Ok(session("a")))
        );
    }

    #[test]
    fn nothing_an_interrupted_write_left_outlives_a_removal() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        store.save(&session("a")).unwrap();
        for left in [
            "sessions.json.new",
            "session.json.new",
            "sessions.json.bad.new",
        ] {
            std::fs::write(store.folder.join(left), "made-up token of a").unwrap();
        }
        store.remove("environment-a").unwrap();
        assert_eq!(files(&store), Vec::<String>::new());
    }

    #[test]
    fn an_entry_that_cannot_be_read_does_not_lose_the_others() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        store.save(&session("a")).unwrap();
        store.save(&session("b")).unwrap();
        let kept = std::fs::read_to_string(store.file()).unwrap();
        let kept = kept.replace("\"Machine a\"", "7");
        std::fs::write(store.file(), &kept).unwrap();
        assert_eq!(store.load(), Some(session("b")));
        assert_eq!(store.machines().len(), 1);
        // The next write keeps what it cannot understand beside.
        store.save(&session("c")).unwrap();
        assert_eq!(files(&store), ["sessions.json", "sessions.json.bad"]);
        let aside = std::fs::read_to_string(beside(&store.file(), "bad")).unwrap();
        assert!(aside.contains("token of a"), "{aside}");
        assert!(!aside.contains("token of b"), "{aside}");
        // Removing another server keeps what was set aside of this one, and nothing of that one.
        store.remove("environment-b").unwrap();
        assert_eq!(files(&store), ["sessions.json", "sessions.json.bad"]);
        let aside = std::fs::read_to_string(beside(&store.file(), "bad")).unwrap();
        assert!(aside.contains("token of a"), "{aside}");
        assert!(!aside.contains("token of b"), "{aside}");
        assert!(!aside.contains("token of c"), "{aside}");
        store.remove("environment-a").unwrap();
        assert_eq!(files(&store), ["sessions.json"]);
        let kept = std::fs::read_to_string(store.file()).unwrap();
        assert!(!kept.contains("token of a"), "{kept}");
    }

    /// The test itself in a shell that lets no file grow, as on a full disk.
    #[cfg(unix)]
    #[test]
    fn a_write_that_fails_leaves_the_file_as_it_was() {
        const FOLDER: &str = "TALIA_TEST_FULL_DISK";
        if let Some(folder) = std::env::var_os(FOLDER) {
            assert!(Store::new(folder).save(&session("c")).is_err());
            return;
        }
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        store.save(&session("a")).unwrap();
        store.save(&session("b")).unwrap();
        let kept = std::fs::read_to_string(store.file()).unwrap();
        // With an entry that cannot be read, a copy is set aside too.
        let kept = kept.replace("\"Machine a\"", "7");
        std::fs::write(store.file(), &kept).unwrap();
        let name = "store::tests::a_write_that_fails_leaves_the_file_as_it_was";
        let run = std::process::Command::new("sh")
            .args(["-c", "trap '' XFSZ; ulimit -f 0; exec \"$@\"", "sh"])
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", name])
            .env(FOLDER, &store.folder)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success() && said.contains("1 passed"), "{said}");
        assert_eq!(std::fs::read_to_string(store.file()).unwrap(), kept);
        assert_eq!(store.load(), Some(session("b")));
    }

    #[test]
    fn a_file_that_cannot_be_understood_can_be_paired_over() {
        // The second one is not even text.
        for broken in [&b"{"[..], &b"\xff\xfe"[..]] {
            for old in [false, true] {
                let home = tempfile::tempdir().unwrap();
                let store = Store::in_home(home.path());
                std::fs::create_dir_all(&store.folder).unwrap();
                let file = if old { store.old_file() } else { store.file() };
                std::fs::write(&file, broken).unwrap();
                assert_eq!(store.load(), None);
                store.save(&session("a")).unwrap();
                assert_eq!(store.load(), Some(session("a")));
                assert_eq!(std::fs::read(beside(&file, "bad")).unwrap(), broken);
                store.remove("environment-a").unwrap();
                assert_eq!(files(&store), Vec::<String>::new());
            }
        }
    }

    #[test]
    fn an_older_session_that_cannot_be_opened_is_not_removed() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        // A folder in its place: the system will not read it, whoever asks.
        std::fs::create_dir_all(store.old_file()).unwrap();
        assert!(store.save(&session("a")).is_err());
        assert!(store.remove("environment-a").is_err());
        assert_eq!(files(&store), ["session.json"]);
    }

    #[cfg(unix)]
    #[test]
    fn the_folder_is_only_its_owners() {
        use std::os::unix::fs::PermissionsExt as _;

        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        let mode = |path: &Path| {
            let found = std::fs::metadata(path).unwrap();
            found.permissions().mode() & 0o777
        };
        let open = std::fs::Permissions::from_mode(0o755);
        store.save(&session("a")).unwrap();
        assert_eq!(mode(&store.folder), 0o700);
        // One that was there before is closed too, and the copy of a file that was open.
        std::fs::set_permissions(&store.folder, open.clone()).unwrap();
        std::fs::write(store.file(), "{").unwrap();
        std::fs::set_permissions(store.file(), open).unwrap();
        store.save(&session("a")).unwrap();
        assert_eq!(mode(&store.folder), 0o700);
        assert_eq!(mode(&beside(&store.file(), "bad")), 0o600);
    }

    #[test]
    fn a_saved_server_at_another_address_is_told() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        assert_eq!(store.elsewhere(&session("a")), None);
        store.save(&session("a")).unwrap();
        assert_eq!(store.elsewhere(&session("a")), None);
        assert_eq!(store.elsewhere(&session("b")), None);
        let mut moved = session("a");
        moved.origin = "http://a.example".into();
        assert_eq!(store.elsewhere(&moved), Some(session("a").origin));
    }

    /// A vault in memory, of which each call can be refused by itself.
    #[derive(Debug, Default)]
    struct Memory {
        entries: Mutex<BTreeMap<String, String>>,
        refused: Mutex<Vec<&'static str>>,
        /// Where the lock is that has to be held for a change.
        folder: PathBuf,
    }

    impl Memory {
        fn refuse(&self, call: &'static str) {
            self.refused.lock().unwrap().push(call);
        }

        fn allow(&self) {
            self.refused.lock().unwrap().clear();
        }

        fn entries(&self) -> Vec<(String, String)> {
            let entries = self.entries.lock().unwrap();
            let entries = entries.iter();
            entries.map(|(a, t)| (a.clone(), t.clone())).collect()
        }

        fn asked(&self, call: &str) -> io::Result<()> {
            if self.refused.lock().unwrap().contains(&call) {
                return Err(io::Error::other("the user said no"));
            }
            Ok(())
        }

        fn changes(&self) {
            let other = std::fs::File::open(self.folder.join("lock")).unwrap();
            assert!(other.try_lock().is_err(), "changed without the lock");
        }
    }

    impl Vault for Memory {
        fn get(&self, account: &str) -> io::Result<Option<String>> {
            self.asked("get")?;
            Ok(self.entries.lock().unwrap().get(account).cloned())
        }

        fn set(&self, account: &str, token: &str) -> io::Result<()> {
            self.changes();
            self.asked("set")?;
            let mut entries = self.entries.lock().unwrap();
            entries.insert(account.to_owned(), token.to_owned());
            Ok(())
        }

        fn delete(&self, account: &str) -> io::Result<bool> {
            self.changes();
            self.asked("delete")?;
            // As where there is no keychain: nothing is looked at.
            if self.refused.lock().unwrap().contains(&"keychain") {
                return Ok(false);
            }
            self.entries.lock().unwrap().remove(account);
            Ok(true)
        }
    }

    /// A home with a store that keeps tokens in a vault, and one that does not.
    fn with_vault() -> (tempfile::TempDir, Store, Store, Arc<Memory>) {
        let home = tempfile::tempdir().unwrap();
        let plain = Store::in_home(home.path());
        let memory = Arc::new(Memory {
            folder: plain.folder.clone(),
            ..Memory::default()
        });
        let store = plain.clone().kept_in(memory.clone());
        (home, store, plain, memory)
    }

    fn entry(session: &Session) -> (String, String) {
        let account = format!("{} {}", session.environment_id, session.origin);
        (account, session.token.0.clone())
    }

    fn text(store: &Store) -> String {
        std::fs::read_to_string(store.file()).unwrap()
    }

    /// Lets no new file of sessions be written, until it is taken away.
    fn block(store: &Store) -> PathBuf {
        let new = beside(&store.file(), "new");
        std::fs::create_dir_all(new.join("in the way")).unwrap();
        new
    }

    fn why(store: &Store) -> Locked {
        store.current().unwrap().unwrap_err().why
    }

    #[test]
    fn tokens_are_in_the_vault_and_not_in_the_file() {
        let (_home, store, _, memory) = with_vault();
        assert!(store.asks());
        store.save(&session("a")).unwrap();
        store.save(&session("b")).unwrap();
        assert!(!text(&store).contains("made-up"), "{}", text(&store));
        assert_eq!(
            memory.entries(),
            [entry(&session("a")), entry(&session("b"))]
        );
        assert_eq!(store.load(), Some(session("b")));
        let a = store.switch("environment-a").unwrap().unwrap();
        assert_eq!(a, Ok(session("a")));
        store.remove("environment-a").unwrap();
        assert_eq!(memory.entries(), [entry(&session("b"))]);
        store.remove("environment-b").unwrap();
        assert_eq!(memory.entries(), []);
        assert_eq!(files(&store), Vec::<String>::new());
        // Nothing of one part runs into the next.
        assert_ne!(account("ab", "c"), account("a", "bc"));
    }

    #[test]
    fn a_renewed_token_goes_into_the_vault_or_nowhere() {
        let (_home, store, plain, memory) = with_vault();
        store.save(&session("a")).unwrap();
        let renewed = Session {
            token: "a newer one".into(),
            ..session("a")
        };
        let before = text(&store);
        memory.refuse("set");
        assert!(store.renew(&renewed).is_err());
        assert_eq!(text(&store), before);
        assert_eq!(store.load(), Some(session("a")));
        memory.allow();
        assert!(store.renew(&renewed).unwrap());
        assert_eq!(text(&store), before);
        assert_eq!(memory.entries(), [entry(&renewed)]);
        assert_eq!(store.load(), Some(renewed.clone()));

        // One that is in the file, as the vault once refused it: it leaves the file.
        store.remove("environment-a").unwrap();
        plain.save(&session("a")).unwrap();
        memory.refuse("set");
        assert!(store.renew(&renewed).is_err());
        assert_eq!(store.load(), Some(session("a")));
        memory.allow();
        // Where that cannot be written, the one before is still the one that counts.
        let blocked = block(&store);
        assert!(store.renew(&renewed).is_err());
        assert_eq!(store.load(), Some(session("a")));
        std::fs::remove_dir_all(blocked).unwrap();
        assert!(store.renew(&renewed).unwrap());
        assert_eq!(store.load(), Some(renewed.clone()));
        assert!(!text(&store).contains(&renewed.token.0));
    }

    #[test]
    fn a_token_that_is_not_given_leaves_the_server_listed() {
        let (_home, store, _, memory) = with_vault();
        store.save(&session("a")).unwrap();
        memory.refuse("get");
        let unopened = store.current().unwrap().unwrap_err();
        assert_eq!(unopened.environment_id, "environment-a");
        assert_eq!(unopened.label, "Machine a");
        assert_eq!(unopened.why, Locked::Refused("the user said no".into()));
        assert_eq!(store.load(), None);
        assert_eq!(store.machines().len(), 1);
        assert_eq!(unopened.origin, session("a").origin);
        assert!(unopened.session().token.is_empty());
        memory.allow();
        assert_eq!(store.load(), Some(session("a")));
        // Not asked for: it is as it was with the one before.
        let refused = Locked::Refused("the user said no".into());
        let unasked = store.open_unasked("environment-a", refused.clone());
        assert_eq!(unasked.unwrap().unwrap_err().why, refused);
        // The token is another address's, or gone: there is none to give.
        let moved = text(&store).replace("https://a.example", "https://b.example");
        std::fs::write(store.file(), moved).unwrap();
        assert_eq!(why(&store), Locked::Gone);
    }

    #[test]
    fn a_new_address_that_is_not_written_loses_nothing() {
        let (_home, store, _, memory) = with_vault();
        store.save(&session("a")).unwrap();
        let kept = text(&store);
        let mut moved = session("a");
        moved.origin = "https://moved.example".into();
        moved.token = "a second made-up token".into();
        let way = block(&store);
        assert!(store.save(&moved).is_err());
        assert_eq!(memory.entries(), [entry(&session("a"))]);
        assert_eq!(text(&store), kept);
        std::fs::remove_dir_all(way).unwrap();
        store.save(&moved).unwrap();
        assert_eq!(memory.entries(), [entry(&moved)]);
        assert_eq!(store.load(), Some(moved));
    }

    #[test]
    fn a_failed_pairing_drops_only_what_no_file_names() {
        let (_home, store, _, memory) = with_vault();
        let way = block(&store);
        assert!(store.save(&session("a")).is_err());
        assert_eq!(memory.entries(), []);
        std::fs::remove_dir_all(way).unwrap();
        store.save(&session("a")).unwrap();
        let mut again = session("a");
        again.token = "a second made-up token".into();
        let way = block(&store);
        assert!(store.save(&again).is_err());
        // The file names it: the new token, which is good, stays.
        assert_eq!(memory.entries(), [entry(&again)]);
        std::fs::remove_dir_all(way).unwrap();
        // One that the vault does not take changes nothing.
        let kept = text(&store);
        memory.refuse("set");
        assert!(store.save(&session("b")).is_err());
        assert_eq!(text(&store), kept);
        assert_eq!(memory.entries(), [entry(&again)]);
    }

    #[test]
    fn a_write_that_fails_after_the_new_file_is_in_place_keeps_its_token() {
        let (_home, store, _, memory) = with_vault();
        store.save(&session("a")).unwrap();
        // A folder where the older file was: it is removed after the new one is in place.
        std::fs::create_dir_all(store.old_file().join("in the way")).unwrap();
        let mut moved = session("a");
        moved.origin = "https://moved.example".into();
        assert!(store.save(&moved).is_err());
        assert!(text(&store).contains("moved.example"));
        assert!(memory.entries().contains(&entry(&moved)));
    }

    #[test]
    fn a_removal_that_fails_can_be_made_again() {
        let (_home, store, _, memory) = with_vault();
        store.save(&session("a")).unwrap();
        memory.refuse("delete");
        assert!(store.remove("environment-a").is_err());
        assert_eq!(store.load(), Some(session("a")));
        memory.allow();
        let way = block(&store);
        let said = store.remove("environment-a").unwrap_err().to_string();
        assert!(
            said.starts_with("Its token is gone, remove it again"),
            "{said}"
        );
        assert_eq!(memory.entries(), []);
        assert_eq!(store.machines().len(), 1);
        std::fs::remove_dir_all(way).unwrap();
        store.remove("environment-a").unwrap();
        assert_eq!(store.machines(), []);
    }

    #[test]
    fn an_app_without_the_vault_leaves_its_tokens_alone() {
        let (_home, store, plain, memory) = with_vault();
        store.save(&session("a")).unwrap();
        assert!(!plain.asks());
        assert_eq!(why(&plain), Locked::ElsewhereKept);
        assert_eq!(plain.load(), None);
        let said = plain.remove("environment-a").unwrap_err().to_string();
        assert!(said.contains("signed talia"), "{said}");
        assert_eq!(plain.machines().len(), 1);
        // What it pairs itself is in the file, until the signed one starts.
        plain.save(&session("b")).unwrap();
        assert!(text(&plain).contains("token of b"));
        store.settle().unwrap();
        assert!(!text(&store).contains("made-up"), "{}", text(&store));
        assert_eq!(
            memory.entries(),
            [entry(&session("a")), entry(&session("b"))]
        );
    }

    #[test]
    fn an_older_session_moves_after_the_start() {
        let (_home, store, plain, memory) = with_vault();
        std::fs::create_dir_all(&plain.folder).unwrap();
        let old = as_the_older_version_wrote(&session("a"));
        std::fs::write(plain.old_file(), old).unwrap();
        // One the vault does not take stays where it is.
        memory.refuse("set");
        assert!(store.settle().unwrap());
        assert!(text(&store).contains("token of a"));
        assert_eq!(store.load(), Some(session("a")));
        memory.allow();
        assert!(!store.settle().unwrap());
        assert!(!text(&store).contains("made-up"), "{}", text(&store));
        assert_eq!(files(&store), ["keychain-entries", "sessions.json"]);
        assert_eq!(store.load(), Some(session("a")));
    }

    #[test]
    fn what_is_set_aside_has_no_token_that_was_moved() {
        let (_home, store, plain, memory) = with_vault();
        plain.save(&session("a")).unwrap();
        plain.save(&session("b")).unwrap();
        let broken = text(&plain).replace("\"Machine a\"", "7");
        std::fs::write(plain.file(), broken).unwrap();
        store.settle().unwrap();
        assert_eq!(memory.entries(), [entry(&session("b"))]);
        let aside = std::fs::read_to_string(beside(&store.file(), "bad")).unwrap();
        assert!(aside.contains("token of a"), "{aside}");
        assert!(!aside.contains("token of b"), "{aside}");
    }

    #[test]
    fn a_removed_entry_that_cannot_be_read_takes_its_token_along() {
        let (_home, store, _, memory) = with_vault();
        store.save(&session("a")).unwrap();
        let broken = text(&store).replace("\"Machine a\"", "7");
        std::fs::write(store.file(), broken).unwrap();
        // It is kept while a file names it.
        store.settle().unwrap();
        assert_eq!(memory.entries(), [entry(&session("a"))]);
        store.remove("environment-a").unwrap();
        assert_eq!(memory.entries(), []);
        assert_eq!(files(&store), Vec::<String>::new());
    }

    #[test]
    fn only_entries_made_from_here_that_nothing_names_are_swept() {
        let (_home, store, _, memory) = with_vault();
        store.save(&session("a")).unwrap();
        store.save(&session("b")).unwrap();
        // One that is not given up when its server moves stays behind.
        let mut moved = session("a");
        moved.origin = "https://moved.example".into();
        memory.refuse("delete");
        store.save(&moved).unwrap();
        assert_eq!(memory.entries().len(), 3);
        memory.allow();
        // Another home's.
        let other = ("environment-z https://z.example".to_owned(), "z".to_owned());
        { memory.entries.lock().unwrap() }.insert(other.0.clone(), other.1.clone());
        // While a file cannot be taken apart, nothing is known to be left over.
        // The same for a file of a shape that is not known here, as a later version's may be.
        for unknown in [
            "{",
            "{}",
            r#"{"sessions":[{"environmentId":"environment-a"}]}"#,
            r#"{"version":2,"servers":[]}"#,
        ] {
            std::fs::write(beside(&store.file(), "bad"), unknown).unwrap();
            store.settle().unwrap();
            assert_eq!(memory.entries().len(), 4, "{unknown}");
        }
        std::fs::remove_file(beside(&store.file(), "bad")).unwrap();
        store.settle().unwrap();
        assert_eq!(
            memory.entries(),
            [entry(&moved), entry(&session("b")), other]
        );
    }

    #[test]
    fn what_an_interrupted_write_left_is_cleared_at_the_start() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        assert!(!store.settle().unwrap());
        assert!(!store.folder.exists());
        std::fs::create_dir_all(&store.folder).unwrap();
        let old = as_the_older_version_wrote(&session("a"));
        // Alone, the older file is what counts.
        std::fs::write(store.old_file(), &old).unwrap();
        store.settle().unwrap();
        assert_eq!(files(&store), ["session.json"]);
        store.save(&session("b")).unwrap();
        for left in ["session.json", "sessions.json.new", "session.json.new"] {
            std::fs::write(store.folder.join(left), &old).unwrap();
        }
        store.settle().unwrap();
        assert_eq!(files(&store), ["sessions.json"]);
        assert_eq!(store.machines().len(), 2);
    }

    #[test]
    fn an_entry_stays_written_down_until_it_is_looked_for() {
        let (_home, store, _, memory) = with_vault();
        store.save(&session("a")).unwrap();
        memory.refuse("keychain");
        store.remove("environment-a").unwrap();
        assert_eq!(files(&store), ["keychain-entries"]);
        memory.allow();
        store.settle().unwrap();
        assert_eq!(memory.entries(), []);
        assert_eq!(files(&store), Vec::<String>::new());
        // A note that cannot be understood is not written over.
        std::fs::write(store.folder.join(MADE), "{").unwrap();
        assert!(store.save(&session("b")).is_err());
        assert_eq!(
            std::fs::read_to_string(store.folder.join(MADE)).unwrap(),
            "{"
        );
        assert_eq!(memory.entries(), []);
    }

    #[test]
    fn a_thread_that_must_not_wait_is_told_that_another_holds_the_lock() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        // Nobody can hold a lock in a folder that is not there, and none is made for the question.
        assert!(store.try_hold().is_some() && !store.folder.exists());
        store.save(&session("a")).unwrap();
        // A process that another test starts has a copy of the lock's file for a moment.
        let hold = || {
            let start = std::time::Instant::now();
            loop {
                if let Some(held) = store.try_hold() {
                    return held;
                }
                let waited = start.elapsed();
                assert!(waited.as_secs() < 60, "the lock is not let go of");
                std::thread::yield_now();
            }
        };
        let held = hold();
        assert!(store.try_hold().is_none());
        // What holds it does not wait for itself.
        held.save(&session("b")).unwrap();
        drop(held);
        drop(hold());
        assert_eq!(store.load(), Some(session("b")));
    }

    #[test]
    fn only_a_signed_app_asks_for_the_vault() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::for_app(home.path(), false, || panic!("asked for"));
        assert!(!store.asks());
        let memory = || Some(Arc::new(Memory::default()) as Arc<dyn Vault>);
        assert!(Store::for_app(home.path(), true, memory).asks());
        // Nothing but a signed app on a Mac is one, and no team is named yet.
        assert!(!Store::of_user(home.path()).asks());
    }

    #[test]
    fn the_signature_has_to_name_a_team() {
        assert_eq!(requirement(""), None);
        assert_eq!(requirement("abcde12345"), None);
        assert_eq!(requirement("A\" or true"), None);
        let wanted = requirement("ABCDE12345").unwrap();
        assert!(wanted.starts_with("anchor apple generic and identifier "));
        assert!(wanted.ends_with("certificate leaf[subject.OU] = \"ABCDE12345\""));
        assert!(TEAM.is_empty() || requirement(TEAM).is_some());
    }

    #[test]
    fn no_keychain_is_nothing_to_delete() {
        assert_eq!(nothing_there(-25_300), Some(true));
        assert_eq!([-25_294, -25_307].map(nothing_there), [Some(false); 2]);
        // Cancelled, not allowed, locked.
        assert_eq!([-128, -25_293, -25_308].map(nothing_there), [None; 3]);
    }
}
