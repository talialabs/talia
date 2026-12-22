//! The sessions on disk: one file with every paired server, readable by its owner alone. All that
//! keeps a token is here.
//!
//! In the app a person runs on a Mac ([`Store::of_user`]) the tokens are in the login Keychain and
//! the file has an empty one in their place. A token is kept under the server's id and address, so
//! that an address changed in the file finds none.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// What opens a server without pairing again.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub origin: String,
    /// The server that gave the token. Another one at the same address must not get it.
    pub environment_id: String,
    pub label: String,
    pub token: String,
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
#[derive(Default, Serialize, Deserialize)]
struct Sessions {
    /// The environment id of the one shown last.
    current: String,
    /// In the order they were paired.
    sessions: Vec<Session>,
}

impl Sessions {
    fn current(&self) -> Option<&Session> {
        let mut all = self.sessions.iter();
        let chosen = all.find(|session| session.environment_id == self.current);
        chosen.or_else(|| self.sessions.first())
    }
}

/// Keeps tokens somewhere else than the file.
trait Vault: std::fmt::Debug + Send + Sync {
    /// None when nothing is kept under this name.
    fn get(&self, account: &str) -> io::Result<Option<String>>;
    fn set(&self, account: &str, token: &str) -> io::Result<()>;
    /// Nothing to delete is no error.
    fn delete(&self, account: &str) -> io::Result<()>;
}

/// The name a session's token is kept under.
fn account(session: &Session) -> String {
    format!("{} {}", session.environment_id, session.origin)
}

/// The login Keychain: one generic password a server.
#[cfg(target_os = "macos")]
mod keychain {
    use std::io;

    use security_framework::base::Error;
    use security_framework::passwords::{
        delete_generic_password, get_generic_password, set_generic_password,
    };

    const SERVICE: &str = "dev.talialabs.talia.native";
    /// `errSecItemNotFound`.
    const NOT_FOUND: i32 = -25_300;

    #[derive(Debug)]
    pub(super) struct Keychain;

    fn found<T>(result: Result<T, Error>) -> io::Result<Option<T>> {
        match result {
            Ok(value) => Ok(Some(value)),
            Err(error) if error.code() == NOT_FOUND => Ok(None),
            Err(error) => Err(io::Error::other(format!("The Keychain: {error}"))),
        }
    }

    impl super::Vault for Keychain {
        fn get(&self, account: &str) -> io::Result<Option<String>> {
            let bytes = found(get_generic_password(SERVICE, account))?;
            bytes
                .map(|bytes| String::from_utf8(bytes).map_err(io::Error::other))
                .transpose()
        }

        fn set(&self, account: &str, token: &str) -> io::Result<()> {
            found(set_generic_password(SERVICE, account, token.as_bytes())).map(drop)
        }

