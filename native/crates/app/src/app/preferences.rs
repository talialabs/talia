//! The general, chat, thread and diff settings, for whom they hold, and finding one: the state, and
//! what changes it.

use crate::browse_view::{EXPLORER_OPEN, EXPLORER_WIDTH};
use crate::diff_tree::TREE_WIDTH;
use std::borrow::Cow;
use std::collections::HashMap;

use rune::{TextEdit, Tx};
use serde_json::{Map, Value};
use talia_native_client::browser_settings;
use talia_native_client::catalog;
use talia_native_client::doing;
use talia_native_client::everywhere::Change;
use talia_native_client::layout_prefs;
use talia_native_client::preferences::{self, Control, Device, Held, Item, Return, Setting};
use talia_native_client::project_setup::ACCESS;
use talia_native_client::settings::Config;
use talia_native_client::shell::ThreadState;
use talia_native_client::shell::groups::{self, Mode, Rules};
use talia_native_client::thread::Kind;
use talia_native_client::thread_pulls::Sort;
use talia_native_client::{Store, limits, time};

use super::access_copies::is_access;
use super::settings::Page;
use super::{App, Main};

#[derive(Default)]
pub struct State {
    /// Where what this device chose is kept; none in scenes.
    store: Option<Store>,
    device: Device,
    /// What the settings' search field holds.
    pub search: TextEdit,
    /// The setting a search has led to.
    marked: Option<&'static str>,
    /// The project the pages with the picker are about; none: all of them.
    scope: Option<String>,
    /// What the fields of the settings that are typed hold.
    fields: HashMap<&'static str, Draft>,
    /// By project, the entry that was sent last and is not answered yet: the server replaces an
    /// entry as a whole, so the next change is made on top of it.
    sent: HashMap<String, (u64, Value)>,
    /// How many entries have been sent.
    sends: u64,
}

impl State {
    /// What was found stands in the place of the list of pages.
    pub fn searching(&self) -> bool {
        !self.search.text.trim().is_empty()
    }
}

#[derive(Default)]
struct Draft {
    edit: TextEdit,
    /// Typed and not yet sent: what the server says does not go over it.
    dirty: bool,
}

/// The pages that have the picker of a project in their head.
pub const SCOPED_PAGES: &[Page] = &[
    // For what the search finds, which is changed right there.
    Page::Home,
    Page::Threads,
    Page::Browser,
    Page::SourceControl,
    Page::Worktrees,
    Page::Maintenance,
    Page::Voice,
    // Lists the tasks of the project alone.
    Page::Scheduled,
];

