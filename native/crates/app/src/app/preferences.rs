//! The general, chat, thread and diff settings, for whom they hold, and finding one: the state, and
//! what changes it.

use rune::{TextEdit, Tx};
use serde_json::Value;
use talia_native_client::Store;
use talia_native_client::preferences::{self, Device, Held, Return, Setting};

use super::settings::Page;
use super::{App, Main};

#[derive(Default)]
pub struct State {
    /// Where what this device chose is kept; none in scenes.
    store: Option<Store>,
    device: Device,
    /// What the settings' search field holds.
    pub search: TextEdit,
    /// The result the arrows stand on.
    active: usize,
    /// The setting a search has led to.
    marked: Option<&'static str>,
}

/// The page of this app that holds a page of the web app.
#[must_use]
pub fn page_of(web: &str) -> Option<Page> {
    Some(match web {
        "general" => Page::General,
        "appearance" => Page::Appearance,
        "chat" => Page::Chat,
        "diffs" => Page::Diffs,
        "keybindings" => Page::Keybindings,
        "voice" => Page::Voice,
        "providers" => Page::Providers,
        "tools" => Page::Tools,
        "threads" => Page::Threads,
        "scheduled-tasks" => Page::Scheduled,
        "projects" => Page::Projects,
        "source-control" => Page::SourceControl,
        "worktrees" => Page::Worktrees,
        "access" => Page::Access,
        "secrets" => Page::Secrets,
        "maintenance" => Page::Maintenance,
        "diagnostics" => Page::Diagnostics,
        "about" => Page::About,
        "archived" => Page::Archived,
        _ => return None,
    })
}

impl App {
    /// A setting was chosen. What this device keeps may change how the app looks.
    pub fn set_setting(&mut self, setting: &'static Setting, value: Value) {
        if let Some(main) = self.main_mut() {
            main.change_setting(setting, value);
        }
        if setting.held == Held::Device
            && let Some(main) = self.main()
        {
            let device = main.device().clone();
            self.restyle(&device);
        }
    }
}

impl Main {
    /// Reads what this device chose, at the start.
    pub fn load_preferences(&mut self, store: Store) {
        self.preferences.device = store.device();
        self.preferences.store = Some(store);
        self.apply_preferences();
    }

    #[must_use]
    pub fn device(&self) -> &Device {
        &self.preferences.device
    }

    /// The value in force of a setting.
    #[must_use]
    pub fn setting_value(&self, setting: &Setting) -> Value {
        preferences::value(setting, self.server_config().settings(), self.device())
    }

    pub fn change_setting(&mut self, setting: &'static Setting, value: Value) {
        match setting.held {
            Held::Server => self.change_settings(preferences::patch(setting, value)),
            Held::Device => self.keep_preference(setting.key, value),
        }
    }

    /// A choice of this device as the file has it now; none where nothing is kept.
    pub(crate) fn kept_choice(&self, key: &str) -> Option<Value> {
        let store = self.preferences.store.as_ref()?;
        Some(store.device().value(key))
    }

    /// Keeps a choice of this device, by its key in the web app's client settings.
    pub fn keep_preference(&mut self, key: &str, value: Value) {
        self.change_preference(key, |_| value);
    }

    /// The same, made from what is kept under the key now.
    pub fn change_preference(&mut self, key: &str, change: impl FnOnce(Value) -> Value) {
        let value = change(self.preferences.device.value(key));
        match &self.preferences.store {
            None => self.preferences.device.set(key, value),
            Some(store) => match store.change_device(key, |_| value.clone()) {
                Ok(device) => self.preferences.device = device,
                Err(error) => {
                    self.preferences.device.set(key, value);
                    self.settings_failed(format!("Setting not saved: {error}"));
                }
            },
        }
        self.apply_preferences();
    }

    pub(super) fn choices_store(&self) -> Option<Store> {
        self.preferences.store.clone()
    }

    pub(super) fn take_up_preferences(&mut self, store: &Store) {
        let device = store.device();
        if device != self.preferences.device {
            self.preferences.device = device;
            self.apply_preferences();
        }
    }

    /// Gives the parts of the app what they keep of the choices.
    fn apply_preferences(&mut self) {
        let device = &self.preferences.device;
        let split = device.value("diffLayout") == "split";
        let spaces = !device.on("diffIgnoreWhitespace");
        let expanded = !device.on("diffFilesCollapsed");
        self.diff_defaults(split, spaces, expanded);
    }

    /// Whether a message that is sent now waits for the running turn; `other` asks for the
    /// opposite of the setting.
    #[must_use]
    pub fn follow_up_queues(&self, other: bool) -> bool {
        preferences::queues(
            self.device(),
            self.is_running(),
            self.approvals().next().is_some(),
            other,
        )
    }

    /// What Return does in the message field.
    #[must_use]
    pub fn return_does(&self, command: bool, shift: bool) -> Return {
        preferences::on_return(
            self.device(),
            &self.draft.text,
            command,
            shift,
            self.is_running(),
            self.approvals().next().is_some(),
        )
    }

    #[must_use]
    pub fn marked_setting(&self) -> Option<&'static str> {
        self.preferences.marked
    }

    pub(super) fn unmark_setting(&mut self) {
        self.preferences.marked = None;
    }

    /// The result of the settings' search the arrows stand on, of `count`.
    #[must_use]
    pub fn active_setting(&self, count: usize) -> usize {
        self.preferences.active.min(count.saturating_sub(1))
    }

    /// What the search of the settings finds here, the best first.
    #[must_use]
    pub fn found_settings(&self) -> Vec<&'static preferences::Item> {
        let mut found = preferences::search(&self.preferences.search.text);
        // As the list of pages: secrets only for a server that has secret providers turned on.
        if !self.offers_secrets() {
            found.retain(|item| item.page != "secrets");
        }
        found
    }

    pub fn search_typed(&mut self) {
        self.preferences.active = 0;
    }

    pub fn move_setting(&mut self, down: bool) {
        let count = self.found_settings().len();
        if count == 0 {
            return;
        }
        let at = self.active_setting(count);
        self.preferences.active = if down {
            (at + 1) % count
        } else {
            (at + count - 1) % count
        };
    }

    pub fn clear_search(&mut self) {
        self.preferences.search.replace_text("");
        self.preferences.active = 0;
    }

    /// Opens the page a found setting is on and shows its row.
    pub fn open_setting(&mut self, id: &'static str, tx: &mut Tx) {
        let Some(page) = preferences::item(id).and_then(|item| page_of(&item.page)) else {
            return;
        };
        self.open_settings(page);
        self.preferences.marked = Some(id);
        tx.scroll_center(format!("setting-{id}"));
    }

    /// The result the arrows stand on, opened.
    pub fn open_found_setting(&mut self, tx: &mut Tx) {
        let found = self.found_settings();
        if let Some(item) = found.get(self.active_setting(found.len())) {
            self.open_setting(&item.id, tx);
        }
    }
}
