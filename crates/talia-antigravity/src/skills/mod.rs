//! The skills `agy` has in a folder (`Drivers/AntigravitySkills.ts`): the
//! user's, the project's, those a `skills.json` names, those of the profile's
//! plugins and those `agy` brings along.

mod frontmatter;

use std::collections::HashSet;
use std::fs::{self, Metadata};
use std::io::{self, Read as _};
use std::path::{Component, Path, PathBuf};

use indexmap::IndexMap;
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value, json};
use talia_prims::{collate, js};

/// Scope of the skills `agy` brings along. It uses only some of them, and lists
/// those as commands.
pub(crate) const BUILT_IN: &str = "system";

const MAX_SKILL_BYTES: u64 = 1_000_000;
const MAX_SCAN_BYTES: i64 = 8_000_000;
const MAX_SCAN_ENTRIES: usize = 10_000;
const MAX_INHERIT_DEPTH: usize = 10;
/// Frontmatter usually fits in one.
const CHUNK: usize = 1024;
/// `ELOOP`: a link that leads back to itself resolves nowhere, like a link to
/// nothing.
const LOOP: i32 = rustix::io::Errno::LOOP.raw_os_error();

/// Where `agy` looks for a plugin's manifest. It reads the first one present.
const MANIFESTS: [&[&str]; 3] = [
    &[".antigravity-plugin", "plugin.json"],
    &[".gemini-plugin", "plugin.json"],
    &["plugin.json"],
];
/// `agy` ignores `skills` in a manifest of the Agent Plugins format.
const AGENT_PLUGINS: &str = "https://agent-plugins.org/schemas/";

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("Antigravity skill discovery exceeded its scan limit at '{0}'.")]
    Spent(PathBuf),
    #[error("Antigravity could not read skills at '{0}': {1}")]
    Unreadable(PathBuf, io::Error),
}

/// What is not there is not an error.
fn present<T>(path: &Path, read: io::Result<T>) -> Result<Option<T>, Error> {
    match read {
        Ok(read) => Ok(Some(read)),
        Err(error)
            if error.kind() == io::ErrorKind::NotFound || error.raw_os_error() == Some(LOOP) =>
        {
            Ok(None)
        }
        Err(error) => Err(Error::Unreadable(path.to_owned(), error)),
    }
}

/// `path.resolve`: `.` and `..` are taken by their names.
fn resolve(base: &Path, path: impl AsRef<Path>) -> PathBuf {
    let mut out = PathBuf::new();
    for part in base.join(path).components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            part => out.push(part),
        }
    }
    out
}

fn name_of(path: &Path) -> &str {
    path.file_name().and_then(|it| it.to_str()).unwrap_or("")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    File,
    Directory,
    Link,
    Other,
}

fn kind(info: &Metadata) -> Kind {
    let of = info.file_type();
    if of.is_symlink() {
        Kind::Link
    } else if of.is_dir() {
        Kind::Directory
    } else if of.is_file() {
        Kind::File
    } else {
        Kind::Other
    }
}

/// The names in a folder and what each is, in the order of `a < b`.
fn entries(path: &Path) -> Result<Option<Vec<(String, Kind)>>, Error> {
    let Some(listed) = present(path, fs::read_dir(path))? else {
        return Ok(None);
    };
    let mut found = Vec::new();
    for entry in listed {
        let entry = entry.map_err(|error| Error::Unreadable(path.to_owned(), error))?;
        let kind = entry.file_type().map_or(Kind::Link, |of| {
            if of.is_symlink() {
                Kind::Link
            } else if of.is_dir() {
                Kind::Directory
            } else if of.is_file() {
                Kind::File
            } else {
                Kind::Other
            }
        });
        found.push((entry.file_name().to_string_lossy().into_owned(), kind));
    }
    found.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
    Ok(Some(found))
}

/// The native loader orders child paths as Go's `URL.EscapedPath` writes them.
fn sort_key(name: &str) -> String {
    let mut key = String::new();
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || b";,/:@&=+$-_.~".contains(&byte) {
            key.push(char::from(byte));
        } else {
            key.push_str(&format!("%{byte:02X}"));
        }
    }
    key
}

#[derive(Clone, Default)]
struct Filter {
    include: Vec<Vec<String>>,
    exclude: Vec<String>,
}

