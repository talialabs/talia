//! Cleaning up and finding faults: the state of the pages Worktrees and Maintenance, and what
//! changes it. Every rule is a setting of the server. It is shown as last sent, so that a second
//! press undoes the first, and a change that is refused is taken back.

use std::borrow::Cow;
use std::time::Duration;

use rune::TextEdit;
use serde_json::{Value, json};
use talia_native_client::everywhere::Change;
use talia_native_client::upkeep::background::Interval;
use talia_native_client::upkeep::{self, Age, Flag, Keep, Mode, Naming, Report, Rules};
use talia_native_client::{Call, Follow, NOT_REACHED, News, Refusal};
use talia_native_client::{preferences, settings};

use super::Main;
use super::notices::Notice;
use super::settings::{Choice, Page};

mod background;
mod database;
pub mod diagnostics;

/// A run goes through every worktree and waits for git.
const LONGEST_RUN: Duration = Duration::from_secs(10 * 60);
/// Seconds after the question came up in which its "Delete now" does not answer: the second press of
/// a double click on the button that opened it must not.
const DOUBLE_CLICK: f64 = 0.5;

/// A text of the pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Location,
    Prefix,
    Instructions,
    Days(Age),
    /// Seconds of an interval of background activity.
    Interval(Interval),
}

impl Field {
    const ALL: [Self; 11] = [
        Self::Location,
        Self::Prefix,
        Self::Instructions,
        Self::Days(Age::Inactive),
        Self::Days(Age::Settled),
        Self::Days(Age::Artifacts),
        Self::Days(Age::Logs),
        Self::Interval(Interval::GitFetch),
        Self::Interval(Interval::ProviderHealth),
        Self::Interval(Interval::HostActive),
        Self::Interval(Interval::HostIdle),
    ];

    fn at(self) -> usize {
        Self::ALL.iter().position(|one| *one == self).unwrap_or(0)
    }
}

#[derive(Default)]
struct Draft {
    text: TextEdit,
    /// Typed in since the server's value was last put into it.
    typed: bool,
}

/// The question before a run.
struct Asked {
    /// When it was first drawn, or last changed.
    shown: Option<f64>,
    /// The rules it was asked about.
    rules: [Value; 3],
    /// They changed while it was up.
    changed: bool,
}

/// The keys of the settings a run goes by.
const RUN_KEYS: [&str; 3] = [
    "storageCleanup",
    "worktreeCleanup",
    "projectSettingsOverrides",
];

/// The key of the row of an age.
pub(crate) fn age_key(age: Age) -> String {
    match age {
        Age::Inactive | Age::Settled => age.key().to_owned(),
        Age::Artifacts | Age::Logs => format!("storageCleanup.{}", age.key()),
    }
}

/// What of the settings a run goes by.
fn run_rules(settings: &Value) -> [Value; 3] {
    RUN_KEYS.map(|key| settings[key].clone())
}

/// The settings with a change that was sent and not answered yet.
fn apply(settings: &mut Value, patch: &Value) {
    for (key, value) in patch.as_object().into_iter().flatten() {
        match value.as_object() {
            Some(rules) if key == "storageCleanup" => {
                for (one, value) in rules {
                    settings[key.as_str()][one.as_str()] = value.clone();
                }
            }
            _ => settings[key.as_str()] = value.clone(),
        }
    }
}

/// How a refused change is headed: a connection that broke may have taken it along.
fn not_saved(refusal: &Refusal) -> &'static str {
    if maybe_done(refusal) {
        "Setting may not be saved"
    } else {
        "Setting not saved"
    }
}

fn maybe_done(refusal: &Refusal) -> bool {
    refusal.tag == NOT_REACHED && !refusal.never_sent()
}

/// What this connection is known to be allowed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Session {
    #[default]
    Asking,
    Read,
    Lost,
}

#[derive(Default)]
pub struct State {
    drafts: [Draft; 11],
    /// The changes on their way, oldest first: number and payload.
    sent: Vec<(u64, Value)>,
    saves: u64,
    session: Session,
    diagnostics: diagnostics::State,
    database: database::State,
    /// The session may maintain the machine.
    may_maintain: bool,
    /// The dialog of the background activity's intervals is open.
    background: bool,
    /// The fold of the rarer rows of "Creation" is open.
    creation: bool,
    /// "Custom" was chosen for these, whatever their saved age is.
    custom: Vec<Age>,
    /// "Custom" was just picked for this one: its field takes the keyboard as it appears. A field
    /// that stands for a saved age does not.
    asked: Option<Age>,
    /// The fold of the rarer rules is open.
    advanced: bool,
    /// The list of what the last run did is open.
    last_run: bool,
    following: Option<u64>,
    report: Option<Report>,
    /// Nothing has come of the report's stream yet.
    loading: bool,
    lost: bool,
    /// The session may run the cleanup.
    may_run: bool,
    running: bool,
    asking: Option<Asked>,
}

