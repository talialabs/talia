//! Settings, limits, accounts and the servers this app knows: the state, and what changes it.

use rune::ShortcutError;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::appearance as look_settings;
use talia_native_client::catalog::Catalog;
use talia_native_client::limits::{self, Checks, Details, Reading};
use talia_native_client::model_list::ModelList;
use talia_native_client::preferences;
use talia_native_client::project_setup::ACCESS;
use talia_native_client::settings::{self, Appearance, Config, Machine};
use talia_native_client::thread_groups;
use talia_native_client::time::Millis;
use talia_native_client::{Call, Follow, News, commits};

use super::model_picker::Picking;
use super::settings_scope::has_picker;
use super::{App, Main};

/// A section of the settings page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    /// The list of the pages, which the search is in.
    Home,
    General,
    Appearance,
    Layout,
    Voice,
    Providers,
    Threads,
    Scheduled,
    Chat,
    Diffs,
    Keybindings,
    SnapShots,
    Tools,
    Browser,
    Devices,
    Projects,
    SourceControl,
    Worktrees,
    /// The saved servers, and this app's own.
    Environments,
    Access,
    Secrets,
    Maintenance,
    Diagnostics,
    /// Faults in talia itself; the web app has no such page.
    Reports,
    /// What is still tried out.
    Labs,
    About,
    Archived,
    /// The machines the server is linked with.
    Links,
    /// The person's Talia Connect account.
    Connect,
    /// How a phone or any browser gets to the person's machines.
    Phone,
}

impl Page {
    /// The page's name in an element's key.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::General => "general",
            Self::Appearance => "appearance",
            Self::Layout => "layout",
            Self::Voice => "voice",
            Self::Providers => "providers",
            Self::Threads => "threads",
            Self::Labs => "labs",
            Self::Scheduled => "scheduled",
            Self::Chat => "chat",
            Self::Diffs => "diffs",
            Self::Keybindings => "keybindings",
            Self::SnapShots => "snap-shot",
            Self::Tools => "tools",
            Self::Browser => "browser",
            Self::Devices => "devices",
            Self::Projects => "projects",
            Self::SourceControl => "source-control",
            Self::Worktrees => "worktrees",
            Self::Environments => "environments",
            Self::Access => "access",
            Self::Secrets => "secrets",
            Self::Maintenance => "maintenance",
            Self::Diagnostics => "diagnostics",
            Self::Reports => "reports",
            Self::About => "about",
            Self::Archived => "archived",
            Self::Links => "links",
            Self::Connect => "talia-connect",
            Self::Phone => "phone",
        }
    }

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Home => "Settings",
            Self::General => "General",
            Self::Appearance => "Appearance",
            Self::Layout => "Layout",
            Self::Voice => "Voice",
            Self::Providers => "Providers",
            Self::Threads => "Threads",
            Self::Labs => "Labs",
            Self::Scheduled => "Scheduled tasks",
            Self::Chat => "Chat",
            Self::Diffs => "Diffs & pull requests",
            Self::Keybindings => "Keybindings",
            Self::SnapShots => "SnapShots",
            Self::Tools => "Tools",
            Self::Browser => "Browser",
            Self::Devices => "Devices",
            Self::Projects => "Projects",
            Self::SourceControl => "Source control & issues",
            Self::Worktrees => "Worktrees",
            Self::Environments => "Environments",
            Self::Access => "Sharing & access",
            Self::Secrets => "Secrets",
            Self::Maintenance => "Maintenance",
            Self::Diagnostics => "Diagnostics",
            Self::Reports => "Reports",
            Self::About => "About",
            Self::Archived => "Archive",
            Self::Links => "Linked machines",
            Self::Connect => "Talia Connect",
            Self::Phone => "Phone & browser",
        }
    }

    /// Where the way back leads from a page that nobody came to from another one
    /// (`SETTINGS_DETAIL_PAGE_PARENTS`). None from the list: that way leaves the settings.
    #[must_use]
    pub fn parent(self) -> Option<Self> {
        match self {
            Self::Home => None,
            Self::Diagnostics => Some(Self::Maintenance),
            Self::Connect => Some(Self::Environments),
            _ => Some(Self::Home),
        }
    }
}

