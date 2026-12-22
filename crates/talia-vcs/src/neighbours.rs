//! T3 Code on the same machine. Its worktrees look like any other, and without
//! an import nothing else tells that its agents may work in them.

use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde_json::Value;
use talia_git::{WorktreeSettings, resolve_path, worktrees_directory};

use crate::restore::real_location;

/// Its state folder, and the one it uses while it is developed.
const STATES: [&str; 2] = ["userdata", "dev"];

pub(crate) struct Neighbours {
    home: PathBuf,
    /// Where T3 Code may keep its data.
    bases: Vec<PathBuf>,
}

impl Neighbours {
    /// `named` is `T3CODE_HOME`, `own` this server's data, which is no
    /// neighbour's.
    pub fn new(home: &Path, named: Option<OsString>, own: &Path) -> Self {
        let named = named.and_then(|named| {
            let named = named.to_string_lossy().trim().to_owned();
            let folder = match named.strip_prefix('~') {
                Some("") => home.to_owned(),
                Some(rest) if rest.starts_with('/') => home.join(&rest[1..]),
                _ => PathBuf::from(&named),
            };
            folder.is_absolute().then(|| resolve_path(&folder, ""))
        });
        let default = home.is_absolute().then(|| home.join(".t3"));
        let bases = default.into_iter().chain(named);
        Self {
            home: home.to_owned(),
            bases: bases.filter(|base| base != own).collect(),
        }
    }

    /// Its folders for worktrees: the one below its data, and those its
    /// settings name or named before (`managedWorktreesDirectories`).
    async fn worktree_folders(&self, base: &Path) -> Result<Vec<PathBuf>, String> {
        let mut settings = WorktreeSettings {
            default_directory: base.join("worktrees"),
            home: self.home.clone(),
            ..WorktreeSettings::default()
        };
        let mut folders = vec![settings.default_directory.clone()];
        for state in STATES {
            let file = base.join(state).join("settings.json");
            let text = match tokio::fs::read_to_string(&file).await {
                Ok(text) => text,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(error) => return Err(format!("{}: {error}", file.display())),
            };
            let stored = talia_json::parse_lenient(&text)
                .map_err(|error| format!("{}: {error}", file.display()))?;
            let earlier = stored.get("previousWorktreesDirectories");
            let earlier = earlier.and_then(Value::as_array).into_iter().flatten();
            let named = stored.get("worktreesDirectory").into_iter().chain(earlier);
            for setting in named.filter_map(Value::as_str) {
                settings.directory = setting.trim().to_owned();
                folders.extend(worktrees_directory(&settings));
            }
        }
        Ok(folders)
    }

    /// Why a worktree with one of these names has to be left to T3 Code.
    pub async fn worktree_of_theirs(&self, names: &[&Path]) -> Option<String> {
        for base in &self.bases {
            let folders = match self.worktree_folders(base).await {
                Ok(folders) => folders,
                Err(error) => {
                    return Some(format!(
                        "Could not check whether T3 Code uses the worktree too. {error}"
                    ));
                }
            };
            for folder in folders {
                let real = real_location(&folder).await;
                let is_below = |name: &&Path| name.starts_with(&folder) || name.starts_with(&real);
                if names.iter().any(is_below) {
                    return Some(
                        "The worktree is in T3 Code's folder for worktrees, so T3 Code may use \
                         it too. Remove it there."
                            .to_owned(),
                    );
                }
            }
        }
        None
    }
}