/// What a typed setting's value says in its field.
fn words(value: &Value) -> String {
    match value {
        Value::String(words) => words.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// The page of this app that has the row of a found setting.
#[must_use]
pub fn page_with(item: &Item) -> Option<Page> {
    // The web app has this one with the worktrees.
    match item.id.as_str() {
        "start-from-origin" => Some(Page::Threads),
        "local-environment" | "remote-environments" => Some(Page::Environments),
        // This app draws this one elsewhere than the web app does.
        "automatic-pull" => Some(Page::Projects),
        _ => page_of(&item.page),
    }
}

/// The page of this app that holds a page of the web app.
#[must_use]
pub fn page_of(web: &str) -> Option<Page> {
    Some(match web {
        "general" => Page::General,
        "appearance" => Page::Appearance,
        "layout" => Page::Layout,
        "chat" => Page::Chat,
        "diffs" => Page::Diffs,
        "keybindings" => Page::Keybindings,
        "snap-shot" => Page::SnapShots,
        "voice" => Page::Voice,
        "providers" => Page::Providers,
        "tools" => Page::Tools,
        "threads" => Page::Threads,
        "browser" => Page::Browser,
        "devices" => Page::Devices,
        "labs" => Page::Labs,
        "scheduled-tasks" => Page::Scheduled,
        "projects" => Page::Projects,
        "source-control" => Page::SourceControl,
        "worktrees" => Page::Worktrees,
        "access" => Page::Access,
        "connections" => Page::Links,
        "secrets" => Page::Secrets,
        "maintenance" => Page::Maintenance,
        "diagnostics" => Page::Diagnostics,
        "about" => Page::About,
        "archived" => Page::Archived,
        preferences::ACCOUNT_PAGE => Page::Connect,
        preferences::PHONE_PAGE => Page::Phone,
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

/// The settings with a field: the table's, and the writing instructions, which are drawn apart.
fn fields_of() -> impl Iterator<Item = &'static Setting> {
    preferences::all().chain([&preferences::INSTRUCTIONS])
}

impl Main {
    /// Reads what this device chose, at the start.
    pub fn load_preferences(&mut self, store: Store) {
        self.preferences.device = store.device();
        self.preferences.store = Some(store);
        self.apply_preferences();
    }

    /// Where this device keeps what it keeps; nowhere in scenes.
    pub(super) fn kept_store(&self) -> Option<&Store> {
        self.preferences.store.as_ref()
    }

    #[must_use]
    pub fn device(&self) -> &Device {
        &self.preferences.device
    }

    /// How this device joins checkouts into projects.
    #[must_use]
    pub fn grouping_rules(&self) -> Rules {
        let device = &self.preferences.device;
        Rules::read(
            &device.value(groups::MODE),
            &device.value(groups::OVERRIDES),
        )
    }

    /// Switches the joining of checkouts off, or on in the way it was last on
    /// (`projectGroupingModeFromToggle`).
    pub fn set_project_grouping(&mut self, on: bool) {
        let mode = if on {
            let last = self.preferences.device.value(groups::LAST_MODE);
            let last = last.as_str().and_then(Mode::of_id);
            last.filter(|mode| *mode != Mode::Separate)
                .unwrap_or_default()
        } else {
            let was = self.grouping_rules().mode;
            if was != Mode::Separate {
                self.keep_preference(groups::LAST_MODE, was.id().into());
            }
            Mode::Separate
        };
        self.keep_preference(groups::MODE, mode.id().into());
    }

    /// Gives a checkout its own rule; with none it follows the device's.
    pub fn set_grouping_rule(&mut self, checkout: &str, mode: Option<Mode>) {
        self.change_preference(groups::OVERRIDES, |kept| {
            let mut all = match kept {
                Value::Object(all) => all,
                _ => Map::new(),
            };
            match mode {
                Some(mode) => all.insert(checkout.to_owned(), Value::from(mode.id())),
                None => all.remove(checkout),
            };
            Value::Object(all)
        });
    }

    /// The project the page that is shown is about; none: all of them, or the page has no picker.
    #[must_use]
    pub fn settings_scope(&self) -> Option<&str> {
        let scoped = self
            .settings_page()
            .is_some_and(|page| SCOPED_PAGES.contains(&page));
        self.preferences.scope.as_deref().filter(|_| scoped)
    }

    /// The project the page is about or, on one without the picker, goes back to.
    pub(super) fn kept_scope(&self) -> Option<&str> {
        self.preferences.scope.as_deref()
    }

    /// Whether a field of the pages holds what is not sent.
    pub(crate) fn has_typed_settings(&self) -> bool {
        self.preferences.fields.values().any(|draft| draft.dirty)
            || self.has_typed_upkeep()
            || self.has_typed_browser()
            || self.has_typed_snoozes()
    }

    pub fn set_settings_scope(&mut self, project: Option<String>) {
        self.commit_typed();
        // What was typed there is for whom the page was about until now.
        self.commit_upkeep();
        self.preferences.scope = project;
        self.preferences.fields.clear();
        self.wipe_shared_words();
        self.sync_fields();
        self.upkeep_scope_changed();
    }

    /// Forgets for whom the pages were and what was typed, when the settings close.
    pub(super) fn leave_scope(&mut self) {
        self.preferences.scope = None;
        self.preferences.fields.clear();
        self.leave_profile_question();
        self.snooze_options.leave();
        self.keep_settings();
    }

    /// The server's settings, with the projects' entries that are on their way.
    #[must_use]
    pub fn held_settings(&self) -> Cow<'_, Value> {
        let settings = self.server_config().settings();
        if self.preferences.sent.is_empty() {
            return Cow::Borrowed(settings);
        }
        let mut held = settings.clone();
        for (project, (_, entry)) in &self.preferences.sent {
            preferences::hold(&mut held, project, entry);
        }
        Cow::Owned(held)
    }

    /// The server's configuration with the settings that hold for the page's scope.
    #[must_use]
    pub fn scoped_config(&self) -> Config {
        match self.settings_scope() {
            Some(project) => self.project_config(project),
            // An account that only a project has on is not one for all.
            None => self.project_config(""),
        }
    }

    /// The server's configuration as it holds for a project, which can have accounts off.
    pub(crate) fn project_config(&self, project: &str) -> Config {
        self.server_config()
            .in_project(&self.held_settings(), project)
    }

    /// The value in force of a setting, in the page's scope.
    #[must_use]
    pub fn setting_value(&self, setting: &Setting) -> Value {
        self.value_of(setting.key)
            .filter(|_| setting.held == Held::Server)
            .unwrap_or_else(|| {
                preferences::value(setting, self.server_config().settings(), self.device())
            })
    }

    /// A key of the server's settings, in the page's scope.
    #[must_use]
    pub fn value_of(&self, key: &str) -> Option<Value> {
        let settings = self.held_settings();
        let own = self.settings_scope().filter(|_| preferences::scoped(key));
        own.and_then(|project| {
            preferences::read(&settings["projectSettingsOverrides"][project], key)
        })
        .or_else(|| preferences::read(&settings, key))
        .cloned()
    }

    pub fn change_setting(&mut self, setting: &'static Setting, value: Value) {
        match setting.held {
            Held::Server => self.change_scoped(setting.key, value),
            Held::Device => self.keep_preference(setting.key, value),
        }
    }

    /// A choice of this device as the file has it now; none where nothing is kept.
    pub(crate) fn kept_choice(&self, key: &str) -> Option<Value> {
        let store = self.preferences.store.as_ref()?;
        Some(store.device().value(key))
    }

    /// Changes a setting of the server for the page's scope, and with it that of the other servers
    /// where the page is about all of them.
    pub fn change_scoped(&mut self, key: &str, value: Value) {
        if key == ACCESS && self.access_closed() {
            return;
        }
        let change = Change::value(key, value);
        if self.settings_scope().is_some() && preferences::scoped(key) {
            self.change_project(change);
        } else {
            let payload = change.payload(&self.held_settings(), None);
            self.share_for_all(change);
            self.change_settings(payload);
        }
    }

    /// Has the project of the page's scope take over `key` again.
    pub fn inherit(&mut self, key: &str) {
        self.change_project(Change::Inherit {
            key: key.to_owned(),
        });
    }

    /// Makes a change of the project the page is about.
    pub(super) fn change_project(&mut self, change: Change) {
        if is_access(&change) && self.access_closed() {
            return;
        }
        let Some(project) = self.settings_scope().map(str::to_owned) else {
            return;
        };
        // What is gone is not widened to all projects.
        if !self.view.shell.projects.iter().any(|one| one.id == project) {
            self.settings_failed("This project is no longer available.".to_owned());
            return;
        }
        let payload = change.payload(&self.machine_settings(), Some(&project));
        self.share(change, &project);
        self.send_project_entry(&project, payload);
    }

    /// Sends a project's entry, which the server takes as a whole.
    pub(super) fn send_project_entry(&mut self, project: &str, payload: Value) {
        let number = self.hold_project_entry(project, &payload);
        let project = project.to_owned();
        self.change_settings_then(payload, move |main| {
            main.release_project_entry(&project, number);
        });
        self.sync_fields();
        self.fill_upkeep();
    }

    /// Whether a project's entry is sent and not answered yet.
    pub(super) fn project_entries_on_their_way(&self) -> bool {
        !self.preferences.sent.is_empty()
    }

    /// Holds the entry of a patch until the server has answered, so that every page builds its
    /// next change of the project on it.
    pub(crate) fn hold_project_entry(&mut self, project: &str, payload: &Value) -> u64 {
        let entry = payload["patch"]["projectSettingsOverrides"][project].clone();
        self.preferences.sends += 1;
        let number = self.preferences.sends;
        let sent = &mut self.preferences.sent;
        sent.insert(project.to_owned(), (number, entry));
        number
    }

    /// Taken or refused: what was sent after it still counts.
    pub(crate) fn release_project_entry(&mut self, project: &str, number: u64) {
        let sent = &mut self.preferences.sent;
        if sent.get(project).is_some_and(|(last, _)| *last == number) {
            sent.remove(project);
        }
    }

    /// The arrow of a setting of the table: back to the default, or in a project to what it takes
    /// over.
    pub fn take_back(&mut self, setting: &'static Setting) {
        if setting.held == Held::Server && self.settings_scope().is_some() {
            self.inherit(setting.key);
        } else {
            // The web app's arrow of the search engine takes the custom address with it.
            if setting.key == browser_settings::ENGINE {
                self.keep_preference(browser_settings::CUSTOM_URL, Value::Null);
            }
            let own = &preferences::INSTRUCTIONS;
            if setting.id == "source-control-writing-style"
                && !preferences::is_default(own, &self.setting_value(own))
            {
                self.change_setting(own, own.default.json());
            }
            // Forgotten, and not chosen anew as what is the default now.
            let first = match setting.held {
                Held::Server => setting.default.json(),
                Held::Device => Value::Null,
            };
            self.change_setting(setting, first);
        }
    }

    /// What the field of a typed setting holds.
    #[must_use]
    pub fn setting_field(&self, id: &str) -> Option<&TextEdit> {
        self.preferences.fields.get(id).map(|draft| &draft.edit)
    }

    pub(crate) fn setting_field_mut(&mut self, id: &'static str) -> &mut TextEdit {
        &mut self.preferences.fields.entry(id).or_default().edit
    }

    pub fn setting_typed(&mut self, id: &'static str) {
        self.preferences.fields.entry(id).or_default().dirty = true;
    }

    /// Gives every field what holds now, but for one that is being typed in.
    pub(super) fn sync_fields(&mut self) {
        self.sync_snooze_options();
        let typed =
            |one: &&Setting| matches!(one.control, Control::Number { .. } | Control::Text { .. });
        for one in fields_of().filter(typed) {
            let said = words(&self.setting_value(one));
            let draft = self.preferences.fields.entry(one.id).or_default();
            if !draft.dirty && draft.edit.text != said {
                draft.edit.replace_text(said);
            }
        }
    }

    /// Sends every field that was typed in and not sent: its page goes.
    pub(crate) fn commit_typed(&mut self) {
        let typed = |one: &&Setting| {
            let draft = self.preferences.fields.get(one.id);
            draft.is_some_and(|draft| draft.dirty)
        };
        let typed: Vec<&'static Setting> = fields_of().filter(typed).collect();
        for one in typed {
            self.commit_setting(one);
        }
        self.commit_browser_fields();
        self.commit_snooze_rows();
        self.commit_upkeep_fields();
        self.commit_provider_fields();
    }

    /// Sends what was typed; what cannot be a value goes back.
    pub fn commit_setting(&mut self, setting: &'static Setting) {
        let Some(draft) = self.preferences.fields.get_mut(setting.id) else {
            return;
        };
        if !std::mem::take(&mut draft.dirty) {
            return;
        }
        let typed = draft.edit.text.trim();
        let value = match setting.control {
            Control::Number { min, max, .. } => typed
                .parse::<i64>()
                .ok()
                .filter(|number| (min..=max).contains(number))
                .map(Value::from),
            _ => Some(typed.into()),
        };
        match value {
            Some(value) if value != self.setting_value(setting) || self.is_mixed(setting.key) => {
                self.change_setting(setting, value);
            }
            _ => self.sync_fields(),
        }
    }

    /// Drops what was typed. False when nothing was.
    pub fn revert_setting(&mut self, id: &str) -> bool {
        let Some(draft) = self.preferences.fields.get_mut(id) else {
            return false;
        };
        let dirty = std::mem::take(&mut draft.dirty);
        self.sync_fields();
        dirty
    }

    /// Keeps a choice of this device, by its key in the web app's client settings.
    pub fn keep_preference(&mut self, key: &str, value: Value) {
        self.change_preference(key, |_| value);
    }

    /// The same, made from what is kept under the key now: from the file's value, under its lock,
    /// so that what another running app kept there is not written over.
    ///
    /// False when it could not be kept: then it holds until the app is quit.
    pub fn change_preference(&mut self, key: &str, change: impl FnOnce(Value) -> Value) -> bool {
        // The widths on the screen are remembered as the switch said until now.
        let widths = key == layout_prefs::SHARED_WIDTH && self.layout().is_some();
        if widths {
            self.arrange_companions(|_, _, _| {});
        }
        let mut change = Some(change);
        let mut made = None;
        let saved = self.preferences.store.as_ref().map(|store| {
            store.change_device(key, |kept| {
                let value = match change.take() {
                    Some(change) => change(kept),
                    None => kept,
                };
                made = Some(value.clone());
                value
            })
        });
        let is_kept = !matches!(saved, Some(Err(_)));
        match saved {
            Some(Ok(device)) => self.preferences.device = device,
            unsaved => {
                let here = self.preferences.device.value(key);
                let value = made.or_else(|| change.take().map(|change| change(here)));
                self.preferences.device.set(key, value.unwrap_or_default());
                if let Some(Err(error)) = unsaved {
                    self.settings_failed(format!("Setting not saved: {error}"));
                }
            }
        }
        self.apply_preferences();
        if key == preferences::DETAILS_OPEN {
            self.sync_card();
        }
        if widths {
            self.tabs.companions.2 = true;
            self.arrange_companions(|_, _, _| {});
        }
        is_kept
    }

    /// Takes back what could not be kept.
    pub(super) fn set_unkept(&mut self, key: &str, value: Value) {
        self.preferences.device.set(key, value);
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
        self.list_chosen();
        let device = &self.preferences.device;
        time::use_format(device.value("timestampFormat").as_str().unwrap_or_default());
        limits::use_consumed(device.on("usageLimitsShowUsed"));
        let split = device.value("diffLayout") == "split";
        let spaces = !device.on("diffIgnoreWhitespace");
        let expanded = !device.on("diffFilesCollapsed");
        self.thread_pulls.sort = Sort::of_id(device.value(Sort::KEPT).as_str());
        self.browse.explorer_hidden = device.value(EXPLORER_OPEN) == Value::Bool(false);
        #[expect(clippy::cast_possible_truncation, reason = "a width in pixels")]
        let width = |key| device.value(key).as_f64().map(|width| width as f32);
        let (explorer, tree) = (width(EXPLORER_WIDTH), width(TREE_WIDTH));
        self.browse.explorer_width = explorer;
        if let Some(width) = tree {
            self.changes.tree_width = Some(width);
            self.pull_code.tree_width = Some(width);
        }
        self.diff_defaults(split, spaces, expanded);
        self.sync_browser_fields();
        self.report_browser_settings();
        // What the rows are made of may have changed, in every pane.
        self.each_pane(Self::refold);
    }

    /// Whether a message that is sent now comes after one that has begun a turn: that runs, or will
    /// as soon as the server has the message, and the thread if that is new.
    #[must_use]
    pub fn turn_is_ahead(&self) -> bool {
        self.turn_is_ahead_of(None)
    }

    /// The same of the side chat `side`, or of the open thread.
    pub(crate) fn turn_is_ahead_of(&self, side: Option<&str>) -> bool {
        let begins = |thread: &str| self.turn_begins(thread);
        let running = side.map_or_else(|| self.is_running(), |side| self.side_running(side));
        running || side.or_else(|| self.thread_id()).is_some_and(begins)
    }

    /// Whether an approval waits there, which a message declines.
    fn waits_for_approval(&self, side: Option<&str>) -> bool {
        match side {
            Some(side) => self
                .side_items(side)
                .any(|kind| matches!(kind, Kind::Approval(approval) if approval.waiting.pending)),
            None => self.approvals().next().is_some(),
        }
    }

    /// Whether a turn is about to begin in `thread`, or has begun, and the list does not say so yet.
    #[must_use]
    pub(super) fn turn_begins(&self, thread: &str) -> bool {
        let is_open = self.thread_id() == Some(thread);
        let has_begun = || {
            let view = self.thread().filter(|view| view.id == thread);
            let row = self.view.shell.thread(thread);
            view.zip(row)
                .is_some_and(|(view, row)| doing::is_unlisted(view, row))
        };
        self.starting(thread).is_some()
            || self.is_starting_turn(thread)
            || self.begins_since(thread).is_some()
            || is_open && self.is_retrying()
            || has_begun()
    }

    /// Whether a message that is sent now goes into the turn that is about to begin in `thread`,
    /// unless it waits for the end of that.
    pub(super) fn goes_into_turn(&self, thread: &str) -> bool {
        self.turn_begins(thread) && !self.takes_none_yet(thread)
    }

    /// The turn that is ahead in `thread` takes no message: it is being stopped, or it has not begun
    /// and its agent takes none into it then. The server would refuse one, so it waits for the end,
    /// whatever was pressed.
    pub(crate) fn takes_none_yet(&self, thread: &str) -> bool {
        if self.is_stopping(thread) {
            return true;
        }
        let listed = self.view.shell.thread(thread).map(|row| &**row);
        let early = match listed {
            Some(row) if row.is_running() => row.state == ThreadState::Starting,
            _ => self.turn_begins(thread),
        };
        let Some(row) = listed
            .or_else(|| self.threads.row(thread))
            .filter(|_| early)
        else {
            return false;
        };
        let instance = &self.selection_of(row).instance_id;
        let open = self.thread().filter(|view| view.id == thread);
        let view = open.or_else(|| self.side_chat(thread)?.view());
        let says_so = view.is_some_and(|view| view.origins.takes_none.as_ref() == Some(instance));
        says_so || !catalog::takes_early(self.server_config().value(), instance)
    }

    /// Whether the next message of the side chat `side`, or of the open thread, waits, whatever is
    /// pressed.
    pub(crate) fn only_queues(&self, side: Option<&str>) -> bool {
        side.or_else(|| self.thread_id())
            .is_some_and(|thread| self.takes_none_yet(thread))
    }

    /// Whether a message that is sent now waits for the turn ahead of it; `other` asks for the
    /// opposite of the setting.
    #[must_use]
    pub fn follow_up_queues(&self, other: bool) -> bool {
        self.follow_up_queues_of(None, other)
    }

    #[must_use]
    pub fn follow_up_queues_of(&self, side: Option<&str>, other: bool) -> bool {
        let (ahead, asks) = (self.turn_is_ahead_of(side), self.waits_for_approval(side));
        self.only_queues(side) || preferences::queues(self.device(), ahead, asks, other)
    }

    /// What Return does in the message field.
    #[must_use]
    pub fn return_does(&self, command: bool, shift: bool) -> Return {
        self.return_does_of(None, command, shift)
    }

    /// The same in the field of the side chat `side`, or of the open thread.
    #[must_use]
    pub fn return_does_of(&self, side: Option<&str>, command: bool, shift: bool) -> Return {
        let does = preferences::on_return(
            self.device(),
            self.words_in_field(side),
            command,
            shift,
            self.turn_is_ahead_of(side),
            self.waits_for_approval(side),
        );
        match does {
            Return::Send { queue } => Return::Send {
                queue: queue || self.only_queues(side),
            },
            line => line,
        }
    }

    /// What Return does in the field for the answer to a question.
    #[must_use]
    pub fn answer_return_does(&self, command: bool, shift: bool) -> Return {
        let words = &self.answer_field.text;
        preferences::on_return(self.device(), words, command, shift, false, false)
    }

    #[must_use]
    pub fn marked_setting(&self) -> Option<&'static str> {
        self.preferences.marked
    }

    pub(super) fn unmark_setting(&mut self) {
        self.preferences.marked = None;
    }

    /// What the search of the settings finds here, the best first.
    #[must_use]
    pub fn found_settings(&self) -> Vec<&'static preferences::Item> {
        self.settings_for(&self.preferences.search.text)
    }

    /// The settings this server has that fit `words`, which may be typed on another's screen.
    pub(crate) fn settings_for(&self, words: &str) -> Vec<&'static preferences::Item> {
        let mut found = preferences::search(words);
        // As the list of pages: secrets only for a server that has secret providers turned on.
        if !self.offers_secrets() {
            found.retain(|item| item.page != "secrets");
        }
        found.retain(|item| browser_settings::offered(&item.id));
        if !self.offers_fast_checkout() {
            found.retain(|item| item.id != preferences::FAST_CHECKOUT);
        }
        // The page of the other machines is there only for a server that links them.
        if !self.links_offered() {
            found.retain(|item| page_with(item) != Some(Page::Links));
        }
        found
    }

    /// Beside an open page what is found stands in its place, and the way back leads to it.
    pub fn search_typed(&mut self) {
        let Some(page) = self.settings_page() else {
            return;
        };
        if page != Page::Home && self.preferences.searching() {
            if self.writing_in_settings() {
                // The page would go with what is written on it.
                self.ask_to_search();
                return;
            }
            self.search_from(page);
        } else if page == Page::Home && self.preferences.search.text.is_empty() {
            self.leave_search();
        }
    }

    /// Empties the field, and shows the page again that was open before.
    pub fn leave_search(&mut self) {
        self.clear_search();
        if self.settings_page() == Some(Page::Home) && self.searched_from_page() {
            self.back_in_settings();
        }
    }

    pub fn clear_search(&mut self) {
        self.preferences.search.replace_text("");
    }

    /// Opens the page a found setting is on and shows its row.
    pub fn open_setting(&mut self, id: &'static str, tx: &mut Tx) {
        let Some(page) = preferences::item(id).and_then(page_with) else {
            return;
        };
        self.open_settings(page);
        // A project's own rows are on its page: the open thread's project, else the first.
        if page == Page::Projects && self.project_page().is_none() {
            let first = self.view.shell.projects.first().map(|one| one.id.as_str());
            if let Some(project) = self.current_project().or(first).map(str::to_owned) {
                self.open_project_page(&project);
            }
        }
        self.mark_setting(page, id, tx);
    }

    pub(super) fn take_marked(&mut self) -> Option<&'static str> {
        self.preferences.marked.take()
    }

    pub(super) fn keep_marked(&mut self, row: Option<&'static str>) {
        self.preferences.marked = row;
    }

    /// Marks the row of a setting on the open page, and goes to it.
    pub(super) fn mark_setting(&mut self, page: Page, id: &'static str, tx: &mut Tx) {
        if let Some(command) = id.strip_prefix(preferences::KEYBINDING) {
            let rows = self.binding_rows();
            let row = rows.iter().find(|row| row.command == command);
            self.clear_binding_search();
            self.preferences.marked = Some(id);
            if let Some(row) = row {
                tx.scroll_center(format!("binding-{}-0", row.id()));
            }
            return;
        }
        // What is found there stands on the list, which another machine's page may have left.
        if page == Page::Providers {
            self.leave_provider();
        }
        // Its row is in a dialog of the one that stands on the page, or not there now.
        let row = match id {
            "git-fetch-interval" => "background-activity",
            _ if page == Page::Voice => self.voice_row_of(id),
            _ => id,
        };
        self.preferences.marked = Some(row);
        tx.scroll_center(format!("setting-{row}"));
    }
}