/// A list of the settings page that can be open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    /// The grouping rule of one of a project's checkouts, by its place in the page's list.
    Checkout(usize),
    Notifications,
    Access,
    Workspace,
    MachineIcon,
    /// For which project the page is.
    Scope,
    /// A select of the settings' table, by the setting's id.
    Setting(&'static str),
    /// The two selects of a row of the snooze choices, by the row.
    SnoozeWhen(u64),
    SnoozeUnit(u64),
}

/// How long a connected server may take to say its list and its configuration before what is known is shown
/// without it. On a slow line (400 ms, 40 kB a second) it takes 1.5 s.
const CONFIG_WAIT: Millis = 6_000;

/// What is drawn before the server has said its configuration.
struct Kept {
    config: Config,
    catalog: Catalog,
    /// The limits as they were last read.
    reading: Reading,
}

#[derive(Default)]
pub struct State {
    /// The server's configuration as last heard.
    config: Config,
    /// What this device kept of it, until the server says it.
    kept: Option<Box<Kept>>,
    /// This device said that it kept nothing of it.
    nothing_kept: bool,
    /// Until when what needs the configuration is left empty: [`CONFIG_WAIT`] after the connection.
    empty_until: Option<Millis>,
    /// What `config` says of the providers' limits.
    reading: Reading,
    /// The section of the settings page that is shown, while it is open.
    page: Option<Page>,
    /// The page that was last seen on the window, until the settings are seen gone.
    pub(crate) step: Option<Page>,
    /// What is searched for in the open menu of for whom the settings are, and the line of it that
    /// the arrows stand on.
    pub(crate) scope_search: talia_native_parts::searched::Search,
    /// The setting whose list of the projects with a value of their own is open, by its key.
    overriders: Option<String>,
    /// The keyboard goes to the search once the list is there.
    pub(crate) to_search: bool,
    /// The pages the way back leads to, the last one first in line. It starts at the list.
    trail: Vec<Page>,
    /// The machine the page is about, where that is not this one (`app/settings_machine.rs`).
    about: Option<String>,
    /// Something is being written on that machine's page.
    pub(super) about_written: bool,
    /// A press on this server's page led to one of its threads: a window that shows another
    /// server, with the page about this one, goes there.
    pub(super) to_thread: bool,
    choosing: Option<Choice>,
    /// The list of models, or of a model's options, that is open: never beside `choosing`.
    pub(super) picking: Option<Picking>,
    /// The provider that is open in place of the list of them, a step of its own.
    provider: Option<String>,
    /// The way back from it leads the keyboard to its row in the list.
    pub(crate) to_row: Option<String>,
    /// Why the last change was not made.
    problem: Option<String>,
    /// Why the SnapShot chord last recorded was not taken, while the one before it stands. It
    /// goes with the page.
    snapshot_refusal: Option<ShortcutError>,
    /// The snapshot whose tile comes in moving (`app/snapshot.rs`).
    pub(super) arrives: super::snapshot::Arrives,
    pub(super) tries: super::snapshot_settings::Tries,
}

impl State {
    #[must_use]
    pub fn config(&self) -> &Config {
        &self.config
    }

    #[must_use]
    pub fn reading(&self) -> &Reading {
        &self.reading
    }

    /// The configuration changed.
    fn reread(&mut self) {
        self.reading = Reading::read(self.config.value());
    }
}

impl App {
    #[must_use]
    pub fn appearance(&self) -> Appearance {
        Appearance::of(self.dark)
    }

    #[must_use]
    pub fn word_wrap(&self) -> bool {
        self.store.word_wrap()
    }

    /// Long lines of code wrap or run on, from now on and at the next start.
    pub fn set_word_wrap(&mut self, on: bool) {
        let saved = self.store.keep_word_wrap(on);
        if let Some(main) = self.main_mut() {
            main.apply_word_wrap(on);
            if let Err(error) = saved {
                main.settings.problem = Some(format!("Word wrap not saved: {error}"));
            }
        }
    }

    /// Light, dark or as the system is, from now on and at the next start.
    pub fn set_appearance(&mut self, appearance: Appearance) {
        self.choose_appearance(appearance, false);
    }

    /// The light appearance with a black window and sidebar.
    pub fn set_black_chrome(&mut self) {
        self.choose_appearance(Appearance::Light, true);
    }

