//! Where an instance keeps what (`CodexHomeLayout.ts`). An account with a home
//! of its own has its login there and links to everything else in the shared
//! home, so that all accounts see the same threads and settings.
//!
//! T3 Code sets up the same homes, possibly at the same moment, and Codex runs
//! in them. So nothing here takes away or replaces anything but a link, and
//! only when that link is not on the way to something shared.

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use talia_claude::launch;
use talia_claude::settings::{set, var};
use talia_codex_client::Env;
use talia_prims::js;

mod links;

use links::{Entry, entry, unlink, way};

/// `KNOWN_SHARED_DIRECTORIES`
const SHARED_FOLDERS: [&str; 11] = [
    "sessions",
    "archived_sessions",
    "sqlite",
    "shell_snapshots",
    "worktrees",
    "skills",
    "plugins",
    "cache",
    "logs",
    "mcp-oauth-locks",
    "thread-writer-locks",
];
/// `SHADOW_LOCAL_ENTRY_NAMES`
const LOCAL: [&str; 4] = ["log", "memories", "tmp", ".DS_Store"];
/// Codex may have made its own before the links were there. Upstream removes
/// them, unless a thread is being written. Here they stay, as a Codex may be
/// holding one, and the account's status names the first.
const LOCKS: [&str; 2] = ["mcp-oauth-locks", MAINTENANCE_LOCK];
const MAINTENANCE_LOCK: &str = ".sqlite-maintenance.lock";
/// With two of these, two accounts could write one thread at once.
const THREAD_LOCKS: &str = "thread-writer-locks";

#[derive(Debug, thiserror::Error)]
pub enum HomeError {
    #[error(
        "Codex shadow home filesystem operation '{operation}' failed for '{}'{}.",
        path.display(),
        target.as_ref().map(|it| format!(" to '{}'", it.display())).unwrap_or_default()
    )]
    FileSystem {
        operation: &'static str,
        path: PathBuf,
        target: Option<PathBuf>,
        source: io::Error,
    },
    #[error(
        "Codex shadow home path '{}' must be different from the shared home path '{}'.",
        own.display(),
        shared.display()
    )]
    SamePath { shared: PathBuf, own: PathBuf },
    #[error(
        "Cannot create Codex shadow home entry '{entry}' because '{}' already exists and is not a symlink.",
        link.display()
    )]
    Taken { entry: String, link: PathBuf },
    #[error(
        "Codex shadow home private entry '{entry}' at '{}' must be a real file, not a symlink.",
        path.display()
    )]
    LoginIsLink { entry: &'static str, path: PathBuf },
    #[error(
        "The shared Codex home leads into the home of this account: '{}' goes through '{}'. Nothing was changed, because links between the two would lose what is there. Check in the provider's settings that the two homes are not the wrong way round.",
        entry.display(),
        through.display()
    )]
    Crossed { entry: PathBuf, through: PathBuf },
    #[error(
        "This Codex account has thread locks of its own in '{}', so it could write a thread that another account is writing. Quit the Codex programs that use this account, then remove that folder.",
        path.display()
    )]
    ThreadLocks { path: PathBuf },
}

/// `CodexHomeLayout`
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    /// The home whose threads and settings are used.
    pub shared: PathBuf,
    /// The home with the login, when that is another one.
    pub own: Option<PathBuf>,
    /// `CODEX_HOME` has to be set.
    named: bool,
}

impl Layout {
    /// `resolveCodexHomeLayout`
    pub fn new(home_path: &str, shadow_home_path: &str, user_home: &Path) -> Self {
        let absolute = |path: &str| launch::resolve(None, &launch::expand_home(path, user_home));
        let (home_path_set, shadow) = (js::trim(home_path), js::trim(shadow_home_path));
        Self {
            shared: if home_path_set.is_empty() {
                launch::resolve(None, &user_home.join(".codex").display().to_string())
            } else {
                absolute(home_path)
            },
            own: (!shadow.is_empty()).then(|| absolute(shadow)),
            named: !home_path_set.is_empty(),
        }
    }

    /// `effectiveHomePath`: what `CODEX_HOME` is set to. Without one Codex uses
    /// its default.
    pub fn effective(&self) -> Option<&Path> {
        let shared = self.named.then_some(&self.shared);
        self.own.as_ref().or(shared).map(PathBuf::as_path)
    }

    /// Makes the folder that Codex runs in. It blocks.
    pub(crate) fn make(&self) -> Result<(), HomeError> {
        let folder = self.effective().unwrap_or(&self.shared);
        std::fs::create_dir_all(folder).map_err(failed("makeDirectory", folder))
    }

