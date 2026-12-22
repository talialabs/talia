//! A project's actions: which of the settings' lists it shows (`resolveProjectScripts`), how a
//! changed list is saved, and the scripts a repository's `t3.json` offers for it.

use serde_json::{Map, Value, json};

use crate::client::Call;
use crate::shell::ProjectAction;

/// The file in a repository that offers actions.
pub const FILE: &str = "t3.json";

fn listed(value: &Value) -> Option<Vec<ProjectAction>> {
    let list = value.as_array()?;
    Some(list.iter().filter_map(ProjectAction::read).collect())
}

/// The project's actions: its own list in the settings, else the one the settings give every
/// project. `own` is what the project itself was saved with, which counts only until the server
/// has moved such lists into the settings.
#[must_use]
pub fn resolve(settings: &Value, project: &str, own: &[ProjectAction]) -> Vec<ProjectAction> {
    let chosen = &settings["projectSettingsOverrides"][project]["defaultProjectScripts"];
    if let Some(chosen) = listed(chosen) {
        return chosen;
    }
    let defaults = || listed(&settings["defaultProjectScripts"]).unwrap_or_default();
    if settings["projectSettingsFolded"] == true {
        return defaults();
    }
    match settings["projectScriptOverrides"].get(project) {
        Some(Value::Null) => defaults(),
        Some(legacy) => listed(legacy).unwrap_or_default(),
        None if own.is_empty() => defaults(),
        None => own.to_vec(),
    }
}

/// Every action the settings have anywhere, so that a new one gets an id of its own.
#[must_use]
pub fn everywhere(settings: &Value) -> Vec<ProjectAction> {
    let overrides = settings["projectSettingsOverrides"].as_object();
    let lists = overrides.into_iter().flat_map(Map::values);
    let lists = lists.map(|entry| &entry["defaultProjectScripts"]);
    let lists = lists.chain([&settings["defaultProjectScripts"]]);
    lists.filter_map(listed).flatten().collect()
}

/// Saves `scripts` as the project's list.
#[must_use]
pub fn save(settings: &Value, project: &str, scripts: &[Value]) -> Call {
    let mut entry = settings["projectSettingsOverrides"][project]
        .as_object()
        .cloned()
        .unwrap_or_default();
    entry.insert("defaultProjectScripts".to_owned(), json!(scripts));
    let patch = json!({"projectSettingsOverrides": {project: entry}});
    Call::change(crate::settings::UPDATE, json!({ "patch": patch }))
}

/// The list with `saved` in the place of the one with its id, or at the end. Only one action runs
/// for a new worktree, and one when a thread settles: the others give that up (`releaseClaimedRoles`).
#[must_use]
pub fn with(actions: &[ProjectAction], saved: &Value) -> Vec<Value> {
    let claims = |role: &str| saved[role] == true;
    let mut found = false;
    let mut list: Vec<Value> = actions
        .iter()
        .map(|action| {
            if action.raw["id"] == saved["id"] {
                found = true;
                return saved.clone();
            }
            let mut other = action.raw.clone();
            for role in ["runOnWorktreeCreate", "runOnSettle"] {
                if claims(role) && other[role] == true {
                    other[role] = false.into();
                }
            }
            other
        })
        .collect();
    if !found {
        list.push(saved.clone());
    }
    list
}

/// The list without the action of this id.
#[must_use]
pub fn without(actions: &[ProjectAction], id: &str) -> Vec<Value> {
    let kept = actions.iter().filter(|action| action.raw["id"] != id);
    kept.map(|action| action.raw.clone()).collect()
}

/// An action as the form leaves it: what it does not show stays.
#[must_use]
pub fn edited(raw: &Value, name: &str, command: &str, setup: bool) -> Value {
    let mut raw = raw.clone();
    raw["name"] = name.into();
    raw["command"] = command.into();
    raw["runOnWorktreeCreate"] = setup.into();
    // Only a setup script is waited for.
    if !setup && let Some(fields) = raw.as_object_mut() {
        fields.remove("async");
    }
    raw
}

/// A script of the repository's `t3.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offered {
    pub name: String,
    pub command: String,
    pub icon: String,
    pub setup: bool,
    /// The agent waits for it.
    pub wait: bool,
    pub on_settle: bool,
    pub stop_on_settle: bool,
    pub preview_url: Option<String>,
    pub open_preview: bool,
}

/// The scripts of a `t3.json`; none when the file cannot be read as one.
#[must_use]
pub fn offered(contents: &str) -> Vec<Offered> {
    read_file(contents).unwrap_or_default()
}