impl Filter {
    fn takes(&self, name: &str) -> bool {
        let has = |list: &Vec<String>| list.iter().any(|it| it == name);
        self.include.iter().all(has) && !has(&self.exclude)
    }

    fn is_empty(&self) -> bool {
        self.include.is_empty() && self.exclude.is_empty()
    }

    fn narrowed(&self, place: &Place) -> Self {
        let mut narrowed = self.clone();
        if let Some(only) = place.include_only.as_ref().filter(|it| !it.is_empty()) {
            narrowed.include.push(only.clone());
        }
        if let Some(not) = &place.exclude {
            narrowed.exclude.extend(not.iter().cloned());
        }
        narrowed
    }
}

/// An entry of a `skills.json`.
#[derive(Deserialize)]
struct Place {
    path: String,
    include_only: Option<Vec<String>>,
    exclude: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct SkillsConfig {
    inherits: Option<Vec<Place>>,
    entries: Option<Vec<Place>>,
}

/// A field that may be left out but not be `null`.
fn given<'de, D: Deserializer<'de>, T: Deserialize<'de>>(from: D) -> Result<Option<T>, D::Error> {
    T::deserialize(from).map(Some)
}

#[derive(Deserialize)]
struct Manifest {
    #[serde(default, rename = "$schema")]
    schema: Option<Value>,
    #[serde(default, deserialize_with = "given")]
    disabled: Option<bool>,
    #[serde(default)]
    skills: Option<OneOrMany>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

#[derive(Deserialize)]
struct Preferences {
    #[serde(default, deserialize_with = "given")]
    plugins: Option<Map<String, Value>>,
}

/// An object, not a list of its fields.
fn object<'a, T: Deserialize<'a>>(text: &'a str) -> Option<T> {
    let is_object = js::trim_start(text).starts_with('{');
    is_object.then(|| serde_json::from_str(text).ok()).flatten()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// A skill, or a folder of them.
    Directory,
    /// `.agent(s)/skills`: always a folder of skills.
    AgentRoot,
    /// A folder inside one of those.
    Child,
    /// What a `skills.json` or a plugin's manifest names: a file, too.
    Manifest,
}

struct Scan {
    bytes: i64,
    entries: usize,
    /// By name; the first one counts.
    skills: IndexMap<String, Value>,
    /// Scanned without a filter: again they would add nothing.
    seen: HashSet<PathBuf>,
}

impl Scan {
    /// Reads a small file whole, out of what is left to read.
    fn text(&mut self, path: &Path, size: u64) -> Result<Option<String>, Error> {
        let limit = i64::try_from(MAX_SKILL_BYTES).map_or(0, |most| most.min(self.bytes));
        if i64::try_from(size).map_or(true, |size| size > limit) {
            return Err(Error::Spent(path.to_owned()));
        }
        let Some(text) = present(path, fs::read(path))? else {
            return Ok(None);
        };
        self.bytes -= i64::try_from(text.len()).unwrap_or(i64::MAX);
        Ok(Some(String::from_utf8_lossy(&text).into_owned()))
    }

    /// The file up to the end of its frontmatter, so that a long skill does not
    /// use up what is left to read.
    fn head(&mut self, path: &Path) -> Result<Option<String>, Error> {
        let Some(info) = present(path, fs::metadata(path))? else {
            return Ok(None);
        };
        if !info.is_file() {
            return Ok(None);
        }
        let limit = i64::try_from(MAX_SKILL_BYTES).map_or(0, |most| most.min(self.bytes));
        let limit = usize::try_from(limit).unwrap_or(0);
        let Some(file) = present(path, fs::File::open(path))? else {
            return Ok(None);
        };
        let mut file = file.take(u64::try_from(limit).unwrap_or(0) + 1);
        let (mut read, mut dashes, mut marks, mut end) = (Vec::new(), 0, 0, None);
        let mut chunk = [0; CHUNK];
        while end.is_none() {
            let mut filled = 0;
            while filled < CHUNK {
                let got = file
                    .read(&mut chunk[filled..])
                    .map_err(|error| Error::Unreadable(path.to_owned(), error))?;
                if got == 0 {
                    break;
                }
                filled += got;
            }
            for (at, byte) in chunk[..filled].iter().enumerate() {
                dashes = if *byte == b'-' { dashes + 1 } else { 0 };
                if dashes == 3 {
                    (dashes, marks) = (0, marks + 1);
                    if marks == 2 && end.is_none() {
                        end = Some(read.len() + at + 1);
                    }
                }
            }
            read.extend_from_slice(&chunk[..filled]);
            if filled < CHUNK {
                break;
            }
        }
        self.bytes -= i64::try_from(read.len()).unwrap_or(i64::MAX);
        if end.unwrap_or(read.len()) > limit {
            return Err(Error::Spent(path.to_owned()));
        }
        read.truncate(end.unwrap_or(read.len()));
        Ok(Some(String::from_utf8_lossy(&read).into_owned()))
    }

