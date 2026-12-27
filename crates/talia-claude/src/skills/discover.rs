//! `discoverClaudeSkills`: the folders with skills, and what is in them.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use serde_json::{Map, Value};
use talia_prims::collate::locale_compare;
use talia_prims::js;

use super::frontmatter;
use super::mention::can_be_named;
use super::plugins::{self, Plugin, name_key};
use super::{Scope, Skill};
use crate::launch;
use crate::settings::{Instance, var};

/// The names of skills that come from the claude.ai account.
const SYNCED_PREFIX: &str = "anthropic-skills";

pub(super) struct Root {
    pub directory: PathBuf,
    pub scope: Scope,
    /// What a plugin's skills have before their name.
    pub prefix: Option<String>,
    pub synced: bool,
}

#[derive(Clone, Copy)]
struct Override {
    enabled: bool,
    user_only: bool,
}

/// `readSkillSettings`.
#[derive(Default)]
pub(super) struct Switches {
    overrides: HashMap<String, Override>,
    /// By key (`name@marketplace`), in the order of the files.
    pub plugins: HashMap<String, bool>,
    /// Names that the machine's administrator decided.
    pub managed: HashSet<String>,
    plugins_hidden: bool,
    skills_hidden: bool,
}

/// `Array.prototype.sort` without a comparison.
pub(super) fn compare(left: &str, right: &str) -> Ordering {
    left.encode_utf16().cmp(right.encode_utf16())
}

/// Text of a file as `TextDecoder` reads it.
pub(super) fn read_text(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    Some(String::from_utf8_lossy(bytes).into_owned())
}

/// `findRepositoryRoot`.
pub(super) fn repository_root(folder: &Path) -> Option<&Path> {
    folder.ancestors().find(|it| it.join(".git").exists())
}

/// Folders, and links that may lead to one, sorted
/// (`directoryCandidateNames`).
pub(super) fn folders_in(directory: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(directory).into_iter().flatten().flatten();
    let mut names: Vec<String> = entries
        .filter(|entry| {
            entry
                .file_type()
                .is_ok_and(|kind| kind.is_dir() || kind.is_symlink())
        })
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort_by(|left, right| compare(left, right));
    names
}

/// One settings file. A value of the wrong kind makes Claude drop all of it.
fn settings_file(path: &Path) -> Option<Map<String, Value>> {
    let Ok(Value::Object(file)) = talia_json::parse_lenient(&read_text(path)?) else {
        return None;
    };
    let valid = |name: &str, value: &dyn Fn(&Value) -> bool| match file.get(name) {
        None => true,
        Some(Value::Object(map)) => map.values().all(value),
        Some(_) => false,
    };
    let known = |value: &Value| {
        let known = ["on", "name-only", "user-invocable-only", "off"];
        value.as_str().is_some_and(|value| known.contains(&value))
    };
    (valid("skillOverrides", &known) && valid("enabledPlugins", &|_| true)).then_some(file)
}

fn switches(instance: &Instance, config: &Path, cwd: Option<&str>) -> Switches {
    let mut found = Switches::default();
    let project = cwd.map(|cwd| Path::new(cwd).join(".claude"));
    let shared = project.as_ref().map(|it| it.join("settings.json"));
    let managed = instance.places.managed.join("managed-settings.json");
    let mut files = vec![config.join("settings.json")];
    files.extend(shared.clone());
    files.extend(project.map(|it| it.join("settings.local.json")));
    if let Some(cwd) = cwd {
        let folder = launch::resolve(None, cwd);
        let root = repository_root(&folder).filter(|root| *root != Path::new(cwd));
        files.extend(root.map(|root| root.join(".claude/settings.local.json")));
    }
    files.push(managed.clone());
    for path in files {
        let Some(file) = settings_file(&path) else {
            continue;
        };
        let entries = |name: &str| file.get(name).and_then(Value::as_object);
        for (name, value) in entries("skillOverrides").into_iter().flatten() {
            let value = Override {
                enabled: value != "off",
                user_only: value == "user-invocable-only",
            };
            found.overrides.insert(name.clone(), value);
        }
        for (key, value) in entries("enabledPlugins").into_iter().flatten() {
            // Longer forms replace what a weaker file says, and enable nothing.
            let Some(enabled) = value.as_bool() else {
                found.plugins.remove(key);
                continue;
            };
            found.plugins.insert(key.clone(), enabled);
            if path == managed
                && let Some((name, _)) = key.split_once('@')
            {
                found.managed.insert(name_key(name));
            }
        }
        // Claude does not take this from the settings a project shares.
        if Some(&path) != shared.as_ref() {
            let off = |name: &str| file.get(name) == Some(&Value::Bool(false));
            found.plugins_hidden |= off("syncClaudeAiPlugins");
            found.skills_hidden |= off("syncClaudeAiSkills");
        }
    }
    found
}

