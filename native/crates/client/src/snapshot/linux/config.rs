//! The person's compositor config (`CaptureShortcutConfig.ts`): read for a change that is shown,
//! and written only when the person presses for exactly that change. The new text is put beside
//! the file and moved into its place, the old one is kept next to it, and a link stays a link.

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Read as _, Write as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use super::edit::{self, Operation};
use super::keys::{self, Format, Unfit, unfit};
use super::{APP_ID, Env};
use crate::snapshot::run;

const MOST_BYTES: u64 = 1024 * 1024;
const MOST_FILES: usize = 64;
const LIMIT: Duration = Duration::from_secs(5);

/// The compositors whose shortcut is a line of their config.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Desktop {
    Niri,
    Hyprland,
}

/// The file Niri reads.
#[must_use]
pub fn niri_path(env: &Env) -> PathBuf {
    env.niri_config
        .clone()
        .unwrap_or_else(|| env.config_home().join("niri/config.kdl"))
}

/// The binding for Hyprland, and the file of the person's own that it goes into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HyprlandShortcut {
    pub binding: String,
    pub path: PathBuf,
}

/// `hyprlandCaptureShortcut`: the person's bindings file when there is one.
#[must_use]
pub fn hyprland_shortcut(env: &Env) -> HyprlandShortcut {
    let folder = env.config_home().join("hypr");
    let there = |name: &str| folder.join(name).exists();
    let lua = there("hyprland.lua");
    let bindings = if lua { "bindings.lua" } else { "bindings.conf" };
    let config = if there(bindings) {
        bindings
    } else if lua {
        "hyprland.lua"
    } else {
        "hyprland.conf"
    };
    let format = if lua {
        Format::HyprlandLua
    } else {
        Format::Hyprland
    };
    HyprlandShortcut {
        // The id is talia's own and the keys are the default ones: it cannot be refused.
        binding: keys::binding(format, APP_ID, keys::DEFAULT_KEYS).unwrap_or_default(),
        path: folder.join(config),
    }
}

/// The file that is changed when the person has not chosen one.
#[must_use]
pub fn default_path(env: &Env, desktop: Desktop) -> PathBuf {
    match desktop {
        Desktop::Niri => niri_path(env),
        Desktop::Hyprland => hyprland_shortcut(env).path,
    }
}

/// A change as it is shown before it is made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    pub id: String,
    pub path: PathBuf,
    /// Where `path` leads, when it is a link.
    pub resolved_path: PathBuf,
    pub before: String,
    pub after: String,
    pub shortcut: String,
    pub operation: Operation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub backup_path: Option<PathBuf>,
    pub warning: Option<&'static str>,
}

/// One file as it was read.
struct Read {
    path: PathBuf,
    resolved: PathBuf,
    text: String,
    inode: u64,
    mode: u32,
    owner: u32,
}

/// Why a file is not read. The web app says the same of every reason but that it is not there.
enum Unread {
    Missing,
    /// Not a text file of less than 1 MB, or not one this user may read.
    Unfit,
}

