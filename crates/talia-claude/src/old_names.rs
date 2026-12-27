//! What a person wrote about talia's tools while they had upstream's names:
//! rules of Claude's settings go over to the new names at each start of a CLI,
//! hooks and agent definitions cannot and are told of once. No file of the
//! person is changed.

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, ErrorKind};
use std::path::{Path, PathBuf};

use regex::Regex;
use serde_json::{Map, Value, json};
use talia_agent_names as names;
use yaml_rust2::Yaml;

use self::hooks::{Places, in_hooks};
use crate::launch;
use crate::settings::Instance;
use crate::skills::frontmatter;

pub mod hooks;

const KINDS: [&str; 3] = ["allow", "deny", "ask"];
/// Deeper nobody sorts agent definitions.
const AGENT_DEPTH: usize = 4;

/// What a CLI is started with so that what the person allowed and forbade
/// stays so.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Carried {
    /// Rules with the new names, by [`KINDS`].
    rules: [BTreeSet<String>; 3],
    /// The person switched talia's server off, or on in a list that names all
    /// servers there may be.
    denies_server: bool,
    allows_server: bool,
}

/// What a person is told in the thread.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Told {
    /// Said by every session: something they forbade may not be forbidden.
    pub warnings: Vec<String>,
    /// Said once on this machine.
    pub found: Vec<Found>,
    /// Whether it is written down that it was said.
    pub is_kept: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Hook,
    /// The definition of a subagent, or a skill.
    Agent,
}

/// An old name that no longer does what it was written for.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub kind: Kind,
    pub file: PathBuf,
    /// Where in the file.
    pub place: String,
    pub old: String,
    /// What to write instead, where that can be said.
    pub new: Option<String>,
}

impl Found {
    /// What is remembered of it. It has to be told again only when the file
    /// names something else.
    fn key(&self) -> String {
        format!("{}\n{}", self.file.display(), self.old)
    }
}

/// Reads everything Claude reads rules, hooks and agents from.
pub fn read(
    instance: &Instance,
    cwd: Option<&str>,
    launch_settings: Option<&Map<String, Value>>,
) -> (Carried, Told) {
    let mut carried = Carried::default();
    let mut told = Told::default();
    let mut managed_only = false;
    let mut managed_names_old = false;

    if let Some(settings) = launch_settings {
        carried.add(Carried::of(settings));
    }
    let flags = launch::flags(&instance.settings.launch_args);
    for (kind, flag) in [(0, "allowed"), (1, "disallowed")] {
        let spellings = [format!("{flag}Tools"), format!("{flag}-tools")];
        let values = spellings
            .iter()
            .filter_map(|name| flags.get(name)?.as_ref());
        for rule in values.flat_map(|value| split_rules(value)) {
            carried.rules[kind].extend(renamed_rules(rule));
        }
    }
    let places = Places {
        home: &instance.places.home,
        project: cwd.map(Path::new),
        plugin: None,
    };
    let own = instance
        .settings_files(cwd)
        .into_iter()
        .map(|file| (file, false));
    let managed = instance
        .managed_files()
        .into_iter()
        .map(|file| (file, true));
    for (file, is_managed) in own.chain(managed) {
        let settings = match read_settings(&file) {
            Ok(Some(settings)) => settings,
            Ok(None) => continue,
            Err(()) => {
                told.warnings.push(format!(
                    "Talia could not read {}. If it forbids any of talia's tools, or asks before one, that does not hold in this session: the tools have new names. Repair the file and send the message again.",
                    file.display()
                ));
                continue;
            }
        };
        let own = Carried::of(&settings);
        managed_names_old |= is_managed && own != Carried::default();
        carried.add(own);
        managed_only |= is_managed
            && [
                "allowManagedPermissionRulesOnly",
                "allowManagedMcpServersOnly",
            ]
            .iter()
            .any(|only| settings.get(*only) == Some(&Value::Bool(true)));
        told.found
            .extend(in_hooks(&file, settings.get("hooks"), &places));
    }
    if managed_only && managed_names_old {
        told.warnings.push(format!(
            "Your organization's settings for Claude have rules about the MCP server `{}`, which is now called `{}`, and let nobody else add rules. Until they have the new name too, these rules do not hold for talia's tools.",
            names::STORED_SERVER,
            names::SERVER
        ));
    }
    let mut agents = agent_files(instance, cwd);
    for plugin in instance.plugin_folders(cwd) {
        let manifest = plugin.join(".claude-plugin/plugin.json");
        let manifest = read_settings(&manifest).ok().flatten().unwrap_or_default();
        let mut files = vec![plugin.join("hooks/hooks.json")];
        let places = Places {
            plugin: Some(&plugin),
            ..places
        };
        for declared in one_or_more(manifest.get("hooks")) {
            match declared {
                Value::String(path) => files.push(plugin.join(path)),
                declared => {
                    let hooks = declared.get("hooks").unwrap_or(declared);
                    let file = plugin.join(".claude-plugin/plugin.json");
                    told.found.extend(in_hooks(&file, Some(hooks), &places));
                }
            }
        }
        files.sort();
        files.dedup();
        for file in files {
            let hooks = read_settings(&file).ok().flatten().unwrap_or_default();
            told.found
                .extend(in_hooks(&file, hooks.get("hooks"), &places));
        }
        agents.extend(files_below(vec![plugin.join("agents")], "md"));
        for path in one_or_more(manifest.get("agents")).filter_map(Value::as_str) {
            agents.push(plugin.join(path));
            agents.extend(files_below(vec![plugin.join(path)], "md"));
        }
    }
    agents.sort();
    agents.dedup();
    told.found.extend(
        agents
            .iter()
            .flat_map(|file| in_frontmatter(file, OF_AGENT, &places)),
    );
    let skills = instance.skills(cwd).into_iter().map(|it| it.path.into());
    let mut skills: Vec<PathBuf> = skills.collect();
    let project = cwd.map(|cwd| Path::new(cwd).join(".claude/commands"));
    let commands = [Some(instance.config_dir.join("commands")), project];
    skills.extend(files_below(commands.into_iter().flatten().collect(), "md"));
    skills.sort();
    skills.dedup();
    told.found.extend(
        skills
            .iter()
            .flat_map(|file| in_frontmatter(file, OF_SKILL, &places)),
    );
    (carried, told)
}

