//! The folders with skills that plugins bring: inline ones
//! (`discoverInlinePluginSkillRoots`), installed ones and those of the claude.ai
//! account (`discoverPluginSkillRoots`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use talia_prims::js;
use unicode_normalization::UnicodeNormalization;

use super::Scope;
use super::discover::{Root, Switches, compare, folders_in, read_text, repository_root};
use crate::launch;
use crate::settings::{Instance, var};

const MANIFEST: &str = ".claude-plugin/plugin.json";

/// `pluginNameKey`: Claude compares the names without case.
pub(super) fn name_key(name: &str) -> String {
    js::to_lower_case(&name.nfc().collect::<String>())
}

fn read_json(path: &Path) -> Option<Value> {
    talia_json::parse(&read_text(path)?).ok()
}

/// One text or a list of them. `Err` for anything else.
fn texts(value: Option<&Value>) -> Result<Option<Vec<String>>, ()> {
    let text = |value: &Value| value.as_str().map(str::to_owned).ok_or(());
    match value {
        None => Ok(None),
        Some(Value::Array(values)) => values.iter().map(text).collect::<Result<_, _>>().map(Some),
        Some(value) => Ok(Some(vec![text(value)?])),
    }
}

#[derive(Default)]
struct Manifest {
    name: Option<String>,
    skills: Option<Vec<String>>,
    off_by_default: bool,
}

/// `readPluginManifest`. An invalid one counts as none.
fn manifest(plugin: &Path) -> Manifest {
    let read = || {
        let file = read_json(&plugin.join(MANIFEST))?;
        let file = file.as_object()?;
        let name = match file.get("name") {
            None => None,
            Some(Value::String(name)) if !name.is_empty() => Some(name.clone()),
            Some(_) => return None,
        };
        Some(Manifest {
            name,
            skills: texts(file.get("skills")).ok()?,
            off_by_default: file.get("defaultEnabled") == Some(&Value::Bool(false)),
        })
    };
    read().unwrap_or_default()
}

/// `containedSkillDirectories`: those that exist inside the plugin, also when
/// links are followed.
fn contained(install: &Path, declared: &[String]) -> Vec<PathBuf> {
    let Ok(real) = install.canonicalize() else {
        return Vec::new();
    };
    let directories = declared
        .iter()
        .map(|relative| launch::resolve(install.to_str(), relative));
    directories
        .filter(|directory| directory.starts_with(install))
        .filter(|directory| {
            directory
                .canonicalize()
                .is_ok_and(|it| it.starts_with(&real))
        })
        .collect()
}

/// A plugin that Claude loads, and its folders with skills.
pub(super) struct Plugin {
    pub folder: PathBuf,
    pub roots: Vec<Root>,
}

/// `pluginSkillRoots`. `listed` are the skills a marketplace names.
fn described(
    install: &Path,
    scope: Scope,
    prefix: &str,
    manifest: &Manifest,
    listed: Option<&[String]>,
) -> Plugin {
    let default = install.join("skills");
    let listed = contained(install, listed.unwrap_or_default());
    let directories = if listed.is_empty() {
        let has_default = default.exists();
        let single = manifest.skills.is_none() && !has_default && install.join("SKILL.md").exists();
        let declared = contained(install, manifest.skills.as_deref().unwrap_or_default());
        let own = has_default.then_some(default);
        let own = own.or_else(|| single.then(|| install.to_owned()));
        own.into_iter().chain(declared).collect()
    } else {
        let listed = listed.into_iter();
        listed
            .map(|it| if it == install { default.clone() } else { it })
            .collect::<Vec<_>>()
    };
    let root = |directory| Root {
        directory,
        scope,
        prefix: Some(prefix.to_owned()),
        synced: false,
    };
    Plugin {
        folder: install.to_owned(),
        roots: directories.into_iter().map(root).collect(),
    }
}