    /// `CODEX_HOME`, and with a home of its own the databases of the shared one
    /// (`withCodexSqliteHome`): a link to a database would be a second way to it.
    pub fn apply(&self, env: &mut Env) {
        if let Some(home) = self.effective() {
            set(env, "CODEX_HOME", home.display().to_string());
        }
        let chosen = var(env, "CODEX_SQLITE_HOME").is_some_and(|it| !js::trim(it).is_empty());
        if self.own.is_some() && !chosen {
            set(env, "CODEX_SQLITE_HOME", self.shared.display().to_string());
        }
    }

    /// `codexHomeLaunchArgs`: Codex takes its bundled plugins only from a path
    /// below `CODEX_HOME`, and the shared settings name the shared home.
    pub fn launch_args(&self, user: &str) -> String {
        let Some(own) = &self.own else {
            return user.to_owned();
        };
        let source = own.join(".tmp/bundled-marketplaces/openai-bundled");
        let source = talia_json::stringify(&source.display().to_string().into());
        let setting = format!("marketplaces.openai-bundled.source={source}");
        let mut quoted = String::new();
        for c in setting.chars() {
            if matches!(c, '"' | '\\' | '$' | '`') {
                quoted.push('\\');
            }
            quoted.push(c);
        }
        // What the user names comes last, so it still wins.
        match user {
            "" => format!("-c \"{quoted}\""),
            user => format!("-c \"{quoted}\" {user}"),
        }
    }

    /// `materializeCodexShadowHome`: makes the folders and links that are
    /// missing. It blocks. The answer names the locks that the account does not
    /// share ([`LOCKS`]).
    ///
    /// Everything that can be in the way is looked for before anything is
    /// written, so a home that is refused is as it was. Upstream writes first.
    pub fn prepare(&self) -> Result<Vec<PathBuf>, HomeError> {
        /// Sessions and checks of all instances come here at once.
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
        let Some(own) = &self.own else {
            return Ok(Vec::new());
        };
        let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        let shared = self.check(own)?;

        let folders = SHARED_FOLDERS.map(|name| self.shared.join(name));
        for folder in [&self.shared, own].into_iter().chain(&folders) {
            std::fs::create_dir_all(folder).map_err(failed("makeDirectory", folder))?;
        }
        for name in names(own)? {
            if is_never_a_link(&name) {
                let path = own.join(&name);
                if let Entry::Link(target) = entry(&path)? {
                    unlink(&path, &target)?;
                }
            }
        }
        let mut locks = Vec::new();
        for name in &shared {
            locks.extend(self.link(own, name)?);
        }
        Ok(locks)
    }

    /// Whether the links can be made without losing anything, and the names to
    /// link. It only reads.
    fn check(&self, own: &Path) -> Result<Vec<OsString>, HomeError> {
        let same = || HomeError::SamePath {
            shared: self.shared.clone(),
            own: own.to_owned(),
        };
        if self.shared == own {
            return Err(same());
        }
        can_be_folder(&self.shared)?;
        can_be_folder(own)?;
        // One home under two names: upstream compares only the names.
        let homes = Homes {
            shared: way(&self.shared)?.end,
            own: way(own)?.end,
        };
        let real = |path: &Path| std::fs::canonicalize(path).ok();
        if homes.shared == homes.own || real(own).is_some_and(|own| real(&self.shared) == Some(own))
        {
            return Err(same());
        }

        // No link that is made or taken out may be on the way to something shared.
        let not_through = |path: &Path, only_links: bool| {
            let found = way(path)?
                .places
                .into_iter()
                .find(|place| (place.is_link || !only_links) && homes.is_accounts(&place.path));
            found.map_or(Ok(()), |place| {
                Err(HomeError::Crossed {
                    entry: path.to_owned(),
                    through: place.path,
                })
            })
        };
        not_through(&self.shared, true)?;
        let present = names(&self.shared)?;
        let others: BTreeSet<&OsStr> = present
            .iter()
            .map(OsString::as_os_str)
            .filter(|name| {
                let local = LOCAL.iter().any(|local| name == local);
                let known = SHARED_FOLDERS.iter().any(|known| name == known);
                !(is_private(name) || local || is_database(name) || known)
            })
            // Codex makes it when it starts, through the link.
            .chain([OsStr::new(MAINTENANCE_LOCK)])
            .collect();
        let shared: Vec<OsString> = SHARED_FOLDERS
            .iter()
            .map(OsStr::new)
            .chain(others)
            .map(OsStr::to_owned)
            .collect();
        for name in shared.iter().chain(&present) {
            not_through(&homes.shared.join(name), !shared.contains(name))?;
        }

        for name in SHARED_FOLDERS {
            can_be_folder(&self.shared.join(name))?;
        }
        let mut turns_one = false;
        for name in &shared {
            turns_one |= matches!(self.look(own, name)?, Found::Other(_));
        }
        // Then a link one folder down may need the one that is turned. Deeper
        // ones are not looked for.
        for folder in shared.iter().map(|name| homes.shared.join(name)) {
            if turns_one && folder.is_dir() {
                for name in names(&folder)? {
                    not_through(&folder.join(name), true)?;
                }
            }
        }
        // Codex would write the login of this account into another file.
        let login = own.join("auth.json");
        if let Entry::Link(_) = entry(&login)? {
            return Err(HomeError::LoginIsLink {
                entry: "auth.json",
                path: login,
            });
        }
        Ok(shared)
    }