    fn skill(&mut self, path: &Path, scope: &str, plugin: Option<&str>) -> Result<(), Error> {
        let file = name_of(path);
        if file.to_lowercase() != "skill.md" || !file.ends_with(".md") {
            return Ok(());
        }
        let Some(text) = self.head(path)? else {
            return Ok(());
        };
        let Some(found) = frontmatter::read(&text) else {
            return Ok(());
        };
        let name = if found.name.is_empty() {
            file[..file.len() - 3].to_owned()
        } else {
            found.name
        };
        // Native names are not trimmed, and none is renamed to fit the list.
        if name.is_empty() || name != js::trim(&name) || self.skills.contains_key(&name) {
            return Ok(());
        }
        let mut skill = json!({"name": name});
        if let Some(description) = found.description {
            skill["description"] = json!(description);
        }
        skill["path"] = json!(path.display().to_string());
        skill["scope"] = json!(scope);
        skill["enabled"] = json!(true);
        if let Some(plugin) = plugin {
            skill["displayName"] = json!(format!("{plugin}:{name}"));
        }
        self.skills.insert(name, skill);
        Ok(())
    }

    fn directory(
        &mut self,
        path: &Path,
        scope: &str,
        mode: Mode,
        filter: &Filter,
        plugin: Option<&str>,
        entry: Option<Kind>,
    ) -> Result<(), Error> {
        let what = match entry {
            None | Some(Kind::Link) => present(path, fs::metadata(path))?.map(|info| kind(&info)),
            known => known,
        };
        if what == Some(Kind::File) && mode == Mode::Manifest {
            if self.entries == 0 {
                return Err(Error::Spent(path.to_owned()));
            }
            self.entries -= 1;
            if filter.takes(path.parent().map_or("", name_of)) {
                self.skill(path, scope, plugin)?;
            }
            return Ok(());
        }
        if what != Some(Kind::Directory) {
            return Ok(());
        }
        if plugin.is_none() && matches!(mode, Mode::Directory | Mode::Manifest) {
            let resolved = resolve(Path::new("/"), path);
            if self.seen.contains(&resolved) {
                return Ok(());
            }
            if filter.is_empty() {
                self.seen.insert(resolved);
            }
        }
        let Some(listed) = entries(path)? else {
            return Ok(());
        };
        self.entries = self
            .entries
            .checked_sub(listed.len())
            .ok_or_else(|| Error::Spent(path.to_owned()))?;
        let own = listed
            .iter()
            .find(|(name, _)| name.to_lowercase() == "skill.md");
        if let Some((name, _)) = own
            && mode != Mode::AgentRoot
        {
            if filter.takes(name_of(path)) {
                self.skill(&path.join(name), scope, plugin)?;
            }
            return Ok(());
        }
        if mode == Mode::Child {
            return Ok(());
        }
        let mut children: Vec<_> = listed
            .iter()
            .filter(|(name, kind)| *kind != Kind::File && filter.takes(name))
            .map(|(name, kind)| (sort_key(name), name, *kind))
            .collect();
        children.sort_by(|a, b| a.0.cmp(&b.0));
        let all = Filter::default();
        for (_, name, kind) in children {
            let child = path.join(name);
            self.directory(&child, scope, Mode::Child, &all, plugin, Some(kind))?;
        }
        Ok(())
    }