    /// Every choice says both, so that black chrome does not linger behind "System" or "Dark".
    fn choose_appearance(&mut self, appearance: Appearance, black: bool) {
        self.dark = appearance.dark();
        if let Err(error) = self.store.keep_appearance(appearance)
            && let Some(main) = self.main_mut()
        {
            main.settings.problem = Some(format!("Appearance not saved: {error}"));
        }
        let Some(main) = self.main_mut() else { return };
        if look_settings::black_chrome(main.device()) != black {
            let value = if black { true.into() } else { Value::Null };
            main.keep_preference(look_settings::BLACK_CHROME, value);
        }
        let device = main.device().clone();
        self.restyle(&device);
    }
}

impl Main {
    #[must_use]
    pub fn settings_page(&self) -> Option<Page> {
        self.settings.page
    }

    /// The page, if it shows this machine. What asks the server for a page asks this.
    #[must_use]
    pub(crate) fn own_settings_page(&self) -> Option<Page> {
        self.settings.page.filter(|_| self.settings.about.is_none())
    }

    /// The machine the open page is about, where that is another one.
    #[must_use]
    pub fn settings_about(&self) -> Option<&str> {
        self.settings.about.as_deref()
    }

    #[must_use]
    pub fn snapshot_refusal(&self) -> Option<&ShortcutError> {
        self.settings.snapshot_refusal.as_ref()
    }

    pub(super) fn refuse_snapshot_shortcut(&mut self, error: ShortcutError) {
        self.settings.snapshot_refusal = Some(error);
    }

    pub(super) fn forget_snapshot_refusal(&mut self) {
        self.settings.snapshot_refusal = None;
    }

    /// Leaves the settings for a thread of this server, from a button of one of its pages.
    pub(crate) fn leave_settings_to_thread(&mut self) {
        self.close_settings();
        self.settings.to_thread = true;
    }

    pub fn open_settings(&mut self, page: Page) {
        // The machine that was picked stays picked until the settings close, also by way of pages
        // that are of none.
        let picked = self.everywhere.alone && has_picker(page);
        let about = { self.everywhere.remembered.server.clone() }.filter(|_| picked);
        self.open_settings_about(page, about);
    }

    /// The page stays, and what the search led to: it is drawn from another machine now.
    pub(super) fn aim_settings_at(&mut self, page: Page, about: Option<String>) {
        let marked = self.take_marked();
        self.open_settings_about(page, about);
        self.keep_marked(marked);
    }

    /// One step back: to the page before, else to what this one is a part of, and from the list
    /// out of the settings (`goBack` in `_chat.settings.tsx`).
    pub fn back_in_settings(&mut self) {
        let Some(page) = self.settings.page else {
            return;
        };
        let mut trail = std::mem::take(&mut self.settings.trail);
        let Some(to) = trail.pop().or(page.parent()) else {
            self.close_settings();
            return;
        };
        self.open_settings(to);
        self.settings.trail = if to == Page::Home { Vec::new() } else { trail };
    }

    /// The search was begun on `page`, which the way back from what it finds leads to.
    pub(super) fn search_from(&mut self, page: Page) {
        self.open_settings(Page::Home);
        self.settings.trail = vec![page];
    }

    pub(super) fn searched_from_page(&self) -> bool {
        !self.settings.trail.is_empty()
    }

    /// Whether something on the open page is typed and not saved, or a list or dialog of it is
    /// open.
    pub(super) fn settings_touched(&self) -> bool {
        self.writing_in_settings()
            || self.settings.choosing.is_some()
            || self.settings.picking.is_some()
            || self.asking_cleanup()
            || self.binding_edit().is_some()
            || self.has_typed_voice()
            || self.background_dialog_open()
            || self.has_typed_settings()
    }