fn read_file(contents: &str) -> Option<Vec<Offered>> {
    let file: Value = serde_json::from_str(&strict(contents)).ok()?;
    let file = file.as_object()?;
    let Some(scripts) = file.get("scripts") else {
        return Some(Vec::new());
    };
    let scripts = scripts.as_array().filter(|scripts| scripts.len() <= 50)?;
    scripts.iter().map(script).collect()
}

fn script(value: &Value) -> Option<Offered> {
    let value = value.as_object()?;
    let text = |key: &str| {
        let text = value.get(key)?.as_str()?.trim();
        (!text.is_empty()).then(|| text.to_owned())
    };
    let flag = |key: &str| match value.get(key) {
        None => Some(None),
        Some(flag) => flag.as_bool().map(Some),
    };
    let icon = match value.get("icon") {
        None => "play",
        Some(icon) => {
            let icons = ["play", "test", "lint", "configure", "build", "debug"];
            icons.into_iter().find(|one| icon == one)?
        }
    };
    let preview_url = match value.get("previewUrl") {
        None => None,
        Some(_) => Some(text("previewUrl")?),
    };
    let setup = flag("runOnWorktreeCreate")?.unwrap_or(false);
    let open = flag("autoOpenPreview")?.unwrap_or(false);
    Some(Offered {
        name: text("name")?,
        command: text("command")?,
        icon: icon.to_owned(),
        setup,
        wait: flag("async")? == Some(false) && setup,
        on_settle: flag("runOnSettle")?.unwrap_or(false),
        stop_on_settle: flag("stopOnSettle")?.unwrap_or(false),
        open_preview: open && preview_url.is_some(),
        preview_url,
    })
}

/// JSON with comments and trailing commas, as plain JSON (`fromLenientJson`).
fn strict(text: &str) -> String {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let bare = outside_strings(text, |rest| {
        if let Some(line) = rest.strip_prefix("//") {
            let length = line.find(['\n', '\r']).unwrap_or(line.len());
            return Some((" ", 2 + length));
        }
        let block = rest.strip_prefix("/*")?;
        Some((" ", block.find("*/")? + 4))
    });
    outside_strings(&bare, |rest| {
        // A comma right after an opener trails nothing: the parser is to refuse it.
        if let Some(after) = rest.strip_prefix(['[', '{']) {
            let spaces = after.len() - after.trim_start().len();
            let comma = after[spaces..].starts_with(',');
            return comma.then(|| (&rest[..spaces + 2], spaces + 2));
        }
        let after = rest.strip_prefix(',')?;
        let spaces = after.len() - after.trim_start().len();
        after[spaces..]
            .starts_with([']', '}'])
            .then(|| ("", 1 + spaces))
    })
}

/// `text` with what `change` answers for a place outside its strings: what to write, and how many
/// bytes of the text that stands for.
fn outside_strings(text: &str, change: impl Fn(&str) -> Option<(&str, usize)>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(sign) = text[at..].chars().next() {
        if sign == '"'
            && let Some(length) = string_length(&text[at..])
        {
            out.push_str(&text[at..at + length]);
            at += length;
            continue;
        }
        if let Some((write, length)) = change(&text[at..]) {
            out.push_str(write);
            at += length;
        } else {
            out.push(sign);
            at += sign.len_utf8();
        }
    }
    out
}

/// The bytes of the string that `text` starts with, quotes and all; none when it does not end.
fn string_length(text: &str) -> Option<usize> {
    let mut signs = text.char_indices().skip(1);
    while let Some((at, sign)) = signs.next() {
        match sign {
            '"' => return Some(at + 1),
            '\\' => {
                signs.next()?;
            }
            _ => {}
        }
    }
    None
}

/// Those of the file that no action has the command or the name of.
#[must_use]
pub fn importable<'a>(file: &'a [Offered], actions: &[ProjectAction]) -> Vec<&'a Offered> {
    let new = file.iter().filter(|offered| {
        !actions.iter().any(|action| {
            action.command == offered.command
                || action.name.to_lowercase() == offered.name.to_lowercase()
        })
    });
    new.collect()
}

impl Offered {
    /// The action it becomes (`buildProjectScript`), with an id none of `others` has.
    #[must_use]
    pub fn action(&self, others: &[ProjectAction]) -> Value {
        let mut raw = ProjectAction::new(&self.name, &self.command, others).raw;
        raw["icon"] = self.icon.clone().into();
        raw["runOnWorktreeCreate"] = self.setup.into();
        if self.wait {
            raw["async"] = false.into();
        }
        if self.on_settle {
            raw["runOnSettle"] = true.into();
        }
        if self.stop_on_settle {
            raw["stopOnSettle"] = true.into();
        }
        if let Some(url) = &self.preview_url {
            raw["previewUrl"] = url.clone().into();
            raw["autoOpenPreview"] = self.open_preview.into();
        }
        raw
    }
}

#[cfg(test)]
mod tests;