/// `expandInlinePluginDirectory`: a plugin, or the plugins in a folder.
fn expand(directory: PathBuf) -> Vec<PathBuf> {
    let parts = [MANIFEST, "skills", "SKILL.md"];
    if parts.iter().any(|part| directory.join(part).exists()) {
        return vec![directory];
    }
    let children = folders_in(&directory).into_iter();
    children
        .map(|child| directory.join(child))
        .filter(|child| child.join(MANIFEST).exists())
        .collect()
}

fn file_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

/// All plugins, in the order in which names are taken.
pub(super) fn plugins(
    instance: &Instance,
    config: &Path,
    cwd: Option<&str>,
    switches: &Switches,
    bucket: Option<String>,
) -> Vec<Plugin> {
    let mut found = Vec::new();
    let mut inline = HashSet::new();
    let mut seen = HashSet::new();
    for directory in inline_directories(instance, cwd) {
        for install in expand(directory) {
            if !seen.insert(install.clone()) {
                continue;
            }
            let manifest = manifest(&install);
            let prefix = manifest.name.clone().unwrap_or_else(|| file_name(&install));
            let switch = switches.plugins.get(&format!("{prefix}@inline"));
            let enabled = switch.copied().unwrap_or(!manifest.off_by_default);
            // What the administrator decided about a name also counts here.
            if !enabled || switches.managed.contains(&name_key(&prefix)) {
                continue;
            }
            inline.insert(name_key(&prefix));
            found.push(described(&install, Scope::User, &prefix, &manifest, None));
        }
    }
    let mut taken = inline.clone();
    found.extend(installed(
        instance, config, cwd, switches, &inline, &mut taken,
    ));
    if let Some(bucket) = bucket {
        found.extend(synced(config, &bucket, switches, taken));
    }
    found
}

/// `--plugin-dir`, then `CLAUDE_CODE_PLUGIN_DIRS`.
fn inline_directories(instance: &Instance, cwd: Option<&str>) -> Vec<PathBuf> {
    let mut directories: Vec<PathBuf> = launch::plugin_directories(&instance.settings.launch_args)
        .iter()
        .filter(|it| !it.is_empty() && (cwd.is_some() || Path::new(it).is_absolute()))
        .map(|it| launch::resolve(cwd, it))
        .collect();
    const NAME: &str = "CLAUDE_CODE_PLUGIN_DIRS";
    let listed = instance
        .own_settings_env(cwd, NAME)
        .or_else(|| var(&instance.env, NAME).map(str::to_owned));
    let listed = listed.unwrap_or_default();
    let listed = listed
        .split(':')
        .map(|entry| launch::expand_home(js::trim(entry), &instance.places.home))
        // Claude skips relative ones.
        .filter(|entry| Path::new(entry).is_absolute())
        .map(|entry| launch::resolve(None, &entry));
    directories.extend(listed);
    directories
}

/// `findPluginRepositoryRoot`: linked worktrees share what is installed for
/// their common repository.
fn plugin_repository(folder: &Path) -> Option<PathBuf> {
    let root = repository_root(folder)?;
    let shared = || {
        let pointer = read_text(&root.join(".git"))?;
        let target = pointer.strip_prefix("gitdir: ")?;
        let target = target.trim_end_matches(['\r', '\n']);
        let directory = launch::resolve(root.to_str(), Some(target).filter(|it| !it.is_empty())?);
        let line = |name: &str| {
            let line = js::trim(&read_text(&directory.join(name))?).to_owned();
            (!line.is_empty()).then(|| launch::resolve(directory.to_str(), &line))
        };
        let common = line("commondir")?;
        let back = line("gitdir")?.canonicalize().ok()?;
        let own = root.join(".git").canonicalize().ok()?;
        if directory.parent()? != common.join("worktrees") || back != own {
            return None;
        }
        if file_name(&common) == ".git" {
            common.parent().map(Path::to_owned)
        } else {
            Some(common)
        }
    };
    Some(shared().unwrap_or_else(|| root.to_owned()))
}

struct Install {
    /// For the user or the whole machine.
    everywhere: bool,
    path: String,
    project: Option<String>,
}