    pub(super) fn open_settings_about(&mut self, page: Page, about: Option<String>) {
        // One of them at a time stands in the place of the panes.
        self.leave_usage();
        // What was typed on the page that goes is sent, while it is still that page's.
        self.commit_typed();
        // The page of providers is met at its list; what leads to one opens it after this.
        self.settings.provider = None;
        self.unmark_setting();
        if page != Page::Keybindings || about.is_some() {
            self.cancel_binding();
        }
        // An action's form is a part of its project's page.
        if page != Page::Projects && self.action_form.as_ref().is_some_and(|form| form.on_page) {
            self.action_form = None;
        }
        match self.settings.page.replace(page) {
            // For another machine or project the results stay, and the way back from them.
            Some(Page::Home) if page == Page::Home => {}
            _ if page == Page::Home => self.settings.trail.clear(),
            Some(before) if before != page => self.settings.trail.push(before),
            _ => {}
        }
        self.settings.about = about;
        self.settings.about_written = false;
        self.settings.to_thread = false;
        if page != Page::Layout {
            self.layout_editor = super::layout_page::Editor::default();
        }
        self.close_choice();
        self.settings.overriders = None;
        self.settings.problem = None;
        self.settings.snapshot_refusal = None;
        // A folded section is met folded.
        self.sharing.unfolded = false;
        self.sharing.choosing = None;
        self.usage_settings_opened();
        self.recheck_session();
        self.links_opened();
        self.close_menu();
        self.snooze_options.settle();
        self.sync_fields();
        self.sync_sign_in();
        self.sync_scheduled();
        if matches!(page, Page::Providers | Page::SourceControl) {
            self.read_secret_rights();
        }
        if page != Page::Voice {
            self.leave_voice_engines();
        } else {
            self.ask_voice_again();
            self.confirm_reader(None);
            self.close_reader_lists();
            self.ask_reader_catalog();
        }
        self.sync_providers();
        self.sync_codex_setup();
        self.sync_tools();
        self.sync_upkeep();
        self.sync_secrets_page();
        self.sync_fault_reports();
        self.generators_opened();
        self.sync_device_settings();
        self.sync_archive();
        self.sync_trackers();
        self.sync_access();
    }

    pub fn close_settings(&mut self) {
        self.commit_typed();
        self.leave_voice_engines();
        self.leave_project_setup();
        self.clear_search();
        self.unmark_setting();
        self.leave_scope();
        self.cancel_binding();
        self.everywhere.forget();
        self.settings.page = None;
        self.settings.trail.clear();
        self.settings.about = None;
        self.settings.about_written = false;
        self.settings.snapshot_refusal = None;
        self.layout_editor = super::layout_page::Editor::default();
        self.close_choice();
        self.links_left();
        // Before the sign-in is closed, which would go on to the one of an added agent.
        self.drop_adding();
        self.close_sign_in();
        self.sync_scheduled();
        self.sync_providers();
        self.sync_codex_setup();
        self.sync_tools();
        self.sync_upkeep();
        self.sync_secrets_page();
        self.sync_fault_reports();
        self.sync_device_settings();
        self.sync_archive();
        self.sync_trackers();
        self.sync_access();
    }

    #[must_use]
    pub fn choosing(&self) -> Option<Choice> {
        self.settings.choosing
    }

    pub fn toggle_choice(&mut self, choice: Choice) {
        self.settings.choosing = (self.settings.choosing != Some(choice)).then_some(choice);
        self.settings.picking = None;
    }

    pub fn close_choice(&mut self) {
        self.settings.choosing = None;
        self.settings.picking = None;
    }

    /// Whether the projects that have their own value of a setting are listed under it.
    pub(crate) fn lists_overriders(&self, key: &str) -> bool {
        self.settings.overriders.as_deref() == Some(key)
    }

    pub(crate) fn toggle_overriders(&mut self, key: &str) {
        let open = !self.lists_overriders(key);
        self.settings.overriders = open.then(|| key.to_owned());
    }

    /// Every project listed takes over a setting again that it had for itself. Only on this server,
    /// whose projects were listed.
    pub(crate) fn clear_overriders(&mut self, key: &str) {
        if key == ACCESS && self.access_closed() {
            return;
        }
        let settings = self.held_settings().into_owned();
        self.settings.overriders = None;
        for project in preferences::overriders(&settings, key) {
            let payload = preferences::take_over(&self.machine_settings(), project, key);
            self.send_project_entry(project, payload);
        }
    }

    #[must_use]
    pub fn settings_problem(&self) -> Option<&str> {
        self.settings.problem.as_deref()
    }

    /// Why a change of the settings page was not made.
    pub(super) fn settings_failed(&mut self, why: String) {
        self.settings.problem = Some(why);
    }

    /// Before a change is sent: what the last one could not do is no longer said.
    pub(super) fn settings_trying(&mut self) {
        self.settings.problem = None;
    }

    /// The shown provider is gone.
    pub(super) fn forget_provider(&mut self) {
        self.settings.provider = None;
    }

    #[must_use]
    pub fn server_config(&self) -> &Config {
        &self.settings.config
    }

