//! The general, chat, thread and diff settings, for whom they hold, and finding one: what there is,
//! what a change sends, and what this app keeps for itself.
//!
//! # For every builder of a settings page: being found
//!
//! The search of the settings page knows every setting of the web app (`preferences/items.json`,
//! recorded from its `settingsSearch.ts`: id, title, page, words). It finds those whose id stands
//! in [`BUILT`]. So, for each row you build:
//!
//! 1. one line in [`BUILT`], under the comment of your page: the web app's id of the setting
//!    (`setting("diff-layout")` in its panels);
//! 2. the row you draw goes through `preferences_view::marked(look, main, "diff-layout", row)`,
//!    which gives it the key a search result jumps to and marks it.
//!
//! A row that is a switch, a select, a number or a text over one key of the settings needs no code
//! of its own: it is one entry in [`TABLE`] (and its line in [`BUILT`]).

use std::io;
use std::sync::OnceLock;

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::settings;
use crate::store::Store;

/// The ids of the settings this app can find. Each page has its own block.
pub const BUILT: &[&str] = &[
    // Appearance
    "color-scheme",
    // Threads
    "default-model",
    "fallback-model",
    "default-permissions",
    "new-threads",
    // Chat
    "send-shortcut",
    "skills-in-slash-menu",
    "follow-up-behavior",
    "side-thread-open-target",
    // Diffs
    "diff-layout",
    "hide-whitespace-changes",
    "default-diff-file-state",
    "diff-color-scheme",
    // Secrets
    "secret-providers",
    "secret-providers-add",
];

/// A setting as the search knows it.
#[derive(Debug, Deserialize)]
pub struct Item {
    pub id: String,
    pub title: String,
    /// The web app's page: `general`, `chat`, …
    pub page: String,
    pub terms: Vec<String>,
    /// Found after all others.
    #[serde(default)]
    pub secondary: bool,
    /// Only the desktop app of a Mac, or of Windows, has it.
    #[serde(default)]
    pub mac: bool,
    #[serde(default)]
    pub windows: bool,
}

#[derive(Debug, Deserialize)]
struct Labels {
    section: String,
    nav: String,
}

#[derive(Debug, Default, Deserialize)]
struct Items {
    pages: std::collections::HashMap<String, Labels>,
    items: Vec<Item>,
}

fn items() -> &'static Items {
    static ITEMS: OnceLock<Items> = OnceLock::new();
    // The file is made from the web app's own code, and a test reads it.
    ITEMS.get_or_init(|| {
        serde_json::from_str(include_str!("preferences/items.json")).unwrap_or_default()
    })
}

#[must_use]
pub fn item(id: &str) -> Option<&'static Item> {
    items().items.iter().find(|item| item.id == id)
}

/// The words of a page, as its heading says them.
#[must_use]
pub fn page_name(page: &str) -> &'static str {
    items()
        .pages
        .get(page)
        .map_or("", |labels| labels.section.as_str())
}

/// Lower case, one space between words (the web app's `normalizeSearchText`; accents stay, which no
/// title of a setting has).
fn normalized(words: &str) -> String {
    words
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn title_rank(title: &str, query: &str) -> u8 {
    if title == query {
        5
    } else if title.starts_with(query) {
        4
    } else if title.contains(query) {
        3
    } else if query.split(' ').all(|word| title.contains(word)) {
        2
    } else {
        0
    }
}

/// The web app's `searchSettings` over `among`, in its order.
fn rank<'a>(query: &str, among: impl Iterator<Item = &'a Item>) -> Vec<&'a Item> {
    let query = normalized(query);
    if query.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(u8, &Item)> = among
        .filter_map(|item| {
            let title = normalized(&item.title);
            let labels = items().pages.get(&item.page);
            let fields: Vec<String> = std::iter::once(title.clone())
                .chain(
                    labels
                        .into_iter()
                        .flat_map(|one| [normalized(&one.section), normalized(&one.nav)]),
                )
                .chain(item.terms.iter().map(|term| normalized(term)))
                .collect();
            let has = |words: &str| fields.iter().any(|field| field.contains(words));
            if !query.split(' ').all(has) {
                return None;
            }
            let rank = title_rank(&title, &query).max(u8::from(has(&query)));
            Some((rank, item))
        })
        .collect();
    // Stable: what ranks alike stays in the list's order.
    found.sort_by(|(a, one), (b, other)| one.secondary.cmp(&other.secondary).then(b.cmp(a)));
    found.into_iter().map(|(_, item)| item).collect()
}