impl Main {
    /// Whether the server says that it can do `what`.
    #[must_use]
    pub fn can_clean(&self, what: &str) -> bool {
        self.server_config().value()["environment"]["capabilities"][what] == true
    }

    /// What the server calls its machine.
    #[must_use]
    pub fn machine_name(&self) -> &str {
        let label = &self.server_config().value()["environment"]["label"];
        label.as_str().unwrap_or("this machine")
    }

    /// The server's settings as they will be once it has taken what is on its way: what a run goes
    /// by.
    #[must_use]
    pub fn machine_settings(&self) -> Cow<'_, Value> {
        let held = self.held_settings();
        if self.upkeep.sent.is_empty() {
            return held;
        }
        let mut settings = held.into_owned();
        for (_, payload) in &self.upkeep.sent {
            apply(&mut settings, &payload["patch"]);
        }
        Cow::Owned(settings)
    }

    /// The settings as they hold for what the page is about: all projects, or one.
    #[must_use]
    pub fn upkeep_settings(&self) -> Cow<'_, Value> {
        let all = self.machine_settings();
        match self.settings_scope() {
            Some(project) => Cow::Owned(preferences::effective(&all, Some(project))),
            None => all,
        }
    }

    /// What the project the page is about says of the cleanup; none when the page is about all.
    #[must_use]
    pub fn cleanup_mode(&self) -> Option<Mode> {
        let project = self.settings_scope()?;
        Some(Mode::of(&self.machine_settings(), project))
    }

    pub fn set_cleanup_mode(&mut self, mode: Mode) {
        let same = self.differs_on("worktreeCleanup").is_none();
        if self.cleanup_mode().is_none_or(|now| now == mode && same) {
            return;
        }
        match mode {
            Mode::Inherit => self.inherit("worktreeCleanup"),
            Mode::Off => self.change_scoped("worktreeCleanup", json!({"mode": "off"})),
            Mode::Custom => self.change_project(Change::OwnRules),
        }
    }

    /// Saves a setting for what the page is about.
    fn save_for_page(&mut self, key: &str, value: Value) {
        if self.settings_scope().is_some() && preferences::scoped(key) {
            self.change_scoped(key, value);
        } else {
            self.save_upkeep(settings::patch(key, value));
        }
    }

    /// Saves a rule of the cleanup for what the page is about.
    fn save_rule(&mut self, key: &str, value: Value) {
        let of_project = self.settings_scope().is_some() && upkeep::rule_of_worktrees(key);
        let key = key.to_owned();
        let change = Change::Rule { key, value };
        if of_project {
            self.change_project(change);
        } else {
            let payload = change.payload(&self.machine_settings(), None);
            self.share_for_all(change);
            self.send_upkeep(payload);
        }
    }

    /// The page is about another project: nothing typed or asked goes over to it.
    pub(super) fn upkeep_scope_changed(&mut self) {
        for draft in &mut self.upkeep.drafts {
            draft.typed = false;
        }
        self.upkeep.custom.clear();
        self.upkeep.asking = None;
        self.fill_upkeep();
    }

    /// Saves every field that holds something typed.
    pub(super) fn commit_upkeep(&mut self) {
        for field in Field::ALL {
            self.upkeep_commit(field);
        }
    }

    /// Takes every question of these pages down: the window is to show another machine.
    pub(super) fn drop_upkeep_questions(&mut self) {
        self.upkeep.asking = None;
        self.keep_database();
        self.send_no_signal();
    }

    #[must_use]
    pub fn cleanup_rules(&self) -> Rules {
        Rules::read(&self.upkeep_settings())
    }

    #[must_use]
    pub fn naming(&self) -> Naming {
        let settings = self.upkeep_settings();
        let word = settings["branchNamingMode"].as_str();
        word.and_then(Naming::read).unwrap_or_default()
    }

    /// What a field holds when nobody is typing in it.
    fn saved_text(&self, field: Field) -> String {
        let settings = self.upkeep_settings();
        let word = |key: &str, unset: &str| settings[key].as_str().unwrap_or(unset).to_owned();
        match field {
            Field::Location => word("worktreesDirectory", ""),
            Field::Prefix => word("branchNamePrefix", upkeep::PREFIX),
            Field::Instructions => word("branchNameInstructions", ""),
            Field::Days(age) => {
                let days = self.cleanup_rules().age(age);
                days.unwrap_or(upkeep::CUSTOM_DAYS).to_string()
            }
            Field::Interval(interval) => self.background_activity().seconds(interval).to_string(),
        }
    }

    /// Puts the server's values into every field nobody has typed in.
    pub(super) fn fill_upkeep(&mut self) {
        // A project without rules of its own has no fields of age. A number typed before another
        // client took them away is dropped: saved later, it would give the project rules again.
        if self.cleanup_mode().is_some_and(|mode| mode != Mode::Custom) {
            for age in [Age::Inactive, Age::Settled] {
                self.upkeep.drafts[Field::Days(age).at()].typed = false;
            }
        }
        for field in Field::ALL {
            if self.upkeep.drafts[field.at()].typed {
                continue;
            }
            let saved = self.saved_text(field);
            let draft = &mut self.upkeep.drafts[field.at()];
            if draft.text.text != saved {
                draft.text.replace_text(saved);
            }
        }
    }

    #[must_use]
    pub fn upkeep_field(&self, field: Field) -> &TextEdit {
        &self.upkeep.drafts[field.at()].text
    }

    pub fn upkeep_field_mut(&mut self, field: Field) -> &mut TextEdit {
        &mut self.upkeep.drafts[field.at()].text
    }

    pub fn upkeep_typed(&mut self, field: Field) {
        self.upkeep.drafts[field.at()].typed = true;
    }

    /// The same of any field.
    pub(super) fn has_typed_upkeep(&self) -> bool {
        self.upkeep.drafts.iter().any(|draft| draft.typed)
    }

    /// Whether something is typed that is not saved.
    #[must_use]
    pub fn has_typed(&self, field: Field) -> bool {
        self.upkeep.drafts[field.at()].typed
    }

    /// Takes back what was typed.
    pub fn upkeep_discard(&mut self, field: Field) {
        self.upkeep.drafts[field.at()].typed = false;
        self.fill_upkeep();
    }

    /// The field is left, or Return was pressed in it: what was typed is saved.
    pub fn upkeep_commit(&mut self, field: Field) {
        if !std::mem::take(&mut self.upkeep.drafts[field.at()].typed) {
            return;
        }
        let typed = self.upkeep.drafts[field.at()].text.text.clone();
        let key = match field {
            Field::Interval(interval) => {
                match typed.trim().parse::<u64>() {
                    Ok(seconds) => self.set_background_interval(interval, seconds),
                    Err(_) => self.fill_upkeep(),
                }
                return;
            }
            Field::Location => "worktreesDirectory",
            Field::Prefix => "branchNamePrefix",
            Field::Instructions => "branchNameInstructions",
            Field::Days(age) => {
                match age.typed(&typed) {
                    // The number that stands there already goes nowhere, also where another server
                    // has none: it would delete at once.
                    Some(days) if self.cleanup_rules().age(age) != Some(days) => {
                        self.save_rule(age.key(), json!(days));
                    }
                    // Not a number of days that there can be.
                    _ => self.fill_upkeep(),
                }
                return;
            }
        };
        let value = typed.trim();
        if value == self.saved_text(field) && !self.is_mixed(key) {
            self.fill_upkeep();
        } else {
            self.save_for_page(key, json!(value));
        }
    }

    /// Sends what was typed in the fields of the pages: they go. Days are not among them, for they
    /// decide what is deleted: only Return and leaving their row save them.
    pub(super) fn commit_upkeep_fields(&mut self) {
        for field in Field::ALL {
            if !matches!(field, Field::Days(_)) {
                self.upkeep_commit(field);
            }
        }
    }

    /// Return in a field of days saves what was typed there. While there is no rule it saves the
    /// number shown, typed or not; where there is one, an untyped field only repeats it, and saving
    /// that could bring back an older number.
    pub fn submit_days(&mut self, age: Age) {
        if self.cleanup_rules().age(age).is_none() {
            self.upkeep.drafts[Field::Days(age).at()].typed = true;
        }
        self.upkeep_commit(Field::Days(age));
    }

    /// The focus has left the row of an age, whose list is `choice`.
    pub fn leave_age_row(&mut self, age: Age, choice: Choice) {
        // The list is part of the row, though it is drawn over the page.
        if self.choosing() == Some(choice) {
            return;
        }
        if self.upkeep.drafts[Field::Days(age).at()].typed {
            self.upkeep_commit(Field::Days(age));
        } else if self.cleanup_rules().age(age).is_none() {
            // "Custom" with no number is no rule.
            self.upkeep.custom.retain(|one| *one != age);
        }
    }

    /// A change of the settings, with what came of it.
    fn save_settings(
        &mut self,
        payload: Value,
        then: impl FnOnce(&mut Self, Option<&Refusal>) + 'static,
    ) {
        let call = Call::change(settings::UPDATE, payload);
        self.everywhere.saving += 1;
        self.call(call, |main, answer| {
            main.everywhere.saving -= 1;
            match answer {
                Ok(settings) => {
                    main.settings_saved(settings);
                    then(main, None);
                }
                Err(refusal) => then(main, Some(&refusal)),
            }
        });
    }

    /// Saves settings for all projects.
    fn save_upkeep(&mut self, payload: Value) {
        self.share_for_all(Change::Patch(payload.clone()));
        self.send_upkeep(payload);
    }

    /// Counts a change as made until the server has answered.
    pub(super) fn hold_upkeep(&mut self, payload: &Value) -> u64 {
        self.upkeep.saves += 1;
        let number = self.upkeep.saves;
        self.upkeep.sent.push((number, payload.clone()));
        number
    }

    pub(super) fn release_upkeep(&mut self, number: u64) {
        self.upkeep.sent.retain(|(one, _)| *one != number);
    }

    fn send_upkeep(&mut self, payload: Value) {
        let number = self.hold_upkeep(&payload);
        self.save_settings(payload, move |main, refused| {
            main.release_upkeep(number);
            if let Some(refusal) = refused {
                let notice = Notice::error(not_saved(refusal)).text(refusal.text.clone());
                main.notify(notice);
            }
            main.fill_upkeep();
        });
        self.fill_upkeep();
    }

    pub fn set_cleanup_flag(&mut self, flag: Flag, on: bool) {
        self.save_rule(flag.key(), json!(on));
    }

    pub fn set_worktree_keep(&mut self, keep: Keep) {
        self.save_rule("worktreeKeepWhen", json!(keep.word()));
    }

    /// Whether the field of a custom age stands beside its list.
    #[must_use]
    pub fn custom_age(&self, age: Age) -> bool {
        let saved = self.cleanup_rules().age(age);
        self.upkeep.custom.contains(&age)
            || saved.is_some_and(|days| !upkeep::PRESETS.contains(&days))
    }

    /// Whether the field of this age is the one just asked for.
    #[must_use]
    pub fn age_asked(&self, age: Age) -> bool {
        self.upkeep.asked == Some(age)
    }

    pub fn age_field_shown(&mut self) {
        self.upkeep.asked = None;
    }

    /// One of the list of an age: `off`, `custom` or a number of days.
    pub fn choose_age(&mut self, age: Age, chosen: &str) {
        let saved = self.cleanup_rules().age(age);
        let shown = self.custom_age(age);
        let mixed = self.is_mixed(&age_key(age));
        self.upkeep.custom.retain(|one| *one != age);
        self.upkeep.drafts[Field::Days(age).at()].typed = false;
        self.upkeep.asked = None;
        match chosen {
            // Nothing is saved until a number is.
            "custom" => {
                self.upkeep.custom.push(age);
                self.upkeep.asked = (!shown).then_some(age);
            }
            "off" if saved.is_some() || mixed => {
                self.save_rule(age.key(), Value::Null);
            }
            days => {
                let days = days.parse::<u32>().ok();
                if days.is_some() && (days != saved || mixed) {
                    self.save_rule(age.key(), json!(days));
                }
            }
        }
        self.fill_upkeep();
    }

    pub fn set_branch_naming(&mut self, naming: Naming) {
        self.save_for_page("branchNamingMode", json!(naming.word()));
    }

    pub fn reset_setting_of_upkeep(&mut self, key: &str, value: &str) {
        for field in [Field::Location, Field::Prefix, Field::Instructions] {
            self.upkeep.drafts[field.at()].typed = false;
        }
        self.save_for_page(key, json!(value));
    }

    #[must_use]
    pub fn advanced_open(&self) -> bool {
        // A search can lead into the fold.
        self.upkeep.advanced || self.marked_setting() == Some("storage-worktree-keep-when")
    }

    pub fn toggle_advanced(&mut self) {
        self.upkeep.advanced = !self.advanced_open();
        self.unmark_setting();
    }

    #[must_use]
    pub fn creation_open(&self) -> bool {
        // A search can lead into the fold.
        self.upkeep.creation || self.marked_setting() == Some("worktree-submodules")
    }

    pub fn toggle_creation(&mut self) {
        self.upkeep.creation = !self.creation_open();
        self.unmark_setting();
    }

    pub fn set_start_from_remote(&mut self, on: bool) {
        self.save_for_page("newWorktreesStartFromOrigin", json!(on));
    }

    /// Whether the server looks for newer versions of the agents' programs.
    pub fn set_checks_providers(&mut self, on: bool) {
        self.save_upkeep(settings::patch("enableProviderUpdateChecks", json!(on)));
    }

    /// Whether threads that were interrupted go on after an update, a crash or a restart.
    pub fn set_continues_threads(&mut self, on: bool) {
        self.save_for_page("continueThreadsAfterServerUpdate", json!(on));
    }

    /// `recursive`, `top-level` or `none`; null takes it back to what a project's file says.
    pub fn set_submodules(&mut self, value: Value) {
        self.save_for_page("worktreeSubmodules", value);
    }

    #[must_use]
    pub fn last_run_open(&self) -> bool {
        self.upkeep.last_run
    }

    pub fn toggle_last_run(&mut self) {
        self.upkeep.last_run = !self.upkeep.last_run;
    }

    #[must_use]
    pub fn cleanup_report(&self) -> Option<&Report> {
        self.upkeep.report.as_ref()
    }

    /// Whether the last run is still asked for, or could not be.
    #[must_use]
    pub fn cleanup_report_state(&self) -> (bool, bool) {
        (self.upkeep.loading, self.upkeep.lost)
    }

    #[must_use]
    pub fn cleaning(&self) -> bool {
        self.upkeep.running
    }

    /// Whether "Delete now" can be pressed.
    #[must_use]
    pub fn may_delete_now(&self) -> bool {
        !self.upkeep.running
            && self.upkeep.may_run
            && !self.rules_on_their_way()
            && upkeep::any_rule(&self.machine_settings())
    }

    /// Whether a change of what a run goes by is not answered yet: the server may still delete by
    /// the old rules.
    fn rules_on_their_way(&self) -> bool {
        self.project_entries_on_their_way() || { self.upkeep.sent.iter() }.any(|(_, payload)| {
            RUN_KEYS
                .iter()
                .any(|key| payload["patch"].get(key).is_some())
        })
    }

    /// Why "Delete now" is grey although there is a rule.
    #[must_use]
    pub fn why_not_delete(&self) -> Option<&'static str> {
        match self.upkeep.session {
            _ if self.upkeep.may_run => self.rules_on_their_way().then_some("Saving the rules…"),
            Session::Asking => Some("Checking what this connection may do…"),
            Session::Read => Some("This connection does not have permission to run it."),
            Session::Lost => Some("Could not check whether this connection may run it."),
        }
    }

    /// Whether the session may change settings.
    #[must_use]
    pub fn upkeep_may_write(&self) -> bool {
        self.upkeep.may_run
    }

    /// Scenes and tests say it without a server.
    pub fn set_may_run_cleanup(&mut self, may: bool) {
        self.upkeep.may_run = may;
        self.upkeep.session = Session::Read;
    }

    /// One value of the report's stream. Scenes give their own.
    pub fn set_cleanup_report(&mut self, value: &Value) {
        self.upkeep.report = Report::read(value);
        self.upkeep.loading = false;
        self.upkeep.lost = false;
    }

    #[must_use]
    pub fn asking_cleanup(&self) -> bool {
        self.upkeep.asking.is_some()
    }

    /// Whether the rules changed while the question was up.
    #[must_use]
    pub fn cleanup_question_changed(&self) -> bool {
        self.upkeep.asking.as_ref().is_some_and(|one| one.changed)
    }

    /// "Delete now" was pressed: it is asked first.
    pub fn ask_delete_now(&mut self) {
        if self.may_delete_now() {
            self.upkeep.asking = Some(Asked {
                shown: None,
                rules: run_rules(&self.machine_settings()),
                changed: false,
            });
        }
    }

    /// The question is on the screen.
    pub fn cleanup_question_shown(&mut self, clock: f64) {
        if let Some(asked) = &mut self.upkeep.asking {
            asked.shown.get_or_insert(clock);
        }
    }

    pub fn keep_everything(&mut self) {
        self.upkeep.asking = None;
    }

    /// "Delete now" of the question, pressed at `clock`.
    pub fn confirm_delete_now(&mut self, clock: f64, double_click: f64) {
        let shown = self.upkeep.asking.as_ref().and_then(|one| one.shown);
        if shown.is_none_or(|shown| clock - shown < double_click.max(DOUBLE_CLICK)) {
            return;
        }
        // The question stays up until the server has the rules it names.
        if self.rules_on_their_way() {
            return;
        }
        if !self.may_delete_now() {
            self.upkeep.asking = None;
            return;
        }
        let rules = run_rules(&self.machine_settings());
        if let Some(asked) = &mut self.upkeep.asking
            && asked.rules != rules
        {
            // Asked again, about what would go now.
            asked.rules = rules;
            asked.shown = Some(clock);
            asked.changed = true;
            return;
        }
        self.upkeep.asking = None;
        self.upkeep.running = true;
        let call = Call::change(upkeep::RUN, upkeep::nothing()).within(LONGEST_RUN);
        self.call(call, |main, answer| {
            main.upkeep.running = false;
            let machine = main.machine_name().to_owned();
            match answer {
                Ok(report) => {
                    main.set_cleanup_report(&report);
                    let Some(report) = main.cleanup_report() else {
                        return;
                    };
                    let notice = match report.first_failure() {
                        Some(why) => {
                            Notice::error(format!("Cleanup failed on {machine}")).text(why)
                        }
                        None => Notice::success("Cleanup finished").text(report.counts_words()),
                    };
                    main.notify(notice);
                }
                Err(refusal) => {
                    let title = if maybe_done(&refusal) {
                        format!("Cleanup may have run on {machine}")
                    } else {
                        format!("Could not run cleanup on {machine}")
                    };
                    main.notify(Notice::error(title).text(refusal.text));
                }
            }
        });
    }

    /// Called when a page of the settings is opened or left.
    pub(super) fn sync_upkeep(&mut self) {
        let page = self.own_settings_page();
        // Leaving a page takes back what was typed and not saved, as the web app does.
        for draft in &mut self.upkeep.drafts {
            draft.typed = false;
        }
        self.upkeep.custom.clear();
        self.upkeep.asking = None;
        self.upkeep.background = false;
        self.sync_diagnostics();
        self.sync_database();
        if matches!(
            page,
            Some(Page::Providers | Page::Worktrees | Page::Maintenance | Page::Diagnostics)
        ) {
            self.fill_upkeep();
        }
        if page == Some(Page::Providers) {
            self.check_session();
        }
        if page == Some(Page::Diagnostics) {
            self.fill_export();
        }
        let shown = page == Some(Page::Maintenance);
        if shown == self.upkeep.following.is_some() {
            return;
        }
        if let Some(number) = self.upkeep.following.take() {
            self.unfollow(number);
        }
        if !shown {
            return;
        }
        self.upkeep.loading = true;
        self.upkeep.lost = false;
        let follow = Follow::always(upkeep::REPORT, upkeep::nothing());
        let number = self.follow(follow, |main, news| match news {
            News::Again => {
                main.upkeep.lost = false;
                // A new connection may be allowed what the last could not be asked about.
                main.read_upkeep_session();
            }
            News::Values(values) => {
                if let Some(value) = values.last() {
                    main.set_cleanup_report(value);
                }
            }
            News::Ended(refusal) => {
                main.upkeep.loading = false;
                main.upkeep.lost = refusal.is_some();
            }
        });
        self.upkeep.following = Some(number);
        self.read_upkeep_session();
    }

    /// Whether this session may run the cleanup and save the export.
    fn read_upkeep_session(&mut self) {
        self.with_session(|main, session| {
            main.upkeep.session = match session {
                Some(_) => Session::Read,
                None => Session::Lost,
            };
            main.upkeep.may_run = session.as_ref().is_some_and(upkeep::may_run);
            main.upkeep.may_maintain = session.is_some_and(|one| {
                upkeep::grants(&one, "environment:maintain", "orchestration:operate")
            });
        });
    }
}