    /// Takes what this device kept of the server's configuration.
    pub(super) fn keep_drawn_config(&mut self, config: Value) {
        let mut kept = Config::default();
        kept.apply(&json!({"type": "snapshot", "config": config}));
        self.settings.kept = Some(Box::new(Kept {
            catalog: kept.catalog(),
            reading: Reading::read(kept.value()),
            config: kept,
        }));
    }

    pub(super) fn no_kept_config(&mut self) {
        self.settings.nothing_kept = true;
    }

    /// The very first start with this server: its configuration is on its way, and none of it was
    /// kept. What needs it is left empty in its place until then, as a guess would be corrected in
    /// front of the person. Not once the server cannot be reached: a guess is better than nothing.
    #[must_use]
    pub(crate) fn config_to_come(&self) -> bool {
        self.first_time() && !self.settings.config.loaded() && self.settings.kept.is_none()
    }

    /// The same of the list, before which nobody knows which thread is opened, if any, and whether
    /// the details card stands beside it: the message field, which takes nothing yet, would jump.
    #[must_use]
    pub(crate) fn list_to_come(&self) -> bool {
        self.first_time() && !self.view.shell.loaded && self.thread_id().is_none()
    }

    fn first_time(&self) -> bool {
        self.settings.nothing_kept && self.first_attempt()
    }

    fn first_attempt(&self) -> bool {
        use talia_native_client::connection::State::{Connected, Connecting};
        matches!(
            self.view.connection,
            Connecting { failures: 0 } | Connected { failures: 0 }
        )
    }

    /// A server that is connected and does not say them in time: what is known is shown after all.
    /// True when that is so from now on.
    pub(super) fn config_wait_tick(&mut self, now: Millis) -> bool {
        use talia_native_client::connection::State::Connected;
        // For good: a device that waits for approval, and "Retry now", come back to an attempt
        // without failures, and what was shown in between would go again.
        self.settings.nothing_kept &= self.first_attempt();
        let to_come = self.config_to_come() || self.list_to_come();
        if !to_come || !matches!(self.view.connection, Connected { .. }) {
            self.settings.empty_until = None;
            return false;
        }
        let until = *self.settings.empty_until.get_or_insert(now + CONFIG_WAIT);
        let over = now >= until;
        if over {
            self.settings.nothing_kept = false;
            self.settings.empty_until = None;
        }
        over
    }

    /// For tests, as the rest of it is for what is drawn.
    #[doc(hidden)]
    pub fn waits_for_config(&self) -> bool {
        self.config_to_come()
    }

    pub(super) fn config_wait_ends_at(&self) -> Option<Millis> {
        self.settings.empty_until
    }

    /// The kind of machine for its sign; none while that is to come.
    pub(crate) fn drawn_machine(&self) -> Option<Machine> {
        (!self.config_to_come()).then(|| self.drawn_config().machine())
    }

    fn kept_config(&self) -> Option<&Kept> {
        { self.settings.kept.as_deref() }.filter(|_| !self.settings.config.loaded())
    }

    /// Whether the models and the limits on the screen are what this device kept.
    pub(crate) fn draws_kept(&self) -> bool {
        self.kept_config().is_some()
    }

    /// The configuration for the signs and the groups of the lists: until the server has spoken,
    /// what this device kept of it, so that no row changes when it does. The kept one has nothing
    /// else, and nothing may be asked or allowed by it.
    #[must_use]
    pub fn drawn_config(&self) -> &Config {
        self.kept_config()
            .map_or(&self.settings.config, |it| &it.config)
    }

    /// The accounts for their signs, as [`Self::drawn_config`].
    pub(crate) fn drawn_accounts(&self) -> &ModelList {
        &self.drawn_catalog().list
    }

    /// The models for the words of a button, as [`Self::drawn_config`]. What is chosen or sent
    /// goes by [`Self::catalog`].
    pub(crate) fn drawn_catalog(&self) -> &Catalog {
        self.kept_config().map_or(self.catalog(), |it| &it.catalog)
    }

    /// Whether the lists have this server's threads in their groups.
    pub(crate) fn draws_groups(&self) -> bool {
        thread_groups::enabled(self.drawn_config().value())
    }

    #[must_use]
    pub fn shown_provider(&self) -> Option<&str> {
        self.settings.provider.as_deref()
    }

    pub fn show_provider(&mut self, instance: &str) {
        // Still the card of the provider that goes.
        self.commit_typed_secrets();
        self.settings.provider = Some(instance.to_owned());
        self.sync_sign_in();
        self.sync_providers();
        self.sync_codex_setup();
    }