        fn delete(&self, account: &str) -> io::Result<()> {
            found(delete_generic_password(SERVICE, account)).map(drop)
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

#[derive(Clone, Debug)]
pub struct Store {
    folder: PathBuf,
    /// Where the tokens are, if not in the file.
    vault: Option<Arc<dyn Vault>>,
}

impl Store {
    #[must_use]
    pub fn new(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: folder.into(),
            vault: None,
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

    /// The store of the app a person runs: [`Store::in_home`] with the tokens in the system's own
    /// keeping where it has one that is used here, which is the Keychain of a Mac. Tests and pictures
    /// use the others, so that they leave no trace there.
    #[must_use]
    pub fn of_user(home: &Path) -> Self {
        Self {
            vault: system_vault(),
            ..Self::in_home(home)
        }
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

    /// Fails only when a file is there and the system will not give it: writing then would lose the
    /// sessions in it. A file that cannot be understood counts as none: pairing again is the way out.
    fn read(&self) -> io::Result<Sessions> {
        match std::fs::read_to_string(self.file()) {
            Ok(text) => Ok(serde_json::from_str(&text).unwrap_or_default()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let old = std::fs::read_to_string(self.old_file()).ok();
                let old = old.and_then(|text| serde_json::from_str::<Session>(&text).ok());
                Ok(old.map_or_else(Sessions::default, |session| Sessions {
                    current: session.environment_id.clone(),
                    sessions: vec![session],
                }))
            }
            Err(error) => Err(error),
        }
    }

    /// Writes the file. A token that still lies in it, left by an older version of this app, is moved
    /// to the vault; one the vault will not take stays, rather than be lost. Only what a person does
    /// writes: a start alone never opens the Keychain for it (`scripts/mac-trial` starts the app with
    /// an old file in a home of its own, where there is no Keychain).
    fn write(&self, all: &mut Sessions) -> io::Result<()> {
        if let Some(vault) = &self.vault {
            for session in &mut all.sessions {
                if !session.token.is_empty() && vault.set(&account(session), &session.token).is_ok()
                {
                    session.token.clear();
                }
            }
        }
        if all.sessions.is_empty() {
            remove(&self.file())?;
            return remove(&self.old_file());
        }
        std::fs::create_dir_all(&self.folder)?;
        let new = self.folder.join("sessions.json.new");
        // Left by a write that was cut off; its mode would stay as it is.
        remove(&new)?;
        let mut options = std::fs::File::options();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&new)?;
        let value = serde_json::to_value(&*all)?;
        file.write_all(talia_json::stringify(&value).as_bytes())?;
        file.sync_all()?;
        std::fs::rename(new, self.file())?;
        // Its token is in the new file now, or the server was removed.
        remove(&self.old_file())
    }

    /// Puts the token in its place again. Without it the server answers that it needs a new pairing
    /// link.
    fn with_token(&self, mut session: Session) -> Session {
        if session.token.is_empty()
            && let Some(vault) = &self.vault
            && let Ok(Some(token)) = vault.get(&account(&session))
        {
            session.token = token;
        }
        session
    }

    /// The session of the server that was shown last.
    #[must_use]
    pub fn load(&self) -> Option<Session> {
        let all = self.read().ok()?;
        Some(self.with_token(all.current().cloned()?))
    }

    /// Every paired server, in the order they were paired.
    #[must_use]
    pub fn machines(&self) -> Vec<Machine> {
        let all = self.read().unwrap_or_default();
        let current = { all.current() }.map(|session| session.environment_id.clone());
        { all.sessions.into_iter() }
            .map(|session| Machine {
                current: current.as_ref() == Some(&session.environment_id),
                environment_id: session.environment_id,
                label: session.label,
                origin: session.origin,
            })
            .collect()
    }

    /// Adds a server, or replaces what there was of it, and makes it the current one.
    ///
    /// # Errors
    /// When the file cannot be read or written, or the vault does not take the token: then nothing
    /// is kept.
    pub fn save(&self, session: &Session) -> io::Result<()> {
        let mut all = self.read()?;
        let mut kept = session.clone();
        if let Some(vault) = &self.vault {
            vault.set(&account(session), &session.token)?;
            kept.token.clear();
        }
        all.current.clone_from(&session.environment_id);
        let mut known = all.sessions.iter_mut();
        match known.find(|known| known.environment_id == session.environment_id) {
            Some(known) => {
                if let Some(vault) = &self.vault
                    && account(known) != account(&kept)
                {
                    // The new token is kept; an old one left behind opens nothing new.
                    let _ = vault.delete(&account(known));
                }
                *known = kept;
            }
            None => all.sessions.push(kept),
        }
        self.write(&mut all)
    }

    /// Makes a paired server the current one and gives its session.
    ///
    /// # Errors
    /// When the file cannot be read or written.
    pub fn switch(&self, environment_id: &str) -> io::Result<Option<Session>> {
        let mut all = self.read()?;
        let mut known = all.sessions.iter();
        let Some(session) = known.find(|session| session.environment_id == environment_id) else {
            return Ok(None);
        };
        let session = session.clone();
        all.current.clone_from(&session.environment_id);
        self.write(&mut all)?;
        Ok(Some(self.with_token(session)))
    }

    /// Forgets a paired server and its token.
    ///
    /// # Errors
    /// When the file cannot be read or written, or the vault does not give the token up: then the
    /// server stays listed.
    pub fn remove(&self, environment_id: &str) -> io::Result<()> {
        let mut all = self.read()?;
        if let Some(vault) = &self.vault {
            let gone = all.sessions.iter();
            for session in gone.filter(|session| session.environment_id == environment_id) {
                vault.delete(&account(session))?;
            }
        }
        { &mut all.sessions }.retain(|session| session.environment_id != environment_id);
        if all.current == environment_id {
            let first = all.sessions.first();
            all.current = first.map_or_else(String::new, |session| session.environment_id.clone());
        }
        self.write(&mut all)
    }
}

/// Removes a file that may not be there.
fn remove(file: &Path) -> io::Result<()> {
    match std::fs::remove_file(file) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    fn session(name: &str) -> Session {
        Session {
            origin: format!("https://{name}.example"),
            environment_id: format!("environment-{name}"),
            label: format!("Machine {name}"),
            token: format!("made-up token of {name}"),
        }
    }

    fn files(store: &Store) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&store.folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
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
        assert_eq!(store.switch("environment-a").unwrap(), Some(session("a")));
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

    #[test]
    fn the_session_of_an_older_version_goes_on_working() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        std::fs::create_dir_all(&store.folder).unwrap();
        let old = serde_json::to_string(&session("a")).unwrap();
        std::fs::write(store.old_file(), old).unwrap();
        assert_eq!(store.load(), Some(session("a")));
        assert_eq!(store.machines().len(), 1);
        // Reading changes nothing.
        assert_eq!(files(&store), ["session.json"]);
        store.save(&session("b")).unwrap();
        assert_eq!(files(&store), ["sessions.json"]);
        assert_eq!(store.machines().len(), 2);
        assert_eq!(store.switch("environment-a").unwrap(), Some(session("a")));
    }

    #[test]
    fn a_file_that_cannot_be_understood_can_be_paired_over() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        std::fs::create_dir_all(&store.folder).unwrap();
        std::fs::write(store.file(), "{").unwrap();
        assert_eq!(store.load(), None);
        store.save(&session("a")).unwrap();
        assert_eq!(store.load(), Some(session("a")));
    }

    /// A vault in memory, which can be told to take and give nothing.
    #[derive(Debug, Default)]
    struct Memory {
        kept: Mutex<BTreeMap<String, String>>,
        refuses: AtomicBool,
    }

    impl Memory {
        fn open(&self) -> io::Result<std::sync::MutexGuard<'_, BTreeMap<String, String>>> {
            if self.refuses.load(Ordering::Relaxed) {
                return Err(io::Error::other("refused"));
            }
            Ok(self.kept.lock().unwrap())
        }

        fn tokens(&self) -> Vec<String> {
            self.kept.lock().unwrap().values().cloned().collect()
        }
    }

