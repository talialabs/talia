//! The sessions on disk: one file with every paired server, readable by its owner alone. All that
//! keeps a token is here.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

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

#[derive(Clone, Debug)]
pub struct Store {
    folder: PathBuf,
}

impl Store {
    #[must_use]
    pub fn new(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: folder.into(),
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

    fn write(&self, all: &Sessions) -> io::Result<()> {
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
        let value = serde_json::to_value(all)?;
        file.write_all(talia_json::stringify(&value).as_bytes())?;
        file.sync_all()?;
        std::fs::rename(new, self.file())?;
        // Its token is in the new file now, or the server was removed.
        remove(&self.old_file())
    }

    /// The session of the server that was shown last.
    #[must_use]
    pub fn load(&self) -> Option<Session> {
        self.read().ok()?.current().cloned()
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
    /// When the file cannot be read or written.
    pub fn save(&self, session: &Session) -> io::Result<()> {
        let mut all = self.read()?;
        let mut known = all.sessions.iter_mut();
        match known.find(|known| known.environment_id == session.environment_id) {
            Some(known) => known.clone_from(session),
            None => all.sessions.push(session.clone()),
        }
        all.current.clone_from(&session.environment_id);
        self.write(&all)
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
        self.write(&all)?;
        Ok(Some(session))
    }

    /// Forgets a paired server and its token.
    ///
    /// # Errors
    /// When the file cannot be read or written.
    pub fn remove(&self, environment_id: &str) -> io::Result<()> {
        let mut all = self.read()?;
        { &mut all.sessions }.retain(|session| session.environment_id != environment_id);
        if all.current == environment_id {
            let first = all.sessions.first();
            all.current = first.map_or_else(String::new, |session| session.environment_id.clone());
        }
        self.write(&all)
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
}
