//! A project's actions: which of the settings' lists it shows (`resolveProjectScripts`), how a
//! changed list is saved, and the scripts a repository's `t3.json` offers for it.

pub mod address;

use serde_json::{Map, Value, json};

use crate::client::Call;
use crate::shell::ProjectAction;

/// The file in a repository that offers actions.
pub const FILE: &str = "t3.json";

/// The icons an action can have, with what the form calls them (`SCRIPT_ICONS`). The first is the
/// one of a new action.
pub const ICONS: [(&str, &str); 6] = [
    ("play", "Play"),
    ("test", "Test"),
    ("lint", "Lint"),
    ("configure", "Configure"),
    ("build", "Build"),
    ("debug", "Debug"),
];

fn entries(value: &Value) -> Option<Vec<Value>> {
    value.as_array().cloned()
}

/// The project's list as it is saved, entries and all, also those that cannot be read here: a
/// changed list is made from this one. It is the project's own list in the settings, else the one
/// the settings give every project. `own` is what the project itself was saved with, which counts
/// only until the server has moved such lists into the settings.
#[must_use]
pub fn written(settings: &Value, project: &str, own: &[Value]) -> Vec<Value> {
    let chosen = &settings["projectSettingsOverrides"][project]["defaultProjectScripts"];
    if let Some(chosen) = entries(chosen) {
        return chosen;
    }
    let defaults = || entries(&settings["defaultProjectScripts"]).unwrap_or_default();
    if settings["projectSettingsFolded"] == true {
        return defaults();
    }
    match settings["projectScriptOverrides"].get(project) {
        Some(Value::Null) => defaults(),
        Some(legacy) => entries(legacy).unwrap_or_default(),
        None if own.is_empty() => defaults(),
        None => own.to_vec(),
    }
}

/// The project's actions: those of its saved list that can be read.
#[must_use]
pub fn resolve(settings: &Value, project: &str, own: &[Value]) -> Vec<ProjectAction> {
    let written = written(settings, project, own);
    written.iter().filter_map(ProjectAction::read).collect()
}

/// Every entry of every list the settings have, so that a new action gets an id of its own.
#[must_use]
pub fn everywhere(settings: &Value) -> Vec<Value> {
    let overrides = settings["projectSettingsOverrides"].as_object();
    let lists = overrides.into_iter().flat_map(Map::values);
    let lists = lists.map(|entry| &entry["defaultProjectScripts"]);
    let lists = lists.chain([&settings["defaultProjectScripts"]]);
    lists.filter_map(entries).flatten().collect()
}

impl ProjectAction {
    #[must_use]
    pub fn id(&self) -> &str {
        self.raw["id"].as_str().unwrap_or_default()
    }

    fn flag(&self, name: &str) -> bool {
        self.raw[name] == true
    }

    /// Which of [`ICONS`] it has.
    #[must_use]
    pub fn icon(&self) -> &str {
        self.raw["icon"].as_str().unwrap_or(ICONS[0].0)
    }

    /// The address it serves at, as it is saved.
    #[must_use]
    pub fn preview_url(&self) -> Option<&str> {
        let url = self.raw["previewUrl"].as_str()?;
        (!url.trim().is_empty()).then_some(url)
    }

    /// The address that is opened when it is run.
    #[must_use]
    pub fn opens(&self) -> Option<&str> {
        self.preview_url().filter(|_| self.flag("autoOpenPreview"))
    }

    /// When it runs by itself, as its name is marked with it.
    #[must_use]
    pub fn mark(&self) -> Option<&'static str> {
        mark(self.flag("runOnWorktreeCreate"), self.flag("runOnSettle"))
    }

    /// Its name with when it runs by itself (`projectScriptMenuLabel`).
    #[must_use]
    pub fn label(&self) -> String {
        labelled(&self.name, self.mark())
    }
}

fn mark(setup: bool, on_settle: bool) -> Option<&'static str> {
    match (setup, on_settle) {
        (true, true) => Some("(setup, on settle)"),
        (true, false) => Some("(setup)"),
        (false, true) => Some("(on settle)"),
        (false, false) => None,
    }
}

fn labelled(name: &str, mark: Option<&str>) -> String {
    match mark {
        Some(mark) => format!("{name} {mark}"),
        None => name.to_owned(),
    }
}

/// A sign that is not drawn, or that changes the order in which others are.
fn hidden(sign: char) -> bool {
    matches!(sign,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
        | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{feff}' | '\u{ffa0}'
        | '\u{fff9}'..='\u{fffb}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e007f}')
}