fn install(record: &Value) -> Option<Install> {
    let text = |name: &str| match record.get(name) {
        None => Some(None),
        Some(Value::String(text)) if !text.is_empty() => Some(Some(text.clone())),
        Some(_) => None,
    };
    let scope = text("scope")??;
    let everywhere = match scope.as_str() {
        "user" | "managed" => true,
        "project" | "local" => false,
        _ => return None,
    };
    Some(Install {
        everywhere,
        path: text("installPath")??,
        project: text("projectPath")?,
    })
}

fn installed(
    instance: &Instance,
    config: &Path,
    cwd: Option<&str>,
    switches: &Switches,
    inline: &HashSet<String>,
    taken: &mut HashSet<String>,
) -> Vec<Plugin> {
    let mut found = Vec::new();
    let cache = var(&instance.env, "CLAUDE_CODE_PLUGIN_CACHE_DIR").filter(|it| !it.is_empty());
    let directory = match cache {
        Some(cache) => launch::resolve(cwd, &launch::expand_home(cache, &instance.places.home)),
        None => config.join("plugins"),
    };
    let read = |name: &str| match read_json(&directory.join(name)) {
        Some(Value::Object(file)) => Some(file),
        _ => None,
    };
    let Some(Value::Object(installed)) =
        read("installed_plugins.json").and_then(|mut file| file.remove("plugins"))
    else {
        return found;
    };
    if !installed.values().all(Value::is_array) {
        return found;
    }
    // Claude sees its folder without links; the records have it as given.
    let workspace = cwd.map(|cwd| {
        let real = Path::new(cwd).canonicalize();
        real.unwrap_or_else(|_| launch::resolve(None, cwd))
    });
    let repository = workspace.as_deref().and_then(plugin_repository);
    let mut repositories: HashMap<PathBuf, Option<PathBuf>> = HashMap::new();
    let mut marketplaces = Marketplaces {
        known: read("known_marketplaces.json").unwrap_or_default(),
        read: HashMap::new(),
    };

    let mut plugins: Vec<(&String, &Value)> = installed.iter().collect();
    // Upstream sorts pairs, which JavaScript compares as `key,value`.
    plugins.sort_by(|(left, _), (right, _)| compare(&format!("{left},"), &format!("{right},")));
    for (key, records) in plugins {
        if switches.plugins.get(key) != Some(&true) {
            continue;
        }
        let records = records.as_array().into_iter().flatten();
        let records = records.filter_map(install).filter(|install| {
            if install.everywhere {
                return true;
            }
            let (Some(project), Some(workspace)) = (&install.project, &workspace) else {
                return false;
            };
            let project = launch::resolve(None, project);
            project == *workspace
                || repository.is_some()
                    && *repositories
                        .entry(project)
                        .or_insert_with_key(|project| plugin_repository(project))
                        == repository
        });
        let records: Vec<Install> = records.collect();
        let place = |install: &Install| launch::resolve(cwd, &install.path);
        let existing = records.iter().find(|install| place(install).exists());
        let Some(chosen) = existing.or(records.first()) else {
            continue;
        };
        let scope = if chosen.everywhere {
            Scope::User
        } else {
            Scope::Project
        };
        let entry = match key.rsplit_once('@') {
            Some((plugin, marketplace)) if !plugin.is_empty() => {
                marketplaces.entry(marketplace, plugin)
            }
            _ => Entry::default(),
        };
        let live = entry.live.filter(|path| path.exists());
        let path = live.unwrap_or_else(|| place(chosen));
        let manifest = manifest(&path);
        let short = key.split('@').next().unwrap_or_default();
        let prefix = manifest.name.clone().unwrap_or_else(|| short.to_owned());
        if prefix.is_empty() || inline.contains(&name_key(&prefix)) {
            continue;
        }
        // One whose folder is gone does not take the name.
        if existing.is_some() {
            taken.insert(name_key(&prefix));
        }
        let listed = entry.skills.as_deref();
        found.push(described(&path, scope, &prefix, &manifest, listed));
    }
    found
}