    /// What is in the place of a link, unless it is in the way.
    fn look(&self, own: &Path, name: &OsStr) -> Result<Found, HomeError> {
        let link = own.join(name);
        match entry(&link)? {
            Entry::Missing => Ok(Found::Nothing),
            Entry::Link(existing) => {
                let folder = own.display().to_string();
                let is_right = launch::resolve(Some(&folder), &existing.display().to_string())
                    == self.shared.join(name);
                Ok(if is_right {
                    Found::Right
                } else {
                    Found::Other(existing)
                })
            }
            Entry::Real if name == THREAD_LOCKS => Err(HomeError::ThreadLocks { path: link }),
            Entry::Real if LOCKS.iter().any(|lock| name == *lock) => Ok(Found::Lock(link)),
            Entry::Real => Err(HomeError::Taken {
                entry: name.display().to_string(),
                link,
            }),
        }
    }

    /// `ensureSymlink`. The answer is a lock that stays the account's own.
    fn link(&self, own: &Path, name: &OsStr) -> Result<Option<PathBuf>, HomeError> {
        let (target, link) = (self.shared.join(name), own.join(name));
        // T3 Code may make the same link between the look and the attempt.
        let mut tries = 3;
        loop {
            match self.look(own, name)? {
                Found::Right => return Ok(None),
                // Codex takes this one beside the databases, which are shared.
                Found::Lock(path) if name == MAINTENANCE_LOCK => {
                    tracing::info!(path = %path.display(), "a Codex account keeps a lock of its own");
                    return Ok(None);
                }
                Found::Lock(path) => return Ok(Some(path)),
                Found::Other(existing) => unlink(&link, &existing)?,
                Found::Nothing => {}
            }
            tries -= 1;
            match std::os::unix::fs::symlink(&target, &link) {
                Ok(()) => return Ok(None),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists && tries > 0 => {}
                Err(source) => {
                    return Err(HomeError::FileSystem {
                        operation: "symlink",
                        path: link,
                        target: Some(target),
                        source,
                    });
                }
            }
        }
    }
}

enum Found {
    Nothing,
    Right,
    Other(PathBuf),
    Lock(PathBuf),
}

/// Where the two homes really are.
struct Homes {
    shared: PathBuf,
    own: PathBuf,
}

impl Homes {
    /// Something in the account's home. The shared home may itself be in there.
    fn is_accounts(&self, path: &Path) -> bool {
        let inside = |path: &Path, home: &Path| path != home && path.starts_with(home);
        inside(path, &self.own)
            && !(self.shared.starts_with(&self.own) && path.starts_with(&self.shared))
    }
}

/// Fails as `create_dir_all` would.
fn can_be_folder(path: &Path) -> Result<(), HomeError> {
    let refused = |source| Err(failed("makeDirectory", path)(source));
    match std::fs::metadata(path) {
        Ok(found) if found.is_dir() => Ok(()),
        Ok(_) => refused(io::ErrorKind::AlreadyExists.into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => match entry(path)? {
            // It leads to nothing.
            Entry::Link(_) => refused(error),
            Entry::Missing | Entry::Real => Ok(()),
        },
        Err(error) => refused(error),
    }
}

/// Codex keeps these for one account, and a link would be a second way to a
/// database. A login that is a link is not taken out but refused.
fn is_never_a_link(name: &OsStr) -> bool {
    (is_private(name) && name != "auth.json") || is_database(name)
}

/// `isPrivateEntryName`: the login, and the models that login may use.
fn is_private(name: &OsStr) -> bool {
    regex!(MODELS, r"^models_cache(?:\.[^.]+)?\.json$");
    let name = name.to_string_lossy();
    matches!(&*name, "auth.json" | "auth.lock") || MODELS.is_match(&name)
}

fn is_database(name: &OsStr) -> bool {
    regex!(DATABASE, r"(?i)\.sqlite(?:-wal|-shm|-journal)?$");
    DATABASE.is_match(&name.to_string_lossy())
}

/// Nothing for a folder that is still to be made.
fn names(folder: &Path) -> Result<Vec<OsString>, HomeError> {
    match std::fs::read_dir(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        entries => entries
            .and_then(|entries| entries.map(|entry| Ok(entry?.file_name())).collect())
            .map_err(failed("readDirectory", folder)),
    }
}

fn failed(operation: &'static str, path: &Path) -> impl FnOnce(io::Error) -> HomeError {
    move |source| HomeError::FileSystem {
        operation,
        path: path.to_owned(),
        target: None,
        source,
    }
}
