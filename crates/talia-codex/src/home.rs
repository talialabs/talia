//! Where an instance keeps what (`CodexHomeLayout.ts`). An account with a home
//! of its own has its login there and links to everything else in the shared
//! home, so that all accounts see the same threads and settings.
//!
//! T3 Code sets up the same homes, possibly at the same moment, and Codex runs
//! in them. So nothing here takes away or replaces anything but a link.

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use talia_claude::launch;
use talia_claude::settings::{set, var};
use talia_codex_client::Env;
use talia_prims::js;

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
/// them, unless a thread is being written.
const LOCKS: [&str; 3] = [
    "mcp-oauth-locks",
    "thread-writer-locks",
    ".sqlite-maintenance.lock",
];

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
    /// missing. It blocks.
    ///
    /// Upstream also replaces the locks ([`LOCKS`]) that Codex itself made in the
    /// account's home. Here they stay: a Codex may be holding one.
    pub fn prepare(&self) -> Result<(), HomeError> {
        /// Sessions and checks of all instances come here at once.
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
        let Some(own) = &self.own else {
            return Ok(());
        };
        let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        let same = || HomeError::SamePath {
            shared: self.shared.clone(),
            own: own.clone(),
        };
        if &self.shared == own {
            return Err(same());
        }
        let folders = SHARED_FOLDERS.map(|name| self.shared.join(name));
        for folder in [&self.shared, own].into_iter().chain(&folders) {
            std::fs::create_dir_all(folder).map_err(failed("makeDirectory", folder))?;
        }
        // One home under two names: what follows would take links out of the
        // shared home. Upstream compares only the names.
        let real = |path: &Path| std::fs::canonicalize(path).map_err(failed("readLink", path));
        if real(&self.shared)? == real(own)? {
            return Err(same());
        }

        for name in names(own)? {
            if (is_private(&name) && name != "auth.json") || is_database(&name) {
                let path = own.join(&name);
                if let Entry::Link(_) = entry(&path)? {
                    unlink(&path)?;
                }
            }
        }
        let shared: BTreeSet<OsString> = names(&self.shared)?
            .into_iter()
            .filter(|name| {
                let local = LOCAL.iter().any(|local| name == local);
                let known = SHARED_FOLDERS.iter().any(|known| name == known);
                !(is_private(name) || local || is_database(name) || known)
            })
            .collect();
        for name in SHARED_FOLDERS.iter().map(OsStr::new) {
            self.link(own, name)?;
        }
        for name in &shared {
            self.link(own, name)?;
        }

        // Codex would write the login of this account into another file.
        let login = own.join("auth.json");
        match entry(&login)? {
            Entry::Link(_) => Err(HomeError::LoginIsLink {
                entry: "auth.json",
                path: login,
            }),
            Entry::Missing | Entry::Real => Ok(()),
        }
    }

    /// `ensureSymlink`
    fn link(&self, own: &Path, name: &OsStr) -> Result<(), HomeError> {
        let (target, link) = (self.shared.join(name), own.join(name));
        // T3 Code may make the same link between the look and the attempt.
        let mut tries = 3;
        loop {
            match entry(&link)? {
                Entry::Link(existing) => {
                    let folder = own.display().to_string();
                    let existing = existing.display().to_string();
                    if launch::resolve(Some(&folder), &existing) == target {
                        return Ok(());
                    }
                    unlink(&link)?;
                }
                Entry::Real if LOCKS.iter().any(|lock| name == *lock) => {
                    tracing::warn!(
                        path = %link.display(),
                        "this Codex account keeps locks of its own; they are left alone"
                    );
                    return Ok(());
                }
                Entry::Real => {
                    return Err(HomeError::Taken {
                        entry: name.display().to_string(),
                        link,
                    });
                }
                Entry::Missing => {}
            }
            tries -= 1;
            match std::os::unix::fs::symlink(&target, &link) {
                Ok(()) => return Ok(()),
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

enum Entry {
    Missing,
    Real,
    Link(PathBuf),
}

/// `readLinkState`
fn entry(path: &Path) -> Result<Entry, HomeError> {
    match std::fs::read_link(path) {
        Ok(target) => Ok(Entry::Link(target)),
        Err(error) => match error.kind() {
            io::ErrorKind::NotFound => Ok(Entry::Missing),
            io::ErrorKind::InvalidInput => Ok(Entry::Real),
            _ => Err(failed("readLink", path)(error)),
        },
    }
}

/// Only ever called for a link. One that is gone already is as good.
fn unlink(link: &Path) -> Result<(), HomeError> {
    match std::fs::remove_file(link) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(failed("remove", link)(error)),
        _ => Ok(()),
    }
}

fn names(folder: &Path) -> Result<Vec<OsString>, HomeError> {
    std::fs::read_dir(folder)
        .and_then(|entries| entries.map(|entry| Ok(entry?.file_name())).collect())
        .map_err(failed("readDirectory", folder))
}

fn failed(operation: &'static str, path: &Path) -> impl FnOnce(io::Error) -> HomeError {
    move |source| HomeError::FileSystem {
        operation,
        path: path.to_owned(),
        target: None,
        source,
    }
}