/// `words` as they are shown before a press: what cannot be seen, or would show a command as
/// another one, is written as its number.
#[must_use]
pub fn visible(words: &str) -> String {
    let mut shown = String::with_capacity(words.len());
    for sign in words.chars() {
        if hidden(sign) {
            shown.extend(sign.escape_unicode());
        } else {
            shown.push(sign);
        }
    }
    shown
}

/// The one that stands for the list, to be run at one press: the one run last, else the first that
/// does not run by itself, else the setup one; none where all run when a thread settles.
#[must_use]
pub fn primary(actions: &[ProjectAction], last: Option<&str>) -> Option<usize> {
    let ran = last.and_then(|last| actions.iter().position(|action| action.id() == last));
    ran.or_else(|| {
        actions
            .iter()
            .position(|action| !action.flag("runOnWorktreeCreate") && !action.flag("runOnSettle"))
    })
    .or_else(|| {
        actions
            .iter()
            .position(|action| !action.flag("runOnSettle"))
    })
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
pub fn with(written: &[Value], saved: &Value) -> Vec<Value> {
    let claims = |role: &str| saved[role] == true;
    let mut found = false;
    let mut list: Vec<Value> = written
        .iter()
        .map(|entry| {
            if entry["id"] == saved["id"] {
                found = true;
                return saved.clone();
            }
            let mut other = entry.clone();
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
pub fn without(written: &[Value], id: &str) -> Vec<Value> {
    let kept = written.iter().filter(|entry| entry["id"] != id);
    kept.cloned().collect()
}

/// What the form of an action says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Draft {
    pub name: String,
    pub command: String,
    pub setup: bool,
    /// The agent waits for the setup.
    pub wait: bool,
    pub on_settle: bool,
    pub stop_on_settle: bool,
    /// One of [`ICONS`]; empty leaves the action's as it is.
    pub icon: String,
    /// The address it serves at; empty for none.
    pub preview_url: String,
    /// That address is opened when the action is run.
    pub open_preview: bool,
}

impl Draft {
    /// What the form of this action starts with.
    #[must_use]
    pub fn of(action: &ProjectAction) -> Self {
        let setup = action.flag("runOnWorktreeCreate");
        Self {
            name: action.name.clone(),
            command: action.command.clone(),
            setup,
            wait: setup && action.raw["async"] == false,
            on_settle: action.flag("runOnSettle"),
            stop_on_settle: action.flag("stopOnSettle"),
            icon: action.icon().to_owned(),
            preview_url: action.preview_url().unwrap_or_default().to_owned(),
            open_preview: action.opens().is_some(),
        }
    }

    /// The action `raw` with what the form says (`buildProjectScript`). What the form does not show
    /// stays.
    #[must_use]
    pub fn over(&self, raw: &Value) -> Value {
        let mut raw = raw.clone();
        let Some(fields) = raw.as_object_mut() else {
            return raw;
        };
        fields.insert("name".to_owned(), self.name.as_str().into());
        fields.insert("command".to_owned(), self.command.as_str().into());
        fields.insert("runOnWorktreeCreate".to_owned(), self.setup.into());
        if !self.icon.is_empty() {
            fields.insert("icon".to_owned(), self.icon.as_str().into());
        }
        let url = self.preview_url.trim();
        if url.is_empty() {
            fields.remove("previewUrl");
            fields.remove("autoOpenPreview");
        } else {
            fields.insert("previewUrl".to_owned(), url.into());
            fields.insert("autoOpenPreview".to_owned(), self.open_preview.into());
        }
        for (key, value, set) in [
            ("async", false, self.setup && self.wait),
            ("runOnSettle", true, self.on_settle),
            ("stopOnSettle", true, self.stop_on_settle),
        ] {
            if set {
                fields.insert(key.to_owned(), value.into());
            } else {
                fields.remove(key);
            }
        }
        raw
    }
}

/// A script of the repository's `t3.json`.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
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

/// A `t3.json` that cannot be read as one, so that all it declares is ignored.
#[must_use]
pub fn invalid(contents: &str) -> bool {
    read_file(contents).is_none()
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
            let mut icons = ICONS.iter().map(|(icon, _)| *icon);
            icons.find(|one| icon == one)?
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
    /// The address that would be opened when it is run.
    #[must_use]
    pub fn opens(&self) -> Option<&str> {
        let url = self.preview_url.as_deref();
        url.filter(|_| self.open_preview)
    }

    /// When it would run by itself.
    #[must_use]
    pub fn mark(&self) -> Option<&'static str> {
        mark(self.setup, self.on_settle)
    }

    /// The action it becomes (`buildProjectScript`), with an id none of the entries `others` has.
    #[must_use]
    pub fn action(&self, others: &[Value]) -> Value {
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