/// What a marketplace says about a plugin.
#[derive(Clone, Default)]
struct Entry {
    /// Its folder, when the marketplace is a folder on this machine.
    live: Option<PathBuf>,
    skills: Option<Vec<String>>,
}

struct Marketplaces {
    known: Map<String, Value>,
    read: HashMap<String, HashMap<String, Entry>>,
}

impl Marketplaces {
    fn entry(&mut self, marketplace: &str, plugin: &str) -> Entry {
        let known = &self.known;
        let entries = self
            .read
            .entry(marketplace.to_owned())
            .or_insert_with(|| read_marketplace(known.get(marketplace)).unwrap_or_default());
        entries.get(plugin).cloned().unwrap_or_default()
    }
}

fn read_marketplace(known: Option<&Value>) -> Option<HashMap<String, Entry>> {
    let known = known?.as_object()?;
    let location = known.get("installLocation")?.as_str()?;
    if location.is_empty() {
        return None;
    }
    let is_folder = match known.get("source") {
        None => false,
        Some(source) => source.as_object()?.get("source")?.as_str()? == "directory",
    };
    let file = Path::new(location).join(".claude-plugin/marketplace.json");
    let file = read_json(&file)?;
    let mut entries = HashMap::new();
    for plugin in file.get("plugins")?.as_array()? {
        let (Some(name), Some(source), Ok(skills)) = (
            plugin.get("name").and_then(Value::as_str),
            plugin.get("source"),
            texts(plugin.get("skills")),
        ) else {
            continue;
        };
        let entry = source.as_str().map(|source| {
            let live = launch::resolve(Some(location), source);
            let inside = live.starts_with(launch::resolve(None, location));
            // The list counts only for a plugin that is the marketplace itself.
            let is_root = source
                .split(['/', '\\'])
                .all(|part| matches!(part, "" | "."));
            Entry {
                live: (is_folder && inside).then_some(live),
                skills: skills.filter(|_| is_root),
            }
        });
        entries
            .entry(name.to_owned())
            .or_insert(entry.unwrap_or_default());
    }
    Some(entries)
}

/// `syncedPluginDirectoryName`.
fn synced_folder(name: &str) -> String {
    let name = name.replace(['<', '>', ':', '"', '|', '?', '*', '\\', '/'], "_");
    name.trim_end_matches(['.', ' ']).to_owned()
}

fn synced(
    config: &Path,
    bucket: &str,
    switches: &Switches,
    mut taken: HashSet<String>,
) -> Vec<Plugin> {
    let mut found = Vec::new();
    let folder = config.join("plugins/synced");
    if !folder.join(format!(".bucket-{bucket}")).exists() {
        return found;
    }
    let folder = folder.join(bucket);
    let off = switches.plugins.iter().filter(|(_, enabled)| !**enabled);
    let off = off.filter_map(|(key, _)| key.strip_suffix("@synced"));
    taken.extend(off.map(name_key));
    let file = read_json(&folder.join("manifest.json"));
    let plugins = file
        .as_ref()
        .and_then(|file| file.get("plugins")?.as_array());
    for plugin in plugins.into_iter().flatten() {
        let generation = plugin.get("generation");
        let (Some(_), Some(name), true) = (
            plugin.get("pluginId").and_then(Value::as_str),
            plugin.get("name").and_then(Value::as_str),
            generation.is_none_or(Value::is_number),
        ) else {
            continue;
        };
        let name = synced_folder(name);
        if name.is_empty() || name.starts_with('.') {
            continue;
        }
        let generation = generation
            .and_then(Value::as_f64)
            .filter(|it| it.fract() == 0.0 && *it >= 2.0);
        let path = folder.join(match generation {
            Some(generation) => format!("{name}~g{generation}"),
            None => name.clone(),
        });
        let manifest = manifest(&path);
        let prefix = manifest.name.clone().unwrap_or(name);
        // An installed plugin has the name first, then the first of these.
        if taken.insert(name_key(&prefix)) {
            found.push(described(&path, Scope::User, &prefix, &manifest, None));
        }
    }
    found
}
