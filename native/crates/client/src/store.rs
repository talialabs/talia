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

    /// The folder, which only its owner can look into.
    pub(crate) fn make_folder(&self) -> io::Result<()> {
        let mut folder = std::fs::DirBuilder::new();
        folder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o700);
        folder.create(&self.folder)
    }

    fn write(&self, all: &Sessions) -> io::Result<()> {
        // What an interrupted write of this or an older version left holds tokens.
        let new = beside(&self.file(), "new");
        remove(&new)?;
        remove(&beside(&self.old_file(), "new"))?;
        // What cannot all be understood is kept beside, not written over.
        if let Some(file) = self.kept()?.lossy {
            std::fs::rename(&file, beside(&file, "bad"))?;
        }
        if all.sessions.is_empty() {
            // The older file first: were it left alone, it would count again.
            remove(&self.old_file())?;
            return remove(&self.file());
        }
        self.make_folder()?;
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

    /// Where a server of this session's id is saved, when that is another address. Whoever answers
    /// there can claim any id.
    #[must_use]
    pub fn elsewhere(&self, session: &Session) -> Option<String> {
        let mut known = self.read().ok()?.sessions.into_iter();
        let known = known.find(|known| known.environment_id == session.environment_id)?;
        (known.origin != session.origin).then_some(known.origin)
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
        self.write(&all)?;
        // A file that was set aside may hold the token too.
        remove(&beside(&self.file(), "bad"))?;
        remove(&beside(&self.old_file(), "bad"))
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
        let sessions: Vec<Session> = { entries.into_iter() }
            .filter_map(|entry| serde_json::from_value(entry).ok())
            .collect();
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
                    sessions: vec![session],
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
    fn nothing_an_interrupted_write_left_outlives_a_removal() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        store.save(&session("a")).unwrap();
        for left in ["sessions.json.new", "session.json.new"] {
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
        assert_eq!(aside, kept);
        store.remove("environment-b").unwrap();
        assert_eq!(files(&store), ["sessions.json"]);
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
        store.save(&session("a")).unwrap();
        let mode = std::fs::metadata(&store.folder)
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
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
}