    /// What a `skills.json` names, and what it inherits.
    #[allow(clippy::too_many_arguments)]
    fn config(
        &mut self,
        path: &Path,
        base: &Path,
        home: Option<&Path>,
        scope: &str,
        filter: &Filter,
        visited: &mut Vec<PathBuf>,
    ) -> Result<(), Error> {
        let resolved = resolve(Path::new("/"), path);
        if visited.len() > MAX_INHERIT_DEPTH || visited.contains(&resolved) {
            return Ok(());
        }
        let Some(info) = present(&resolved, fs::metadata(&resolved))? else {
            return Ok(());
        };
        if !info.is_file() {
            return Ok(());
        }
        let Some(text) = self.text(&resolved, info.len())? else {
            return Ok(());
        };
        let Some(config) = object::<SkillsConfig>(&text) else {
            return Ok(());
        };
        // `~` and `~/` are the home folder where this `agy` says so; `~name`
        // stays relative.
        let at = |raw: &str| {
            let below = raw.strip_prefix('~');
            match (home, below) {
                (Some(home), Some(rest)) if rest.is_empty() || rest.starts_with('/') => {
                    resolve(home, rest.trim_start_matches('/'))
                }
                _ => resolve(base, raw),
            }
        };
        visited.push(resolved);
        for place in config.inherits.unwrap_or_default() {
            let inherited = at(&place.path);
            let base = inherited.parent().unwrap_or(base).to_owned();
            let narrowed = filter.narrowed(&place);
            self.config(&inherited, &base, home, scope, &narrowed, visited)?;
        }
        visited.pop();
        for place in config.entries.unwrap_or_default() {
            let narrowed = filter.narrowed(&place);
            let folder = at(&place.path);
            self.directory(&folder, scope, Mode::Manifest, &narrowed, None, None)?;
        }
        Ok(())
    }

    /// The folders a plugin's manifest adds to its `skills/`. `None`: `agy`
    /// skips the plugin.
    fn manifest(
        &mut self,
        plugin: &Path,
        enabled: Option<bool>,
    ) -> Result<Option<Vec<PathBuf>>, Error> {
        for segments in MANIFESTS {
            let path = segments
                .iter()
                .fold(plugin.to_owned(), |path, it| path.join(it));
            let info = present(&path, fs::metadata(&path))?;
            let Some(info) = info.filter(Metadata::is_file) else {
                continue;
            };
            let Some(text) = self.text(&path, info.len())? else {
                return Ok(None);
            };
            let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
            let Some(manifest) = object::<Manifest>(text) else {
                return Ok(None);
            };
            // One that disables itself needs the settings to enable it.
            if manifest.disabled == Some(true) && enabled != Some(true) {
                return Ok(None);
            }
            let format = manifest.schema.as_ref().and_then(Value::as_str);
            if format.is_some_and(|format| format.starts_with(AGENT_PLUGINS)) {
                return Ok(Some(Vec::new()));
            }
            let folders = match manifest.skills {
                None => Vec::new(),
                Some(OneOrMany::One(folder)) => vec![folder],
                Some(OneOrMany::Many(folders)) => folders,
            };
            let folders = folders.iter().map(|folder| resolve(plugin, folder));
            return Ok(Some(folders.collect()));
        }
        Ok(None)
    }