impl Carried {
    /// What one file says of talia's server or its tools by their old names.
    fn of(settings: &Map<String, Value>) -> Self {
        let permissions = settings.get("permissions");
        let rules = KINDS.map(|kind| {
            let rules = permissions.and_then(|all| all.get(kind)?.as_array());
            let rules = rules.into_iter().flatten().filter_map(Value::as_str);
            rules.flat_map(renamed_rules).collect()
        });
        let lists = |key: &str| {
            let servers = settings.get(key).and_then(Value::as_array);
            let mut servers = servers.into_iter().flatten();
            servers.any(|server| server["serverName"] == names::STORED_SERVER)
        };
        Self {
            rules,
            denies_server: lists("deniedMcpServers"),
            allows_server: lists("allowedMcpServers"),
        }
    }

    fn add(&mut self, other: Self) {
        for (mine, theirs) in self.rules.iter_mut().zip(other.rules) {
            mine.extend(theirs);
        }
        self.denies_server |= other.denies_server;
        self.allows_server |= other.allows_server;
    }

    /// Puts them into the settings a CLI is started with.
    pub fn into_settings(&self, settings: &mut Map<String, Value>) {
        // It was talia's own; whoever has that name now is somebody else, and
        // must not get what the person allowed talia.
        let mut denied = vec![names::STORED_SERVER];
        denied.extend(self.denies_server.then_some(names::SERVER));
        let server = |name: &str| json!({ "serverName": name });
        append(settings, "deniedMcpServers", denied.into_iter().map(server));
        if self.allows_server {
            append(settings, "allowedMcpServers", [server(names::SERVER)]);
        }
        if self.rules.iter().all(BTreeSet::is_empty) {
            return;
        }
        let permissions = settings.entry("permissions").or_insert_with(|| json!({}));
        if !permissions.is_object() {
            *permissions = json!({});
        }
        if let Value::Object(permissions) = permissions {
            for (kind, rules) in KINDS.iter().zip(&self.rules) {
                append(permissions, kind, rules.iter().map(|rule| json!(rule)));
            }
        }
    }
}

fn append(to: &mut Map<String, Value>, key: &str, values: impl IntoIterator<Item = Value>) {
    let mut values = values.into_iter().peekable();
    if values.peek().is_none() {
        return;
    }
    match to.get_mut(key) {
        Some(Value::Array(known)) => known.extend(values),
        _ => {
            to.insert(key.to_owned(), values.collect());
        }
    }
}

/// `None` where there is no file or nothing in it.
fn read_settings(path: &Path) -> Result<Option<Map<String, Value>>, ()> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(None);
        }
        Err(_) => return Err(()),
    };
    let text = String::from_utf8_lossy(&bytes);
    if text.trim().is_empty() {
        return Ok(None);
    }
    match talia_json::parse_lenient(&text) {
        Ok(Value::Object(settings)) => Ok(Some(settings)),
        _ => Err(()),
    }
}