fn read(path: &Path) -> Result<Read, Unread> {
    let failed = |error: std::io::Error| {
        if error.kind() == ErrorKind::NotFound {
            Unread::Missing
        } else {
            Unread::Unfit
        }
    };
    let resolved = fs::canonicalize(path).map_err(failed)?;
    let flags = rustix::fs::OFlags::NONBLOCK | rustix::fs::OFlags::NOFOLLOW;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(i32::try_from(flags.bits()).unwrap_or_default())
        .open(&resolved)
        .map_err(failed)?;
    let data = file.metadata().map_err(failed)?;
    if !data.is_file() || data.len() > MOST_BYTES {
        return Err(Unread::Unfit);
    }
    let mut bytes = Vec::new();
    file.take(MOST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    if bytes.len() as u64 > MOST_BYTES {
        return Err(Unread::Unfit);
    }
    let text = String::from_utf8(bytes)
        .ok()
        .filter(|text| !text.contains('\0'))
        .ok_or(Unread::Unfit)?;
    Ok(Read {
        path: path.to_owned(),
        resolved,
        text,
        inode: data.ino(),
        mode: data.mode(),
        owner: data.uid(),
    })
}

/// `path` without `.` and `..`, as `path.resolve` has it: by its words, not by what is there.
fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

struct Pending {
    preview: Preview,
    desktop: Desktop,
    files: Vec<Read>,
    missing: Vec<PathBuf>,
    check_hyprland_keys: bool,
}

/// Holds the one change that was shown: only that one can be made.
pub struct ShortcutConfig {
    env: Env,
    pending: Option<Pending>,
}

const UNCHANGED_NOT: &str = "Your config changed since this preview. Nothing was saved. Review changes again before saving.";

impl ShortcutConfig {
    #[must_use]
    pub fn new(env: Env) -> Self {
        Self { env, pending: None }
    }

    fn check_hyprland_keys(&self, shortcut: &str) -> Result<(), Unfit> {
        let keys = keys::config_keys(shortcut)?;
        let cannot =
            "Couldn't check Hyprland's current shortcuts. Try again from your Hyprland session.";
        let printed = run(&self.env.program("hyprctl"), &["-j", "binds"], "", LIMIT)
            .or_else(|_| unfit(cannot))?;
        let bindings: Vec<Value> = serde_json::from_str(&printed).or_else(|_| unfit(cannot))?;
        let ours = format!("{APP_ID}:{}", super::HYPRLAND_CAPTURE_ACTION);
        for binding in &bindings {
            let (Some(mask), Some(key), Some(dispatcher), Some(arg)) = (
                binding["modmask"].as_u64(),
                binding["key"].as_str(),
                binding["dispatcher"].as_str(),
                binding["arg"].as_str(),
            ) else {
                return unfit(cannot);
            };
            if mask == u64::from(keys.mask)
                && key.to_uppercase() == keys.key
                && !(dispatcher == "global" && arg == ours)
            {
                return unfit(format!(
                    "{} is already used by Hyprland. Choose another shortcut.",
                    keys.label
                ));
            }
        }
        Ok(())
    }

    /// The files a Niri config reads too, each once; `missing` gets those that need not be there.
    fn includes(
        &self,
        files: &mut Vec<Read>,
        missing: &mut Vec<PathBuf>,
        at: usize,
        depth: usize,
        taken: Option<&str>,
    ) -> Result<(), Unfit> {
        let size: usize = files.iter().map(|file| file.text.len()).sum();
        if depth > 10 || files.len() > MOST_FILES || size as u64 > MOST_BYTES {
            return unfit("This config has too many included files. Use manual setup in Advanced.");
        }
        let from = files[at].path.clone();
        for include in edit::niri_includes(&files[at].text)? {
            if include.path.contains(['$', '*', '?', '[', ']']) {
                return unfit("This config uses a dynamic include. Use manual setup in Advanced.");
            }
            let path = match include.path.strip_prefix("~/") {
                Some(rest) => self.env.home.join(rest),
                None => {
                    let folder = from.parent().unwrap_or(Path::new("/"));
                    lexical(&folder.join(&include.path))
                }
            };
            let child = match read(&path) {
                Ok(child) => child,
                Err(Unread::Missing) if include.optional => {
                    missing.push(path);
                    continue;
                }
                Err(_) => {
                    return unfit(
                        "Couldn't read an included Niri config. Check its location in Advanced.",
                    );
                }
            };
            if files.iter().any(|file| file.resolved == child.resolved) {
                continue;
            }
            if let Some(keys) = taken
                && edit::niri_conflict(&child.text, APP_ID, keys)?
            {
                return unfit(format!(
                    "{keys} is already used in {}. Choose another shortcut.",
                    child.path.display()
                ));
            }
            files.push(child);
            self.includes(files, missing, files.len() - 1, depth + 1, taken)?;
        }
        Ok(())
    }

    /// What would be written to `path`. Nothing is written here.
    ///
    /// # Errors
    /// A file that is not changed, or keys that are taken; the words are the web app's.
    pub fn preview(
        &mut self,
        desktop: Desktop,
        path: &Path,
        operation: Operation,
        shortcut: Option<&str>,
        id: &str,
    ) -> Result<Preview, Unfit> {
        self.pending = None;
        let Ok(root) = read(path) else {
            return unfit("Couldn't read your settings file. Choose a different file in Advanced.");
        };
        let resolved = root.resolved.to_string_lossy().into_owned();
        if root.owner != rustix::process::getuid().as_raw()
            || resolved.contains("/omarchy/default/")
        {
            return unfit("Choose your own config, not system or Omarchy defaults.");
        }
        let name = path.to_string_lossy();
        let format = match desktop {
            Desktop::Niri => Format::Niri,
            Desktop::Hyprland if name.ends_with(".lua") => Format::HyprlandLua,
            Desktop::Hyprland => Format::Hyprland,
        };
        let suffix = match format {
            Format::Niri => ".kdl",
            Format::HyprlandLua => ".lua",
            Format::Hyprland => ".conf",
        };
        if !name.ends_with(suffix) {
            return unfit("Choose a .kdl Niri config or a .conf/.lua Hyprland config.");
        }
        let change = edit::edit(&root.text, format, APP_ID, operation, shortcut)?;
        let install = operation == Operation::Install;
        // Lua bindings appear as opaque callbacks, including our own unchanged shortcut.
        let check_hyprland_keys = install
            && (format == Format::Hyprland
                || (format == Format::HyprlandLua && change.after != root.text));
        let before = root.text.clone();
        let mut files = vec![root];
        let mut missing = Vec::new();
        if desktop == Desktop::Niri {
            let taken = install.then_some(change.shortcut.as_str());
            self.includes(&mut files, &mut missing, 0, 0, taken)?;
        } else if check_hyprland_keys {
            self.check_hyprland_keys(&change.shortcut)?;
        }
        let preview = Preview {
            id: id.to_owned(),
            path: path.to_owned(),
            resolved_path: files[0].resolved.clone(),
            before,
            after: change.after,
            shortcut: change.shortcut,
            operation,
        };
        self.pending = Some(Pending {
            preview: preview.clone(),
            desktop,
            files,
            missing,
            check_hyprland_keys,
        });
        Ok(preview)
    }

    /// Whether everything that was read is still as it was.
    fn unchanged(pending: &Pending) -> Result<(), Unfit> {
        for path in &pending.missing {
            let gone =
                fs::symlink_metadata(path).is_err_and(|error| error.kind() == ErrorKind::NotFound);
            if !gone {
                return unfit(
                    "Your config changed since this preview. Review changes again before saving.",
                );
            }
        }
        for original in &pending.files {
            let same = read(&original.path).is_ok_and(|now| {
                now.resolved == original.resolved
                    && now.inode == original.inode
                    && now.mode == original.mode
                    && now.text == original.text
            });
            if !same {
                return unfit(UNCHANGED_NOT);
            }
        }
        Ok(())
    }

    /// Niri reads includes against the path it was given, not a link's target: the new text is
    /// checked under the name beside the path the person has.
    fn validate_niri(&self, chosen: &Path, temporary: &Path) -> Result<(), Unfit> {
        let failed = "Niri couldn't validate the proposed config. Nothing was changed. Check your config in Advanced.";
        let check = |path: &Path| {
            let path = path.to_str().ok_or_else(|| Unfit(failed.to_owned()))?;
            run(
                &self.env.program("niri"),
                &["validate", "--config", path],
                "",
                LIMIT,
            )
            .map(drop)
            .or_else(|_| unfit(failed))
        };
        let (Some(folder), Some(name), Some(own)) =
            (chosen.parent(), temporary.file_name(), temporary.parent())
        else {
            return unfit(failed);
        };
        let beside = folder.join(name);
        // A linked parent folder reaches the same file under another name.
        if fs::canonicalize(folder).is_ok_and(|folder| folder == own) {
            return check(&beside);
        }
        std::os::unix::fs::symlink(temporary, &beside).or_else(|_| unfit(failed))?;
        let checked = check(&beside);
        fs::remove_file(&beside).ok();
        checked
    }

    fn reload_hyprland(&self) -> Result<(), String> {
        let hyprctl = self.env.program("hyprctl");
        run(&hyprctl, &["reload"], "", LIMIT)?;
        if run(&hyprctl, &["configerrors"], "", LIMIT)?
            .trim()
            .is_empty()
        {
            Ok(())
        } else {
            Err("Hyprland reported config errors.".to_owned())
        }
    }

    /// Makes the change that was shown as `id`, and no other.
    ///
    /// # Errors
    /// When nothing was saved.
    pub fn apply(&mut self, id: &str, desktop: Desktop) -> Result<Applied, Unfit> {
        let expired = "This preview expired. Review changes again before saving.";
        if !self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.preview.id == id && pending.desktop == desktop)
        {
            return unfit(expired);
        }
        let Some(pending) = self.pending.take() else {
            return unfit(expired);
        };
        let preview = &pending.preview;
        let root = &pending.files[0];
        Self::unchanged(&pending)?;
        if pending.check_hyprland_keys {
            self.check_hyprland_keys(&preview.shortcut)?;
        }
        if preview.before == preview.after {
            return Ok(Applied {
                backup_path: None,
                warning: None,
            });
        }
        let cannot = |_| Unfit("Couldn't save the config. Nothing was changed.".to_owned());
        let folder = root.resolved.parent().unwrap_or(Path::new("/"));
        let temporary = folder.join(format!(".talia-capture-{}.tmp", preview.id));
        let mode = root.mode & 0o777;
        let mut staged = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&temporary)
            .map_err(cannot)?;
        let backup = {
            let mut name = root.resolved.clone().into_os_string();
            name.push(format!(".talia-capture-backup-{}", preview.id));
            PathBuf::from(name)
        };
        let saved = (|| {
            staged.write_all(preview.after.as_bytes()).map_err(cannot)?;
            // The mask of the process must not narrow what the person had.
            staged
                .set_permissions(fs::Permissions::from_mode(mode))
                .map_err(cannot)?;
            staged.sync_all().map_err(cannot)?;
            drop(staged);
            if desktop == Desktop::Niri {
                self.validate_niri(&root.path, &temporary)?;
            }
            Self::unchanged(&pending)?;
            let mut old = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&backup)
                .map_err(cannot)?;
            old.write_all(root.text.as_bytes()).map_err(cannot)?;
            old.sync_all().map_err(cannot)?;
            fs::rename(&temporary, &root.resolved).map_err(cannot)
        })();
        if let Err(error) = saved {
            fs::remove_file(&temporary).ok();
            return Err(error);
        }
        let mut warning = None;
        if desktop == Desktop::Hyprland && self.reload_hyprland().is_err() {
            warning = Some(
                "Config saved, but Hyprland couldn't reload it cleanly. Check hyprctl configerrors, then run hyprctl reload.",
            );
        }
        Ok(Applied {
            backup_path: Some(backup),
            warning,
        })
    }
}
