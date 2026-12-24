//! What an imported home has in common with the one it came from, for as long
//! as both are used: written once by the import, read by the server.

use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use serde::{Deserialize, Serialize};
use talia_app::{Feature, Need, Registry, ServerOptions};
use talia_kernel::ImportedWork;
use talia_model::{ThreadId, Timestamp};
use talia_store::Store;

use crate::error::{Result, file};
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

/// The same of a database of the first generation: what each thread resumes by.
const FIRST_NATIVE_SESSIONS: &str = "
SELECT coalesce(json_extract(resume_cursor_json, '$.resume'),
                json_extract(resume_cursor_json, '$.threadId'))
FROM provider_session_runtime
WHERE json_valid(resume_cursor_json)
  AND typeof(coalesce(json_extract(resume_cursor_json, '$.resume'),
                      json_extract(resume_cursor_json, '$.threadId'))) = 'text'";

/// Where an installed upstream app keeps its data, below the user's home.
const OTHER_HOME: &str = ".t3";

/// `imported.json` in the state folder.
#[derive(Debug, Default, Serialize, Deserialize)]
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
}

impl Shared {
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
        Ok(Self {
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
        text.and_then(|text| fs::write(&path, text + "\n"))
            .map_err(file("write", &path))
    }
}

/// What the server knows of the other one.
enum Known {
    /// Nothing was imported into this home.
    Nothing,
    These(Shared),
    /// The file is there and cannot be read. Then all is taken to be shared: a
    /// session continued in a copy and a worktree left in place harm nobody.
    Everything,
}

impl Known {
    fn load(state: &Path) -> Self {
        let path = state.join(FILE);
        let read = match fs::read(&path) {
            Ok(bytes) => talia_json::from_slice(&bytes).map_err(|error| error.to_string()),
            Err(error) if error.kind() == ErrorKind::NotFound => return Self::Nothing,
            Err(error) => Err(error.to_string()),
        };
        read.map_or_else(
            |error| {
                tracing::error!(path = %path.display(), %error,
                    "cannot read what is shared with the server that was imported from");
                Self::Everything
            },
            Self::These,
        )
    }

    fn has(&self, test: impl FnOnce(&Shared) -> bool) -> bool {
        match self {
            Self::Nothing => false,
            Self::These(shared) => test(shared),
            Self::Everything => true,
        }
    }
}

struct Imported {
    options: Need<ServerOptions>,
    /// Where an upstream app is installed that nothing was imported from.
    usual: Option<PathBuf>,
    known: OnceLock<Known>,
}

impl Imported {
    fn known(&self) -> &Known {
        self.known
            .get_or_init(|| Known::load(&self.options.get().state_dir))
    }
}

/// Whether removing `folder` would take one of `shared` along.
fn holds(folder: &Path, shared: &Shared) -> bool {
    folder.starts_with(&shared.source) || shared.folders.iter().any(|one| one.starts_with(folder))
}

impl ImportedWork for Imported {
    fn imported_at(&self) -> Option<Timestamp> {
        match self.known() {
            Known::These(shared) => {
                let at = talia_prims::DateTimeUtc::parse(&shared.imported_at)?;
                Timestamp::from_epoch_millis(at.millis())
            }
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
        match self.known() {
            Known::These(shared) => Some(shared.source.clone()),
            Known::Nothing | Known::Everything => None,
        }
    }

    fn sessions_elsewhere(&self) -> HashSet<String> {
        let Some(home) = self.home().or_else(|| self.usual.clone()) else {
            return HashSet::new();
        };
        match Source::find(&home)
            .and_then(|source| source.texts(NATIVE_SESSIONS, FIRST_NATIVE_SESSIONS))
        {
            Ok(sessions) => sessions.into_iter().collect(),
            Err(crate::Error::NoSource(_)) => HashSet::new(),
            Err(error) => {
                tracing::warn!(%error, "cannot read which sessions the other app has");
                HashSet::new()
            }
        }
    }
}

/// Provides [`ImportedWork`].
pub struct ImportFeature;

impl Feature for ImportFeature {
    fn name(&self) -> &'static str {
        "import"
    }

    fn register(&self, app: &mut Registry) {
        let options = app.needs::<ServerOptions>();
        app.provides::<dyn ImportedWork>(Arc::new(Imported {
            options,
            usual: std::env::var_os("HOME").map(|home| Path::new(&home).join(OTHER_HOME)),
            known: OnceLock::new(),
        }));
        crate::legacy::register(app);
    }
}
