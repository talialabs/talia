//! Hooks that wait for talia's tools by their old names, or whose scripts look
//! for them. Claude's and Codex's are written alike.

use std::path::{Path, PathBuf};

use regex::Regex;
use serde_json::Value;
use talia_agent_names as names;

use super::{Found, Kind, is_old};

/// A longer file is no script of a person's.
const SCRIPT_MAX: u64 = 1 << 20;

/// Where the hooks of a file are, for the paths in their commands.
#[derive(Clone, Copy)]
pub struct Places<'a> {
    pub home: &'a Path,
    pub project: Option<&'a Path>,
    pub plugin: Option<&'a Path>,
}

/// What the hooks of `file` have of old names.
pub fn in_hooks(file: &Path, hooks: Option<&Value>, places: &Places<'_>) -> Vec<Found> {
    let mut found = Vec::new();
    let events = hooks.and_then(Value::as_object);
    for (event, groups) in events.into_iter().flatten() {
        for group in groups.as_array().into_iter().flatten() {
            let mut add = |file: &Path, place: String, old: &str, new: Option<String>| {
                found.push(Found {
                    kind: Kind::Hook,
                    file: file.to_owned(),
                    place,
                    old: old.to_owned(),
                    new,
                });
            };
            let place = format!("a {event} hook");
            let matcher = group["matcher"].as_str().unwrap_or_default();
            if let Some(new) = outdated(matcher) {
                add(file, place.clone(), matcher, new);
            }
            for hook in group["hooks"].as_array().into_iter().flatten() {
                for field in ["if", "server"] {
                    let written = hook[field].as_str().unwrap_or_default();
                    if is_old(written) {
                        add(file, place.clone(), written, super::renamed_rule(written));
                    }
                }
                let command = hook["command"].as_str().unwrap_or_default();
                let new = |old: &str| Some(names::text(old).into_owned());
                if let Some(old) = named_in(command) {
                    add(file, format!("the command of {place}"), old, new(old));
                }
                for script in scripts(command, places) {
                    let Some(text) = read_script(&script) else {
                        continue;
                    };
                    if let Some(old) = named_in(&text) {
                        add(&script, format!("the script of {place}"), old, new(old));
                    }
                }
            }
        }
    }
    found
}

/// `Some` for a matcher that waited for a tool by its old name and does not for
/// the new one; within, what does wait for it, where that can be said.
fn outdated(matcher: &str) -> Option<Option<String>> {
    let shown = |(_, shown)| format!("mcp__{}__{shown}", names::SERVER);
    let takes_new = Matcher::of(matcher)
        .is_some_and(|it| names::tools().map(shown).any(|name| it.takes(&name)));
    if !loses(matcher, matcher) && (takes_new || !is_old(matcher)) {
        return None;
    }
    let new = names::text(matcher);
    let covers = new != matcher && !loses(matcher, &new);
    Some(covers.then(|| new.into_owned()))
}

/// Whether a tool that `old` waited for is none that `new` waits for.
fn loses(old: &str, new: &str) -> bool {
    let (Some(old), Some(new)) = (Matcher::of(old), Matcher::of(new)) else {
        return false;
    };
    names::tools().any(|(stored, shown)| {
        // Claude's name of the server, and Codex's.
        let was = [names::STORED_SERVER, "t3_code"]
            .iter()
            .any(|server| old.takes(&format!("mcp__{server}__{stored}")));
        was && !new.takes(&format!("mcp__{}__{shown}", names::SERVER))
    })
}

/// A list of names, or else a pattern that is found anywhere in one.
enum Matcher<'a> {
    Names(Vec<&'a str>),
    Pattern(Regex),
}

impl<'a> Matcher<'a> {
    fn of(written: &'a str) -> Option<Self> {
        let is_plain = |c: char| c.is_ascii_alphanumeric() || "_-|, ".contains(c);
        if written.chars().all(is_plain) {
            let names = written.split(['|', ',']).map(str::trim);
            return Some(Self::Names(names.collect()));
        }
        Regex::new(written).ok().map(Self::Pattern)
    }

    fn takes(&self, name: &str) -> bool {
        match self {
            Self::Names(names) => names.contains(&name),
            Self::Pattern(pattern) => pattern.is_match(name),
        }
    }
}

/// The first of talia's tools that a script names as it was, if it knows none
/// by the new names.
fn named_in(script: &str) -> Option<&str> {
    regex!(
        OLD,
        r"mcp__t3[-_]code(?:__[a-z0-9_]+)?|\bt3_[a-z][a-z0-9_]*\b"
    );
    if script.contains(&format!("mcp__{}", names::SERVER)) {
        return None;
    }
    let mut old = OLD.find_iter(script).map(|found| found.as_str());
    old.find(|name| name.starts_with("mcp__") || names::shown(name) != *name)
}

/// The files that a command names, whatever it does with them.
fn scripts(command: &str, places: &Places<'_>) -> Vec<PathBuf> {
    let mut command = command.to_owned();
    let mut set = |name: &str, folder: Option<&Path>| {
        if let Some(folder) = folder.and_then(Path::to_str) {
            command = command
                .replace(&format!("${{{name}}}"), folder)
                .replace(&format!("${name}"), folder);
        }
    };
    set("CLAUDE_PROJECT_DIR", places.project);
    set("CLAUDE_PLUGIN_ROOT", places.plugin);
    set("PLUGIN_ROOT", places.plugin);
    set("HOME", Some(places.home));
    let ends = |c: char| c.is_whitespace() || "\"'`;|&()<>=".contains(c);
    let words = command.split(ends).filter(|word| !word.is_empty());
    let mut files: Vec<PathBuf> = words
        .map(|word| match word.strip_prefix("~/") {
            Some(rest) => places.home.join(rest),
            None => places.project.unwrap_or(places.home).join(word),
        })
        .filter(|path| path.is_file())
        .collect();
    files.sort();
    files.dedup();
    files
}

/// `None` also for a program.
fn read_script(path: &Path) -> Option<String> {
    let size = std::fs::metadata(path).ok()?.len();
    let bytes = (size <= SCRIPT_MAX).then(|| std::fs::read(path).ok())??;
    String::from_utf8(bytes).ok()
}