/// `Bash(git *),mcp__a__b` as `--allowedTools` takes it: a comma or a space
/// ends a rule, but not within its brackets.
fn split_rules(list: &str) -> Vec<&str> {
    let mut depth = 0_u32;
    let ends = |c: char| {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
        depth == 0 && (c == ',' || c.is_whitespace())
    };
    list.split(ends).filter(|rule| !rule.is_empty()).collect()
}

/// The rules that say of the new names what this one said of the old.
pub fn renamed_rules(rule: &str) -> Vec<String> {
    let (name, rest) = rule.split_at(rule.find('(').unwrap_or(rule.len()));
    let name = name.trim();
    let stored = format!("mcp__{}", names::STORED_SERVER);
    let shown = format!("mcp__{}", names::SERVER);
    if name == stored {
        return vec![format!("{shown}{rest}")];
    }
    if !name.contains('*') {
        let is_ours = name
            .strip_prefix(&stored)
            .is_some_and(|tool| tool.starts_with("__"));
        return match is_ours {
            true => vec![format!("{}{rest}", names::shown_call(name))],
            false => Vec::new(),
        };
    }
    // Upstream's `t3_thread_*` and talia's `thread_*` are not the same tools,
    // so each one is named.
    let old = |tool: &str| format!("{stored}__{tool}");
    let new = |tool: &str| format!("{shown}__{tool}");
    if names::tools().all(|(tool, _)| is_like(name, &old(tool))) {
        let covered = names::tools().all(|(_, tool)| is_like(name, &new(tool)));
        return match covered {
            true => Vec::new(),
            false => vec![format!("{shown}__*{rest}")],
        };
    }
    names::tools()
        .filter(|(tool, _)| is_like(name, &old(tool)))
        .map(|(_, tool)| new(tool))
        .filter(|new| !is_like(name, new))
        .map(|new| format!("{new}{rest}"))
        .collect()
}

/// Whether a name is one of those a pattern with `*` stands for.
fn is_like(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = name.strip_prefix(first) else {
        return false;
    };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else {
        return rest.is_empty();
    };
    for part in parts {
        let Some(at) = rest.find(part) else {
            return false;
        };
        rest = &rest[at + part.len()..];
    }
    rest.ends_with(last)
}

/// Whether what a person wrote names talia's tools only as they were.
fn is_old(written: &str) -> bool {
    (written.contains("t3-code") || written.contains("t3_"))
        && !written.contains(&format!("mcp__{}", names::SERVER))
        && names::text(written) != written
}

/// What to write instead of a rule, unless that is a long list.
fn renamed_rule(rule: &str) -> Option<String> {
    match &renamed_rules(rule)[..] {
        [] => Some(names::text(rule).into_owned()).filter(|new| new != rule),
        rules if rules.len() <= 3 => Some(rules.join(", ")),
        _ => None,
    }
}

fn one_or_more(value: Option<&Value>) -> impl Iterator<Item = &Value> {
    let values = match value {
        Some(Value::Array(values)) => values.as_slice(),
        Some(value) => std::slice::from_ref(value),
        None => &[],
    };
    values.iter()
}

/// The files that may define a subagent for this folder.
fn agent_files(instance: &Instance, cwd: Option<&str>) -> Vec<PathBuf> {
    let mut folders = vec![instance.config_dir.join("agents")];
    // Claude looks up to the root of the repository.
    for folder in cwd.into_iter().flat_map(|cwd| Path::new(cwd).ancestors()) {
        folders.push(folder.join(".claude/agents"));
        if folder.join(".git").exists() || folder == instance.places.home {
            break;
        }
    }
    files_below(folders, "md")
}

/// All files with this ending in these folders.
pub fn files_below(folders: Vec<PathBuf>, ending: &str) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut open: Vec<_> = folders.into_iter().map(|folder| (folder, 0)).collect();
    while let Some((folder, depth)) = open.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|end| end == ending) {
                files.push(path);
            } else if depth < AGENT_DEPTH && path.is_dir() {
                open.push((path, depth + 1));
            }
        }
    }
    files
}

/// What may be written before the text of an agent.
const OF_AGENT: (&str, &[&str]) = ("agent", &["tools", "disallowedTools"]);
/// The same of a skill or a command. `allowed-tools` only gives, and talia
/// gives its own tools to every session.
const OF_SKILL: (&str, &[&str]) = ("skill", &["disallowed-tools", "disallowedTools"]);