    fn plugins(&mut self, profile: &Path) -> Result<(), Error> {
        let folder = profile.join("config/plugins");
        let Some(plugins) = entries(&folder)?.filter(|it| !it.is_empty()) else {
            return Ok(());
        };
        let path = profile.join("config/config.json");
        let info = present(&path, fs::metadata(&path))?.filter(Metadata::is_file);
        let text = match info {
            Some(info) if info.len() > MAX_SKILL_BYTES => return Err(Error::Spent(path)),
            Some(_) => present(&path, fs::read_to_string(&path))?,
            None => None,
        };
        let preferences = text.as_deref().and_then(object::<Preferences>);
        let preferences = preferences.and_then(|it| it.plugins).unwrap_or_default();
        // One entry of the wrong form leaves the whole file unread.
        let is_read = preferences.values().all(|it| {
            it.as_object()
                .is_some_and(|it| it.get("enabled").is_none_or(Value::is_boolean))
        });
        let all = Filter::default();
        for (name, kind) in plugins {
            let enabled = is_read
                .then(|| preferences.get(&name)?.get("enabled")?.as_bool())
                .flatten();
            if enabled == Some(false) {
                continue;
            }
            let plugin = folder.join(&name);
            let kind = match kind {
                Kind::Link => {
                    present(&plugin, fs::metadata(&plugin))?.map(|info| self::kind(&info))
                }
                kind => Some(kind),
            };
            if kind != Some(Kind::Directory) {
                continue;
            }
            let Some(named) = self.manifest(&plugin, enabled)? else {
                continue;
            };
            let own = plugin.join("skills");
            self.directory(&own, "user", Mode::Directory, &all, Some(&name), None)?;
            for folder in named {
                self.directory(&folder, "user", Mode::Manifest, &all, Some(&name), None)?;
            }
        }
        Ok(())
    }
}

/// Where one of the two global folders of the user is read from: the profile's
/// entry for it, where it has one of its own.
fn user_roots(own: &Path, global: PathBuf) -> Result<Vec<PathBuf>, Error> {
    let info = present(own, fs::symlink_metadata(own))?;
    let what = info.as_ref().map(kind);
    if what == Some(Kind::Link) {
        let target = present(own, fs::read_link(own))?;
        let parent = own.parent().unwrap_or(own);
        let root = target.map_or_else(|| global.clone(), |target| resolve(parent, target));
        // Before the profile is prepared, a link of the user's and the global
        // folder can both supply skills.
        if root != global {
            return Ok(vec![root, global]);
        }
    }
    if what != Some(Kind::Directory) {
        return Ok(vec![global]);
    }
    let has_some = entries(own)?.is_some_and(|it| !it.is_empty());
    Ok(vec![if has_some { own.to_owned() } else { global }])
}

pub(crate) struct Places<'a> {
    pub cwd: &'a Path,
    /// The home `agy` sees.
    pub home: &'a Path,
    /// The instance's `GEMINI_HOME`.
    pub profile: &'a Path,
    /// Whether this `agy` takes a leading `~` in the user's `skills.json` for
    /// the home folder (1.5.30).
    pub expands_home: bool,
}

/// `discoverAntigravitySkills`, in the order of their names. Reads files.
pub(crate) fn discover(places: &Places<'_>) -> Result<Vec<Value>, Error> {
    let Places {
        cwd,
        home,
        profile,
        expands_home,
    } = *places;
    let global = home.join(".gemini");
    let mut scan = Scan {
        bytes: MAX_SCAN_BYTES,
        entries: MAX_SCAN_ENTRIES,
        skills: IndexMap::new(),
        seen: HashSet::new(),
    };
    let of_user = |name: &str| user_roots(&profile.join(name), global.join(name));
    let mut roots = Vec::new();
    for root in of_user("config/skills")? {
        roots.push((root, "user", Mode::Directory));
    }
    roots.push((resolve(cwd, ".gemini/skills"), "project", Mode::Directory));
    for root in of_user("antigravity-cli/skills")? {
        roots.push((root, "user", Mode::Directory));
    }
    roots.push((resolve(cwd, ".agents/skills"), "project", Mode::AgentRoot));
    roots.push((resolve(cwd, ".agent/skills"), "project", Mode::AgentRoot));
    let all = Filter::default();
    for (root, scope, mode) in roots {
        scan.directory(&root, scope, mode, &all, None, None)?;
    }

    let home_in_configs = expands_home.then_some(home);
    let own = profile.join("config");
    let users = global.join("config");
    for (file, base, home, scope) in [
        (resolve(cwd, ".agents/skills.json"), cwd, None, "project"),
        (resolve(cwd, ".agent/skills.json"), cwd, None, "project"),
        // What `agy` itself loads; at launch it refers to the user's.
        (
            own.join("skills.json"),
            own.as_path(),
            home_in_configs,
            "user",
        ),
        (
            users.join("skills.json"),
            users.as_path(),
            home_in_configs,
            "user",
        ),
    ] {
        scan.config(&file, base, home, scope, &all, &mut Vec::new())?;
    }
    scan.plugins(profile)?;
    // Last, so that a skill of the user's with the same name counts; what
    // cannot be read of them is left out.
    let built_in = profile.join("antigravity-acp/builtin/skills");
    if let Err(error) = scan.directory(&built_in, BUILT_IN, Mode::Directory, &all, None, None) {
        tracing::debug!(%error, "Antigravity's own skills were not all read");
    }
    let mut skills: Vec<(String, Value)> = scan.skills.into_iter().collect();
    skills.sort_by(|a, b| collate::locale_compare(&a.0, &b.0));
    Ok(skills.into_iter().map(|(_, skill)| skill).collect())
}