    /// Back from a provider to the list of them.
    pub fn leave_provider(&mut self) {
        if self.settings.provider.is_none() {
            return;
        }
        self.commit_typed();
        self.settings.provider = None;
        self.settings.problem = None;
        // A sign-in that was to follow an account just added does not come up over another one.
        self.providers.sign_in_next = None;
        self.sync_sign_in();
        self.sync_providers();
        self.sync_codex_setup();
    }

    /// The provider that is open, while the server has it.
    #[must_use]
    pub fn picked_provider(&self) -> Option<String> {
        let shown = self.shown_provider()?;
        let mut all = settings::providers(&self.settings.config).into_iter();
        all.find(|one| one.instance == shown)
            .map(|one| one.instance)
    }

    /// Takes the settings a change answered with.
    pub(crate) fn settings_saved(&mut self, settings: Value) {
        if self.settings.config.saved(settings) {
            self.settings.reread();
            // The favourites of the model list are settings.
            if self.settings.config.value()["providers"].is_array() {
                self.view.catalog = Arc::new(self.settings.config.catalog());
            }
            self.aim_drafts();
            self.sync_tools();
            // A host that was turned off is left for the next one.
            if self.publish.dialog.is_some() {
                self.publish_settle();
            }
            self.sync_secrets_page();
            self.trackers_follow_settings();
            self.follow_action_form();
        }
    }

    /// Changes settings of the server; the web app hears of it from the server.
    pub fn change_settings(&mut self, payload: Value) {
        self.change_settings_then(payload, |_| {});
    }

    /// The same, and `answered` hears that the server has spoken.
    pub(super) fn change_settings_then(
        &mut self,
        payload: Value,
        answered: impl FnOnce(&mut Self) + 'static,
    ) {
        self.settings.problem = None;
        let call = Call::change(settings::UPDATE, payload);
        self.everywhere.saving += 1;
        self.call(call, |main, answer| {
            main.everywhere.saving -= 1;
            answered(main);
            match answer {
                Ok(settings) => main.settings_saved(settings),
                Err(refusal) => main.settings.problem = Some(refusal.text),
            }
            // A field whose value was refused shows again what holds. Only now: before the answer's
            // settings are in, a field would be filled with what held before the change.
            main.sync_fields();
            main.fill_upkeep();
        });
    }

    /// As [`Self::change_settings`], for a press outside the settings page: why it was not made
    /// stands over the message field.
    pub(crate) fn change_settings_or_say(&mut self, payload: Value) {
        let call = Call::change(settings::UPDATE, payload);
        self.call(call, |main, answer| match answer {
            Ok(settings) => main.settings_saved(settings),
            Err(refusal) => {
                main.notice = Some(format!("Not saved. {}", commits::refusal_words(&refusal)));
            }
        });
    }

    pub(super) fn clear_settings_problem(&mut self) {
        self.settings.problem = None;
    }

    /// Follows the server's configuration from now on: every new connection asks again.
    pub fn watch_config(&mut self) {
        let mut asked = settings::subscribe();
        if self.publishes_themes() {
            asked["environmentThemes"] = true.into();
        }
        let follow = Follow::always(settings::SUBSCRIBE, asked);
        self.follow(follow, |main, news| {
            match news {
                News::Values(events) => {
                    for event in &events {
                        main.configured(event);
                    }
                }
                // An older server that does not say it: nothing is waited for.
                News::Ended(_) => main.settings.nothing_kept = false,
                News::Again => {}
            }
        });
    }