/// The settings this app has that fit `query`, the best first.
#[must_use]
pub fn search(query: &str) -> Vec<&'static Item> {
    let built = items()
        .items
        .iter()
        .filter(|item| BUILT.contains(&item.id.as_str()))
        .filter(|item| {
            (!item.mac || cfg!(target_os = "macos"))
                && (!item.windows || cfg!(target_os = "windows"))
        });
    rank(query, built)
}

/// Where a setting's value is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    /// By the server, so it holds in the web app too.
    Server,
    /// On this device, as the web app keeps it in the browser.
    Device,
}

/// A value of a setting, as it can stand in the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Val {
    Null,
    Bool(bool),
    Number(i64),
    Text(&'static str),
}

impl Val {
    #[must_use]
    pub fn json(self) -> Value {
        match self {
            Self::Null => Value::Null,
            Self::Bool(value) => value.into(),
            Self::Number(value) => value.into(),
            Self::Text(value) => value.into(),
        }
    }
}

/// One entry of a select.
#[derive(Debug)]
pub struct Choice {
    pub value: Val,
    /// What the closed select says.
    pub label: &'static str,
}

#[derive(Debug)]
pub enum Control {
    Switch,
    Select(&'static [Choice]),
    /// A whole number.
    Number {
        min: i64,
        max: i64,
    },
    /// A line of text.
    Text {
        placeholder: &'static str,
    },
}

/// A setting that draws itself.
#[derive(Debug)]
pub struct Setting {
    /// The search's id, which gives the title; also the row's key.
    pub id: &'static str,
    /// The web app's page.
    pub page: &'static str,
    /// The heading over the card it stands in.
    pub section: &'static str,
    pub key: &'static str,
    pub held: Held,
    pub about: &'static str,
    /// The control's name, and the name of the arrow that takes the setting back.
    pub label: &'static str,
    pub reset: &'static str,
    pub control: Control,
    pub default: Val,
}

macro_rules! choices {
    ($($value:expr => $label:literal),+ $(,)?) => {
        &[$(Choice { value: $value, label: $label }),+]
    };
}

/// The settings that draw themselves, in the order of their pages.
pub const TABLE: &[Setting] = &[
    Setting {
        id: "send-shortcut",
        page: "chat",
        section: "Composer",
        key: "sendShortcut",
        held: Held::Device,
        about: "Choose when Enter sends a prompt or inserts a new line",
        label: "Send shortcut",
        reset: "Reset send shortcut to default",
        control: Control::Select(if cfg!(target_os = "macos") {
            choices![
                Val::Text("enter") => "Enter",
                Val::Text("mod-enter-multiline") => "⌘ + Enter for multiline prompts",
                Val::Text("mod-enter") => "⌘ + Enter always",
            ]
        } else {
            choices![
                Val::Text("enter") => "Enter",
                Val::Text("mod-enter-multiline") => "Ctrl + Enter for multiline prompts",
                Val::Text("mod-enter") => "Ctrl + Enter always",
            ]
        }),
        default: Val::Text("enter"),
    },
    Setting {
        id: "skills-in-slash-menu",
        page: "chat",
        section: "Composer",
        key: "showSkillsInSlashMenu",
        held: Held::Device,
        about: "Include skills in the / command menu.",
        label: "Show skills in slash menu",
        reset: "Reset skills in slash menu to default",
        control: Control::Switch,
        default: Val::Bool(true),
    },
    Setting {
        id: "follow-up-behavior",
        page: "chat",
        section: "Follow-ups",
        key: "followUpBehavior",
        held: Held::Device,
        // Said with the keys of the send shortcut: `about`.
        about: "",
        label: "Follow-up behavior",
        reset: "Reset follow-up behavior to default",
        control: Control::Select(choices![
            Val::Text("queue") => "Queue",
            Val::Text("steer") => "Steer",
        ]),
        default: Val::Text("steer"),
    },
    Setting {
        id: "side-thread-open-target",
        page: "chat",
        section: "Subagents and side chats",
        key: "sideThreadOpenTarget",
        held: Held::Device,
        // Said for what is chosen: `about`.
        about: "",
        label: "Open subagents and side chats in",
        reset: "Reset where subagents and side chats open to default",
        control: Control::Select(choices![
            Val::Text("panel") => "Side panel",
            Val::Text("main") => "Main view",
        ]),
        default: Val::Text("panel"),
    },
    Setting {
        id: "diff-layout",
        page: "diffs",
        section: "Diffs",
        key: "diffLayout",
        held: Held::Device,
        about: "Show diffs stacked or side by side.",
        label: "Diff layout",
        reset: "Reset diff layout to default",
        control: Control::Select(choices![
            Val::Text("stacked") => "Stacked",
            Val::Text("split") => "Split",
        ]),
        default: Val::Text("stacked"),
    },
    Setting {
        id: "hide-whitespace-changes",
        page: "diffs",
        section: "Diffs",
        key: "diffIgnoreWhitespace",
        held: Held::Device,
        about: "Set whether the diff panel ignores whitespace-only edits by default.",
        label: "Hide whitespace changes by default",
        reset: "Reset diff whitespace changes to default",
        control: Control::Switch,
        default: Val::Bool(true),
    },
    Setting {
        id: "default-diff-file-state",
        page: "diffs",
        section: "Diffs",
        key: "diffFilesCollapsed",
        held: Held::Device,
        about: "Start diff files expanded or collapsed.",
        label: "Default diff file state",
        reset: "Reset default diff file state to default",
        control: Control::Select(choices![
            Val::Bool(false) => "Expanded",
            Val::Bool(true) => "Collapsed",
        ]),
        default: Val::Bool(true),
    },
    Setting {
        id: "diff-color-scheme",
        page: "diffs",
        section: "Diffs",
        key: "diffColorScheme",
        held: Held::Device,
        about: "Choose colors for additions and deletions, including change counts.",
        label: "Diff colors",
        reset: "Reset diff colors to default",
        control: Control::Select(choices![
            Val::Text("red-green") => "Red & green",
            Val::Text("blue-orange") => "Blue & orange",
        ]),
        default: Val::Text("red-green"),
    },
];

#[must_use]
pub fn setting(key: &str) -> Option<&'static Setting> {
    TABLE.iter().find(|setting| setting.key == key)
}