fn in_frontmatter(file: &Path, (kind, lists): (&str, &[&str]), places: &Places<'_>) -> Vec<Found> {
    let Ok(contents) = std::fs::read_to_string(file) else {
        return Vec::new();
    };
    let Some(Yaml::Hash(fields)) = frontmatter::fields(&contents) else {
        return Vec::new();
    };
    let field = |name: &str| fields.get(&Yaml::String(name.to_owned()));
    let mut found = in_hooks(file, field("hooks").map(as_json).as_ref(), places);
    for name in lists {
        let mut written = Vec::new();
        if let Some(value) = field(name) {
            strings(value, &mut written);
        }
        // One that has both was seen to already.
        let new = format!("mcp__{}", names::SERVER);
        if written.iter().any(|text| text.contains(&new)) {
            continue;
        }
        let rules = written.iter().flat_map(|words| split_rules(words));
        for old in rules.filter(|rule| is_old(rule)) {
            found.push(Found {
                kind: Kind::Agent,
                file: file.to_owned(),
                place: format!("`{name}` of the {kind}"),
                old: old.to_owned(),
                new: renamed_rule(old),
            });
        }
    }
    found
}

fn as_json(value: &Yaml) -> Value {
    match value {
        Yaml::String(text) => json!(text),
        Yaml::Array(values) => values.iter().map(as_json).collect(),
        Yaml::Hash(fields) => {
            let fields = fields.iter();
            let fields = fields.filter_map(|(key, value)| Some((key.as_str()?, as_json(value))));
            Value::Object(fields.map(|(key, value)| (key.to_owned(), value)).collect())
        }
        _ => Value::Null,
    }
}

fn strings(value: &Yaml, into: &mut Vec<String>) {
    match value {
        Yaml::String(text) => into.push(text.clone()),
        Yaml::Array(values) => values.iter().for_each(|value| strings(value, into)),
        _ => {}
    }
}

impl Told {
    /// Leaves out what `memory` says was told before.
    pub fn only_new(&mut self, memory: &Path) {
        if !self.found.is_empty() {
            let known = remembered(memory);
            self.found.retain(|found| !known.contains(&found.key()));
        }
    }

    /// What the person reads about hooks and agent definitions.
    pub fn text(&self) -> Option<String> {
        if self.found.is_empty() {
            return None;
        }
        let mut text = format!(
            "Agents now know talia's tools by other names: the MCP server is `{}`, and the tools no longer begin with `t3_`. Your permission rules in Claude's settings go over by themselves.",
            names::SERVER
        );
        for (kind, says) in [
            (
                Kind::Hook,
                "**These hooks do not go over. One that should stop a call of talia's tools does not stop it now, until you write the new name there:**",
            ),
            (
                Kind::Agent,
                "**These agents and skills do not go over. What they are given or forbidden of talia's tools does not count now, until you write the new name there:**",
            ),
        ] {
            let found = self.found.iter().filter(|found| found.kind == kind);
            for (at, found) in found.enumerate() {
                if at == 0 {
                    text.push_str(&format!("\n\n{says}\n"));
                }
                let (file, place, old) = (found.file.display(), &found.place, &found.old);
                text.push_str(&match &found.new {
                    Some(new) => format!("\n- {file}, {place}: `{old}` is now `{new}`"),
                    None => format!(
                        "\n- {file}, {place}: `{old}` does not match the new names, `mcp__{}__…`",
                        names::SERVER
                    ),
                });
            }
        }
        text.push_str("\n\nTalia does not change your files. Keep the old names beside the new ones if you use T3 Code too. This is said once.");
        Some(text)
    }

    /// Writes down that these were told.
    pub fn remember(&self, memory: &Path) {
        let mut known = remembered(memory);
        known.extend(self.found.iter().map(Found::key));
        if let Err(error) = write(memory, &json!(known)) {
            tracing::warn!(%error, "what was told of old tool names is not written down");
        }
    }
}

fn remembered(memory: &Path) -> BTreeSet<String> {
    let bytes = std::fs::read(memory).unwrap_or_default();
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn write(path: &Path, value: &Value) -> std::io::Result<()> {
    let folder = path.parent().unwrap_or(Path::new("."));
    let file = tempfile::NamedTempFile::new_in(folder)?;
    std::fs::write(file.path(), talia_json::stringify(value))?;
    file.persist(path)?;
    Ok(())
}

/// Whether the agent of this transcript called one of talia's tools by its old
/// name, and may do so again.
pub fn were_called(transcript: &Path) -> std::io::Result<bool> {
    regex!(CALLED, r#""name":\s?"mcp__t3-code__"#);
    has_line(transcript, &CALLED)
}

/// Whether a line of the file has this.
pub fn has_line(file: &Path, wanted: &Regex) -> std::io::Result<bool> {
    let mut lines = BufReader::new(std::fs::File::open(file)?);
    let mut line = Vec::new();
    while lines.read_until(b'\n', &mut line)? > 0 {
        if wanted.is_match(&String::from_utf8_lossy(&line)) {
            return Ok(true);
        }
        line.clear();
    }
    Ok(false)
}

#[cfg(test)]
mod tests;