    /// Takes one item of the configuration's stream. Scenes and tests give their own.
    pub fn configured(&mut self, event: &Value) {
        self.heard_themes(event);
        if event["type"] == "snapshot" {
            self.access_extras_heard();
            self.approval_heard();
            // Also when nothing of it is new: the connection is.
            self.check_connect_devices();
            self.issues_reconnected();
        }
        let before = self.settings.config.value()["environment"]["label"]
            .as_str()
            .map(str::to_owned);
        let is_new = self.settings.config.apply(event);
        if self.settings.config.loaded() {
            self.settings.kept = None;
        }
        if is_new {
            self.config_is_new();
            self.settings.reread();
            self.heard_name(before);
            // The card offers to allow usage access only to a session that may.
            let mut accounts = self.settings.reading.accounts.iter();
            if accounts.any(|one| one.limits.as_ref().is_some_and(|one| one.needs_access)) {
                self.check_session();
            }
            // The made-up configurations of scenes may have no providers; a server's always has.
            if self.settings.config.value()["providers"].is_array() {
                self.view.catalog = Arc::new(self.settings.config.catalog());
            }
            // Also when only the providers changed: a thread that is begun before the server has
            // looked at them has no model until then.
            self.aim_drafts();
            if self.settings.config.value()["settings"].is_object() {
                self.every_pane(|main| {
                    let waited = main.notice.as_deref() == Some(super::threads::ACCESS_UNKNOWN);
                    main.notice.take_if(|_| waited);
                });
            }
            self.sync_fields();
            self.sync_sign_in();
            // What a provider can do decides which messages have the button to edit them, and which
            // of their words are the names of skills.
            if self.held().is_some() {
                self.refold();
            }
            self.each_pane(Self::refold);
            self.watch_voice();
            self.sync_providers();
            self.sync_codex_setup();
            // Before the browser asks for its tabs.
            self.report_browser_settings();
            self.sync_browser();
            self.sync_updates();
            // It says whether the list leaves threads out, and may come after the list.
            self.read_families();
            // And whether it reads issues, which an answer's link to Linear needs.
            self.each_pane(Self::follow_links);
            self.fill_upkeep();
            self.reseed_forge_source();
            self.usage_settings_arrived();
            self.sync_tools();
            self.sync_secrets_page();
            self.trackers_follow_settings();
            self.warn_of_keybindings();
            self.warn_of_freeze();
            if event["type"] == "snapshot" {
                self.check_move_session();
                self.check_publish_session();
                // A new connection: an open page of links asks again.
                self.recheck_session();
                self.links_opened();
            }
            // A host that was turned off is left for the next one.
            if self.publish.dialog.is_some() {
                self.publish_settle();
            }
            self.follow_action_form();
            self.sync_forget();
        }
    }

    /// A whole configuration at once, for scenes and tests.
    pub fn set_config(&mut self, config: &Value) {
        self.configured(&json!({ "version": 1, "type": "snapshot", "config": config }));
    }

    /// The session and week rows of the open thread's card: of its login alone.
    #[must_use]
    pub fn limits_details(&self, now: Millis) -> Option<Details> {
        if !self.settings.config.loaded() {
            return None;
        }
        let (instance, model) = self.usage_account()?;
        limits::details(
            &self.settings.reading,
            self.settings.config.value(),
            &instance,
            model.as_deref(),
            now,
            self.limits_checks(false),
        )
    }

    /// The same as this device kept them, until the server has spoken, and when they were read.
    #[must_use]
    pub fn limits_kept(&self, now: Millis) -> Option<(Details, Millis)> {
        let kept = self.kept_config()?;
        let row = self.thread_row()?;
        let own = if row.provider.is_empty() {
            &row.selection.instance_id
        } else {
            &row.provider
        };
        let chosen = self.selection_of(row);
        // Whose limits count where another account was chosen is not known yet.
        let account = { kept.reading.account(own) }
            .filter(|one| one.enabled && one.available && chosen.instance_id == *own)?;
        let read = account.limits.as_ref()?.checked_at;
        let mut details = limits::details(
            &kept.reading,
            kept.config.value(),
            own,
            Some(&chosen.model),
            now,
            Checks::default(),
        )?;
        // How fast it is spent cannot be said of numbers that are not of now.
        for row in details.groups.iter_mut().flat_map(|group| &mut group.rows) {
            row.ahead = false;
            (row.pace, row.runs_out) = (None, None);
        }
        Some((details, read))
    }

    /// Whether the card can offer to allow this thread's login its usage access: the Usage page
    /// then asks.
    #[must_use]
    pub fn may_set_up_usage(&self) -> bool {
        let config = self.settings.config.value();
        self.may_manage_providers()
            && self.usage_account().is_some_and(|(instance, _)| {
                talia_native_client::usage::still_asked(config, &instance)
            })
    }

    /// What is known of this server's limits, once it said anything.
    pub(super) fn limits_read(&self) -> Option<(&Reading, &Value, Checks)> {
        let config = &self.settings.config;
        { config.loaded() }.then(|| {
            (
                &self.settings.reading,
                config.value(),
                self.limits_checks(false),
            )
        })
    }
}