    impl Vault for Memory {
        fn get(&self, account: &str) -> io::Result<Option<String>> {
            Ok(self.open()?.get(account).cloned())
        }

        fn set(&self, account: &str, token: &str) -> io::Result<()> {
            self.open()?.insert(account.to_owned(), token.to_owned());
            Ok(())
        }

        fn delete(&self, account: &str) -> io::Result<()> {
            self.open()?.remove(account);
            Ok(())
        }
    }

    fn with_vault(home: &Path) -> (Store, Arc<Memory>) {
        let vault = Arc::new(Memory::default());
        let mut store = Store::in_home(home);
        store.vault = Some(Arc::clone(&vault) as Arc<dyn Vault>);
        (store, vault)
    }

    fn written(store: &Store) -> String {
        std::fs::read_to_string(store.file()).unwrap()
    }

    #[test]
    fn with_a_vault_no_token_is_in_the_file() {
        let home = tempfile::tempdir().unwrap();
        let (store, vault) = with_vault(home.path());
        store.save(&session("a")).unwrap();
        store.save(&session("b")).unwrap();
        assert!(!written(&store).contains("made-up"), "{}", written(&store));
        assert_eq!(store.load(), Some(session("b")));
        assert_eq!(store.switch("environment-a").unwrap(), Some(session("a")));
        assert_eq!(vault.tokens().len(), 2);
        // Another address for the same server: what was kept for the old one goes.
        let mut moved = session("a");
        moved.origin = "https://elsewhere.example".into();
        moved.token = "a second made-up token".into();
        store.save(&moved).unwrap();
        assert_eq!(store.load(), Some(moved));
        assert_eq!(
            vault.tokens(),
            ["a second made-up token", "made-up token of b"]
        );
        store.remove("environment-a").unwrap();
        store.remove("environment-b").unwrap();
        assert_eq!(vault.tokens(), Vec::<String>::new());
    }

    #[test]
    fn a_token_is_not_found_for_an_address_changed_in_the_file() {
        let home = tempfile::tempdir().unwrap();
        let (store, _vault) = with_vault(home.path());
        store.save(&session("a")).unwrap();
        let changed = written(&store).replace("a.example", "elsewhere.example");
        std::fs::write(store.file(), changed).unwrap();
        assert_eq!(store.load().unwrap().token, "");
    }

    #[test]
    fn a_token_left_in_a_file_moves_to_the_vault() {
        let home = tempfile::tempdir().unwrap();
        let (store, vault) = with_vault(home.path());
        std::fs::create_dir_all(&store.folder).unwrap();
        let old = serde_json::to_string(&session("a")).unwrap();
        std::fs::write(store.old_file(), &old).unwrap();
        // A start alone writes nothing.
        assert_eq!(store.load(), Some(session("a")));
        assert_eq!(files(&store), ["session.json"]);
        // One that takes nothing loses nothing.
        vault.refuses.store(true, Ordering::Relaxed);
        store.switch("environment-a").unwrap();
        assert!(written(&store).contains("made-up token of a"));
        vault.refuses.store(false, Ordering::Relaxed);
        assert_eq!(store.switch("environment-a").unwrap(), Some(session("a")));
        assert!(!written(&store).contains("made-up"));
        assert_eq!(files(&store), ["sessions.json"]);
        assert_eq!(vault.tokens(), ["made-up token of a"]);
    }

    #[test]
    fn a_vault_that_refuses_keeps_nothing_and_says_so() {
        let home = tempfile::tempdir().unwrap();
        let (store, vault) = with_vault(home.path());
        store.save(&session("a")).unwrap();
        vault.refuses.store(true, Ordering::Relaxed);
        assert!(store.save(&session("b")).is_err());
        assert!(store.remove("environment-a").is_err());
        assert_eq!(store.machines().len(), 1);
        assert!(!written(&store).contains("made-up"));
        // Listed, and without its token until the vault gives it again.
        assert_eq!(store.load().unwrap().token, "");
    }
}
