//! What an imported home has in common with the one it came from, for as long
//! as both are used: written once by the import, read by the server.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};

use serde::{Deserialize, Serialize};
use talia_app::{Feature, Need, Registry, ServerOptions};
use talia_kernel::ImportedWork;
use talia_model::{ThreadId, Timestamp};
use talia_store::Store;

use crate::error::{Error, Result, file};
use crate::merge::{Keys, Names, no_keys, removable, replace};
use crate::source::Source;

const FILE: &str = "imported.json";

/// An attempt names the session it ran in, also one the thread has left.
const NATIVE_SESSIONS: &str = "
SELECT json_extract(payload_json, '$.nativeThreadRef.nativeId')
FROM orchestration_v2_projection_provider_threads
WHERE json_valid(payload_json)
  AND json_type(payload_json, '$.nativeThreadRef.nativeId') = 'text'
UNION
SELECT json_extract(payload_json, '$.nativeThreadId')
FROM orchestration_v2_projection_run_attempts
WHERE json_valid(payload_json)
  AND json_type(payload_json, '$.nativeThreadId') = 'text'";

/// The same of the threads of the first generation that `which` picks: what each
/// resumes by. A newer `database` still has these, and nothing else of the
/// sessions that they had in the old format.
pub(crate) fn first_native_sessions(database: &str, which: &str) -> String {
    let resumes_by = "coalesce(json_extract(resume_cursor_json, '$.resume'),
                               json_extract(resume_cursor_json, '$.threadId'))";
    format!(
        "SELECT {resumes_by} FROM {database}.provider_session_runtime
         WHERE json_valid(resume_cursor_json) AND typeof({resumes_by}) = 'text' AND {which}"
    )
}

/// Where an installed upstream app keeps its data, below the user's home.
const OTHER_HOME: &str = ".t3";

/// `imported.json` in the state folder.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Shared {
    /// The home it came from.
    pub source: PathBuf,
    pub imported_at: String,
    pub threads: HashSet<String>,
    /// Sessions of the agents' own programs, whose transcripts the other server
    /// goes on writing.
    pub native_sessions: HashSet<String>,
    /// Worktrees and folders the threads work in, and where tasks have theirs.
    pub folders: HashSet<PathBuf>,
    /// Projects there that have another id here: the one here was made before,
    /// on the same folder.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub projects: BTreeMap<String, String>,
    /// What came after the first import, the oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub later: Vec<Later>,
    /// What came and leaves nothing behind when somebody removes it here.
    #[serde(default, skip_serializing_if = "Came::is_empty")]
    pub came: Came,
}

/// What another import does not bring again.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Came {
    /// Settings by their path and keybindings, as an import names them. Those of
    /// an import into a new talia are not noted.
    #[serde(default)]
    pub settings: BTreeSet<String>,
    #[serde(default)]
    pub rows: Keys,
    #[serde(default)]
    pub files: Names,
}

impl Came {
    /// Of an import that brought nothing yet, and will note what it brings.
    pub fn nothing_yet() -> Self {
        Self {
            rows: no_keys(),
            ..Self::default()
        }
    }

    /// Whether the row of `table` with this one key came.
    pub fn has(&self, table: &str, key: &str) -> bool {
        let key = serde_json::json!([key]).to_string();
        self.rows.get(table).is_some_and(|keys| keys.contains(&key))
    }

    fn is_empty(&self) -> bool {
        self.settings.is_empty() && self.rows.is_empty() && self.files.is_empty()
    }
}

/// An import into a talia in use. Its threads are among all of [`Shared`] too.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Later {
    pub source: PathBuf,
    pub imported_at: String,
    pub threads: HashSet<String>,
}

impl Shared {
    /// Notes the import of `theirs`, of which `threads` are new here. The others
    /// it has came before, or are of the same session of an agent and nobody's
    /// copy.
    pub fn add(&mut self, theirs: Self, threads: HashSet<String>) {
        self.threads.extend(threads.iter().cloned());
        self.native_sessions.extend(theirs.native_sessions);
        self.folders.extend(theirs.folders);
        self.later.push(Later {
            source: theirs.source,
            imported_at: theirs.imported_at,
            threads,
        });
    }

    /// When all came that `home` had, if that import did not note what of it a
    /// person may remove: none did before December 25, 2026.
    pub fn unnoted(&self, home: &Path) -> Option<&str> {
        { self.came.rows.is_empty() && self.source == home }.then_some(&*self.imported_at)
    }