/// What this app keeps for itself of the web app's client settings, by their keys. Only what was
/// changed stands in it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Device(Map<String, Value>);

impl Device {
    /// The value in force: what was chosen, else the default of the table.
    #[must_use]
    pub fn value(&self, key: &str) -> Value {
        self.0
            .get(key)
            .cloned()
            .or_else(|| setting(key).map(|one| one.default.json()))
            .unwrap_or_default()
    }

    #[must_use]
    pub fn is(&self, key: &str, value: Val) -> bool {
        self.value(key) == value.json()
    }

    #[must_use]
    pub fn on(&self, key: &str) -> bool {
        self.value(key) == json!(true)
    }

    /// Keeps `value`, or forgets the key when it is what it would be anyway.
    pub fn set(&mut self, key: &str, value: Value) {
        if setting(key).is_some_and(|one| one.default.json() == value) || value.is_null() {
            self.0.remove(key);
        } else {
            self.0.insert(key.to_owned(), value);
        }
    }
}

const DEVICE: &str = "preferences.json";

impl Store {
    /// What was chosen on this device; nothing when the file cannot be read.
    #[must_use]
    pub fn device(&self) -> Device {
        let kept = std::fs::read_to_string(self.folder().join(DEVICE));
        let kept = kept
            .ok()
            .and_then(|text| serde_json::from_str::<Map<String, Value>>(&text).ok());
        Device(kept.unwrap_or_default())
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn keep_device(&self, device: &Device) -> io::Result<()> {
        std::fs::create_dir_all(self.folder())?;
        let new = self.folder().join("preferences.json.new");
        std::fs::write(&new, Value::Object(device.0.clone()).to_string())?;
        std::fs::rename(new, self.folder().join(DEVICE))
    }
}

/// The value in force of a setting: the server's, or this device's.
#[must_use]
pub fn value(setting: &Setting, server: &Value, device: &Device) -> Value {
    match setting.held {
        Held::Server => server
            .get(setting.key)
            .cloned()
            .unwrap_or_else(|| setting.default.json()),
        Held::Device => device.value(setting.key),
    }
}

#[must_use]
pub fn is_default(setting: &Setting, value: &Value) -> bool {
    *value == setting.default.json()
}

/// What the line under a title says. Most say one thing.
#[must_use]
pub fn about(setting: &Setting, device: &Device) -> String {
    let key = if cfg!(target_os = "macos") {
        "⌘"
    } else {
        "Ctrl"
    };
    // Without the web app's words for the middle button and linked environments, which do nothing
    // here.
    if setting.key == "sideThreadOpenTarget" {
        let other = if device.is(setting.key, Val::Text("main")) {
            "side panel"
        } else {
            "main view"
        };
        return format!(
            "Where a click opens a subagent or a side chat. {key}-click opens it in the {other} \
             instead."
        );
    }
    if setting.key != "followUpBehavior" {
        return setting.about.to_owned();
    }
    let opposite = match device.value("sendShortcut").as_str() {
        Some("mod-enter-multiline") => format!(
            "Press {key} + Enter for single-line prompts or {key} + Shift + Enter for multiline \
             prompts to do the opposite for one message."
        ),
        Some("mod-enter") => {
            format!("Press {key} + Shift + Enter to do the opposite for one message.")
        }
        _ => format!("Press {key} + Enter to do the opposite for one message."),
    };
    format!("Queue follow-ups while the agent runs or steer the current run. {opposite}")
}

/// The payload that changes a setting of the server.
#[must_use]
pub fn patch(setting: &Setting, value: Value) -> Value {
    settings::patch(setting.key, value)
}

/// What Return does in the message field (`composerRequiresModifier` and
/// `resolveComposerDispatchMode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Return {
    /// A new line in the message.
    Line,
    /// Sends; `queue` has the message wait for the running turn to end.
    Send { queue: bool },
}