/// The `<org>_<account>` folder of the signed-in account
/// (`resolveSyncedPluginBucket`).
fn bucket(instance: &Instance, config: &Path) -> Option<String> {
    let env = &instance.env;
    let own_config = var(env, "CLAUDE_CONFIG_DIR").is_some_and(|dir| !js::trim(dir).is_empty());
    let file = if own_config {
        config.join(".claude.json")
    } else {
        instance.places.home.join(".claude.json")
    };
    let text = |value: &Value| value.as_str().map(str::to_owned);
    let account = read_text(&file)
        .and_then(|contents| talia_json::parse(&contents).ok())
        .and_then(|file| file.get("oauthAccount")?.as_object().cloned())
        .filter(|account| account.get("organizationUuid").is_none_or(Value::is_string));
    let organization = var(env, "CLAUDE_CODE_ORGANIZATION_UUID")
        .map(str::to_owned)
        .or_else(|| account.as_ref()?.get("organizationUuid").and_then(text))?;
    let token = var(env, "CLAUDE_CODE_OAUTH_TOKEN").is_some_and(|token| !token.is_empty());
    let account = match account.filter(|_| !token) {
        Some(account) => account.get("accountUuid").and_then(text)?,
        None => var(env, "CLAUDE_CODE_ACCOUNT_UUID")
            .filter(|id| is_uuid(id))
            .unwrap_or("unbound")
            .to_owned(),
    };
    (is_uuid(&organization) && (account == "unbound" || is_uuid(&account)))
        .then(|| format!("{organization}_{account}").to_ascii_lowercase())
}

fn is_uuid(text: &str) -> bool {
    let parts: Vec<&str> = text.split('-').collect();
    let hex = |part: &&str| part.bytes().all(|byte| byte.is_ascii_hexdigit());
    parts.iter().map(|part| part.len()).eq([8, 4, 4, 4, 12]) && parts.iter().all(hex)
}

/// Letters, digits, `_` and `-` stay; anything else is one `-` for each unit of
/// JavaScript's text.
fn plain(name: &str) -> String {
    let mut out = String::new();
    for character in name.chars() {
        if character.is_ascii_alphanumeric() || matches!(character, '_' | '-') {
            out.push(character);
        } else {
            out.extend(std::iter::repeat_n('-', character.len_utf16()));
        }
    }
    out
}

impl Instance {
    /// The skills Claude has in `cwd`, by name. Of two with one name the first
    /// wins: the machine's, the user's, then the project's. Reads many files, so
    /// it belongs on a blocking thread.
    pub fn skills(&self, cwd: Option<&str>) -> Vec<Skill> {
        let config = &self.config_dir_in(cwd);
        let switches = switches(self, config, cwd);
        let mut found: IndexMap<String, Skill> = IndexMap::new();
        for root in self.skill_roots(config, cwd, &switches) {
            for (entry, path) in skill_files(&root) {
                if let Some(skill) = skill(&root, &entry, &path, &switches) {
                    found.entry(skill.name.clone()).or_insert(skill);
                }
            }
        }
        let mut skills: Vec<Skill> = found.into_values().collect();
        skills.sort_by(|left, right| locale_compare(&left.name, &right.name));
        skills
    }