    /// When a thread came, or the first of them.
    pub fn at(&self, thread_id: &str) -> &str {
        { self.later.iter().rev() }
            .find(|later| later.threads.contains(thread_id))
            .map_or(&self.imported_at, |later| &later.imported_at)
    }

    /// When a thread was imported; `None` for one that was not.
    pub fn since(&self, thread_id: &str) -> Option<&str> {
        { self.threads.contains(thread_id) }.then(|| self.at(thread_id))
    }

    pub async fn read_from(
        store: &Store,
        source: PathBuf,
        imported_at: String,
    ) -> Result<Self, talia_store::Error> {
        let texts = |sql: &'static str| {
            store.read(move |conn| -> Result<Vec<String>, talia_store::Error> {
                let mut statement = conn.prepare(sql)?;
                let rows = statement.query_map([], |row| row.get(0))?;
                Ok(rows.collect::<Result<_, _>>()?)
            })
        };
        let threads = texts(
            "SELECT thread_id FROM orchestration_v2_projection_threads
             UNION SELECT thread_id FROM projection_threads",
        );
        let native_sessions = texts(NATIVE_SESSIONS);
        let folders = texts(
            "SELECT json_extract(payload_json, '$.worktreePath')
             FROM orchestration_v2_projection_threads
             WHERE json_valid(payload_json)
               AND json_type(payload_json, '$.worktreePath') = 'text'
             UNION SELECT trim(worktree_path) FROM projection_threads
             WHERE trim(worktree_path) <> ''
             UNION SELECT root FROM task_folders
             UNION SELECT real_root FROM task_folders
             UNION SELECT workspace_root FROM projection_projects",
        );
        let rows = store.read(removable);
        Ok(Self {
            projects: BTreeMap::new(),
            later: Vec::new(),
            came: Came {
                settings: BTreeSet::new(),
                rows: rows.await?,
                files: Names::new(),
            },
            source,
            imported_at,
            threads: threads.await?.into_iter().collect(),
            native_sessions: native_sessions.await?.into_iter().collect(),
            folders: { folders.await?.into_iter() }
                .map(PathBuf::from)
                .flat_map(|folder| [fs::canonicalize(&folder).ok(), Some(folder)])
                .flatten()
                .collect(),
        })
    }

    pub fn write(&self, state: &Path) -> Result<()> {
        let path = state.join(FILE);
        let text = talia_json::to_string_pretty(self).map_err(std::io::Error::from);
        text.and_then(|text| replace(&path, &(text + "\n")))
            .map_err(file("write", &path))
    }
}

/// What the server knows of the other one.
pub(crate) enum Known {
    /// Nothing was imported into this home.
    Nothing,
    These(Box<Shared>),
    /// The file is there and cannot be read. Then all is taken to be shared: a
    /// session continued in a copy and a worktree left in place harm nobody.
    Everything,
}

impl Known {
    pub fn load(state: &Path) -> Self {
        let path = state.join(FILE);
        let read = match fs::read(&path) {
            Ok(bytes) => talia_json::from_slice(&bytes).map_err(|error| error.to_string()),
            Err(error) if error.kind() == ErrorKind::NotFound => return Self::Nothing,
            Err(error) => Err(error.to_string()),
        };
        read.map(Box::new).map_or_else(
            |error| {
                tracing::error!(path = %path.display(), %error,
                    "cannot read what is shared with the server that was imported from");
                Self::Everything
            },
            Self::These,
        )
    }

    /// What earlier imports noted.
    ///
    /// # Errors
    ///
    /// When that cannot be read: nobody knows then what somebody removed here.
    pub fn earlier(&self, state: &Path) -> Result<Option<Shared>> {
        match self {
            Self::Nothing => Ok(None),
            Self::These(shared) => Ok(Some(Shared::clone(shared))),
            Self::Everything => Err(Error::UnreadableNote(state.join(FILE))),
        }
    }

    fn has(&self, test: impl FnOnce(&Shared) -> bool) -> bool {
        match self {
            Self::Nothing => false,
            Self::These(shared) => test(shared),
            Self::Everything => true,
        }
    }
}