/// `command`: Ctrl, or ⌘ on a Mac, is held.
#[must_use]
pub fn on_return(
    device: &Device,
    text: &str,
    command: bool,
    shift: bool,
    running: bool,
    approval: bool,
) -> Return {
    let shortcut = device.value("sendShortcut");
    let needs = match shortcut.as_str() {
        Some("mod-enter") => true,
        Some("mod-enter-multiline") => text.contains(['\n', '\r']),
        _ => false,
    };
    // Shift alone is a new line; with the key that sends it is the other way of sending.
    if (shift && !command) || (needs && !command) {
        return Return::Line;
    }
    let other = if needs { shift } else { command };
    Return::Send {
        queue: queues(device, running, approval, other),
    }
}

/// Whether a message sent now waits for the running turn. `other`: the opposite of the setting was
/// asked for. While an approval waits a message steers.
#[must_use]
pub fn queues(device: &Device, running: bool, approval: bool, other: bool) -> bool {
    let queue = !approval && device.is("followUpBehavior", Val::Text("queue"));
    running && (queue != other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_built_setting_is_one_the_web_app_knows() {
        for id in BUILT {
            assert!(item(id).is_some(), "{id}");
        }
        for one in TABLE {
            assert!(BUILT.contains(&one.id), "{}", one.id);
            assert_eq!(item(one.id).map(|item| &*item.page), Some(one.page));
        }
    }

    /// The expected ids come from the web app's own `searchSettings`.
    #[test]
    fn finds_what_the_web_app_finds_in_its_order() {
        #[derive(Deserialize)]
        struct Case {
            query: String,
            ids: Vec<String>,
        }
        let cases: Vec<Case> =
            serde_json::from_str(include_str!("../tests/upstream/expected/preferences.json"))
                .unwrap();
        assert!(cases.len() > 30);
        for case in cases {
            // As on Linux, where they were recorded.
            let all = items()
                .items
                .iter()
                .filter(|item| !item.mac && !item.windows);
            let found: Vec<&str> = rank(&case.query, all)
                .iter()
                .map(|item| &*item.id)
                .collect();
            assert_eq!(found, case.ids, "{:?}", case.query);
        }
    }

    #[test]
    fn only_built_settings_are_found() {
        let found: Vec<&str> = search("diff").iter().map(|item| &*item.id).collect();
        assert!(found.contains(&"diff-layout"));
        assert!(found.iter().all(|id| BUILT.contains(id)));
        assert!(search("").is_empty());
    }

    #[test]
    fn a_device_keeps_only_what_was_changed() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        let mut device = store.device();
        assert!(device.on("diffIgnoreWhitespace"));
        device.set("diffIgnoreWhitespace", json!(false));
        store.keep_device(&device).unwrap();
        assert!(!store.device().on("diffIgnoreWhitespace"));
        device.set("diffIgnoreWhitespace", json!(true));
        assert_eq!(device, Device::default());
    }

    fn device(pairs: &[(&str, &str)]) -> Device {
        let mut device = Device::default();
        for (key, value) in pairs {
            device.set(key, json!(value));
        }
        device
    }

    #[test]
    fn return_sends_queues_or_breaks_the_line() {
        let plain = Device::default();
        let send = |queue| Return::Send { queue };
        assert_eq!(
            on_return(&plain, "a", false, false, true, false),
            send(false)
        );
        assert_eq!(on_return(&plain, "a", true, false, true, false), send(true));
        assert_eq!(
            on_return(&plain, "a", false, true, true, false),
            Return::Line
        );
        // Nothing runs: nothing to wait for.
        assert_eq!(
            on_return(&plain, "a", true, false, false, false),
            send(false)
        );

        let queue = device(&[("followUpBehavior", "queue")]);
        assert_eq!(
            on_return(&queue, "a", false, false, true, false),
            send(true)
        );
        assert_eq!(
            on_return(&queue, "a", true, false, true, false),
            send(false)
        );
        // While an approval waits a message goes into the turn.
        assert_eq!(
            on_return(&queue, "a", false, false, true, true),
            send(false)
        );

        let always = device(&[("sendShortcut", "mod-enter")]);
        assert_eq!(
            on_return(&always, "a", false, false, true, false),
            Return::Line
        );
        assert_eq!(
            on_return(&always, "a", true, false, true, false),
            send(false)
        );
        assert_eq!(on_return(&always, "a", true, true, true, false), send(true));

        let multi = device(&[("sendShortcut", "mod-enter-multiline")]);
        assert_eq!(
            on_return(&multi, "a", false, false, true, false),
            send(false)
        );
        assert_eq!(
            on_return(&multi, "a\nb", false, false, true, false),
            Return::Line
        );
        assert_eq!(
            on_return(&multi, "a\nb", true, false, true, false),
            send(false)
        );
    }

    #[test]
    fn a_follow_up_is_said_with_the_keys_that_send() {
        let one = setting("followUpBehavior").unwrap();
        assert!(about(one, &Device::default()).contains("Enter to do the opposite"));
        let always = device(&[("sendShortcut", "mod-enter")]);
        assert!(about(one, &always).contains("Shift + Enter to do"));
    }
}