    fn skill_roots(&self, config: &Path, cwd: Option<&str>, switches: &Switches) -> Vec<Root> {
        let own = |directory: PathBuf, scope| Root {
            directory,
            scope,
            prefix: None,
            synced: false,
        };
        let mut roots = vec![
            own(self.places.managed.join(".claude/skills"), Scope::User),
            own(config.join("skills"), Scope::User),
        ];
        if let Some(cwd) = cwd {
            let directory = Path::new(cwd).join(".claude/skills");
            roots.push(own(directory, Scope::Project));
        }
        for directory in launch::directories(&self.settings.launch_args) {
            if !directory.is_empty() && (cwd.is_some() || Path::new(&directory).is_absolute()) {
                let directory = launch::resolve(cwd, &directory).join(".claude/skills");
                roots.push(own(directory, Scope::Project));
            }
        }
        if !switches.skills_hidden
            && let Some(bucket) = bucket(self, config)
        {
            let synced = config.join("skills/synced");
            if synced.join(format!(".bucket-{bucket}")).exists() {
                roots.push(Root {
                    directory: synced.join(bucket),
                    scope: Scope::User,
                    prefix: Some(SYNCED_PREFIX.to_owned()),
                    synced: true,
                });
            }
        }
        let plugins = self.plugins(config, cwd, switches);
        roots.extend(plugins.into_iter().flat_map(|plugin| plugin.roots));
        roots
    }

    fn plugins(&self, config: &Path, cwd: Option<&str>, switches: &Switches) -> Vec<Plugin> {
        let has_synced = !switches.plugins_hidden && config.join("plugins/synced").exists();
        let bucket = has_synced.then(|| bucket(self, config)).flatten();
        plugins::plugins(self, config, cwd, switches, bucket)
    }

    /// The folders of the plugins that Claude loads in `cwd`.
    pub(crate) fn plugin_folders(&self, cwd: Option<&str>) -> Vec<PathBuf> {
        let config = &self.config_dir_in(cwd);
        let plugins = self.plugins(config, cwd, &switches(self, config, cwd));
        plugins.into_iter().map(|plugin| plugin.folder).collect()
    }
}

/// The name of each skill's folder, and its `SKILL.md`.
fn skill_files(root: &Root) -> Vec<(String, PathBuf)> {
    let single = root.directory.join("SKILL.md");
    if root.prefix.is_some() && single.exists() {
        let name = root.directory.file_name().unwrap_or_default();
        return vec![(name.to_string_lossy().into_owned(), single)];
    }
    let entries = folders_in(&root.directory).into_iter();
    entries
        .map(|entry| {
            let path = root.directory.join(&entry).join("SKILL.md");
            (entry, path)
        })
        .collect()
}

fn skill(root: &Root, entry: &str, path: &Path, switches: &Switches) -> Option<Skill> {
    let fields = frontmatter::read(&read_text(path)?)?;
    let folder = js::trim(entry);
    if folder.is_empty() {
        return None;
    }
    let (name, switch) = match &root.prefix {
        None => {
            let reserved = |name: &str| {
                let name = js::to_lower_case(name);
                let rest = name.strip_prefix(SYNCED_PREFIX);
                rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
            };
            if reserved(folder) || fields.name.as_deref().is_some_and(reserved) {
                return None;
            }
            (folder.to_owned(), switches.overrides.get(folder))
        }
        Some(prefix) if root.synced => {
            let name = format!("{prefix}:{entry}");
            let switch = switches.overrides.get(&name);
            (name, switch.or_else(|| switches.overrides.get(folder)))
        }
        Some(prefix) => {
            // Only a plugin that is one skill goes by the name in the file.
            let single = path.parent() == Some(&root.directory);
            let declared = fields.name.as_deref().filter(|_| single);
            let own = declared.map(|name| {
                let rest = name.strip_prefix(prefix.as_str());
                rest.and_then(|rest| rest.strip_prefix(':')).unwrap_or(name)
            });
            let own = own.filter(|own| !own.is_empty()).unwrap_or(entry);
            (format!("{prefix}:{}", plain(own)), None)
        }
    };
    if root.prefix.is_some() && !can_be_named(&name) {
        return None;
    }
    Some(Skill {
        name,
        path: path.display().to_string(),
        enabled: switch.is_none_or(|switch| switch.enabled),
        scope: root.scope,
        description: fields.description,
        user_invocation_only: fields.user_invocation_only
            || switch.is_some_and(|switch| switch.user_only),
        user_invocable: !fields.not_user_invocable,
    })
}