pub(crate) struct Imported {
    options: Need<ServerOptions>,
    /// Where an upstream app is installed that nothing was imported from.
    usual: Option<PathBuf>,
    /// Read when somebody asks first.
    known: RwLock<Option<Arc<Known>>>,
}

impl Imported {
    pub fn of(options: Need<ServerOptions>) -> Self {
        Self {
            options,
            usual: std::env::var_os("HOME").map(|home| Path::new(&home).join(OTHER_HOME)),
            known: RwLock::new(None),
        }
    }

    /// The usual home of the other app, if one is there. No talia has its own
    /// there.
    pub fn usual(&self) -> Option<PathBuf> {
        let source = Source::find(self.usual.as_deref()?).ok()?;
        Some(source.home().to_owned())
    }

    pub fn known(&self) -> Arc<Known> {
        let read = self.known.read().unwrap_or_else(PoisonError::into_inner);
        if let Some(known) = &*read {
            return Arc::clone(known);
        }
        drop(read);
        self.read_again()
    }

    /// After an import wrote the file.
    pub fn read_again(&self) -> Arc<Known> {
        let known = Arc::new(Known::load(&self.options.get().state_dir));
        let mut write = self.known.write().unwrap_or_else(PoisonError::into_inner);
        *write = Some(Arc::clone(&known));
        known
    }
}

fn timestamp(at: &str) -> Option<Timestamp> {
    Timestamp::from_epoch_millis(talia_prims::DateTimeUtc::parse(at)?.millis())
}

/// Whether removing `folder` would take one of `shared` along.
fn holds(folder: &Path, shared: &Shared) -> bool {
    let sources = { shared.later.iter() }.map(|later| &later.source);
    { [&shared.source].into_iter().chain(sources) }.any(|source| folder.starts_with(source))
        || shared.folders.iter().any(|one| one.starts_with(folder))
}

impl ImportedWork for Imported {
    fn imported_at(&self) -> Option<Timestamp> {
        match &*self.known() {
            Known::These(shared) => timestamp(&shared.imported_at),
            Known::Nothing | Known::Everything => None,
        }
    }

    fn thread_imported_at(&self, thread_id: &ThreadId) -> Option<Timestamp> {
        match &*self.known() {
            Known::These(shared) => timestamp(shared.at(thread_id.as_str())),
            Known::Nothing | Known::Everything => None,
        }
    }

    fn has_thread(&self, thread_id: &ThreadId) -> bool {
        self.known()
            .has(|shared| shared.threads.contains(thread_id.as_str()))
    }

    fn has_native_session(&self, native_id: &str) -> bool {
        self.known()
            .has(|shared| shared.native_sessions.contains(native_id))
    }

    fn has_folder(&self, folder: &Path) -> bool {
        self.known().has(|shared| {
            let resolved = fs::canonicalize(folder);
            holds(folder, shared) || resolved.is_ok_and(|folder| holds(&folder, shared))
        })
    }

    fn home(&self) -> Option<PathBuf> {
        match &*self.known() {
            Known::These(shared) => Some(shared.source.clone()),
            Known::Nothing | Known::Everything => None,
        }
    }

    fn sessions_elsewhere(&self) -> HashSet<String> {
        let Some(home) = self.home().or_else(|| self.usual.clone()) else {
            return HashSet::new();
        };
        let unread = "cannot read which sessions the other app has";
        let source = match Source::find(&home) {
            Ok(source) => source,
            Err(Error::NoSource(_)) => return HashSet::new(),
            Err(error) => {
                tracing::warn!(%error, "{unread}");
                return HashSet::new();
            }
        };
        let first = first_native_sessions("main", "TRUE");
        let mut sessions = HashSet::new();
        // One after the other: what one cannot read does not hide the rest.
        for sql in [NATIVE_SESSIONS, &first] {
            match source.texts(sql, &first) {
                Ok(found) => sessions.extend(found),
                Err(error) => tracing::warn!(%error, "{unread}"),
            }
        }
        sessions
    }
}

/// Provides [`ImportedWork`].
pub struct ImportFeature;

impl Feature for ImportFeature {
    fn name(&self) -> &'static str {
        "import"
    }

    fn register(&self, app: &mut Registry) {
        let imported = Arc::new(Imported::of(app.needs()));
        app.provides::<dyn ImportedWork>(imported.clone());
        crate::merge::register(app, imported);
        crate::legacy::register(app);
    }
}
