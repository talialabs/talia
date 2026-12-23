//! Cleaning up and finding faults: the state of the pages Worktrees and Maintenance, and what
//! changes it. Every rule is a setting of the server and is shown as the server has it: a change
//! that is refused was never shown.

use std::time::Duration;

use rune::TextEdit;
use serde_json::{Value, json};
use talia_native_client::attached::Source;
use talia_native_client::settings;
use talia_native_client::upkeep::background::Interval;
use talia_native_client::upkeep::{self, Age, Flag, Keep, Naming, Report, Rules};
use talia_native_client::usage::SESSION;
use talia_native_client::{Call, Follow, News};

use super::Main;
use super::notices::Notice;
use super::settings::Page;

mod background;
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

#[derive(Default)]
pub struct State {
    drafts: [Draft; 11],
    diagnostics: diagnostics::State,
    /// The dialog of the background activity's intervals is open.
    background: bool,
    /// The fold of the rarer rows of "Creation" is open.
    creation: bool,
    /// "Custom" was chosen for these, whatever their saved age is.
    custom: Vec<Age>,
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
    /// The question before a run, and when it was first drawn.
    asking: Option<Option<f64>>,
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

    #[must_use]
    pub fn cleanup_rules(&self) -> Rules {
        Rules::read(self.server_config().settings())
    }

    #[must_use]
    pub fn naming(&self) -> Naming {
        let word = self.server_config().settings()["branchNamingMode"].as_str();
        word.and_then(Naming::read).unwrap_or_default()
    }

    /// What a field holds when nobody is typing in it.
    fn saved_text(&self, field: Field) -> String {
        let settings = self.server_config().settings();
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

    /// Whether something is typed that is not saved: Escape then takes it back instead of closing
    /// the page.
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
                    Some(days) if self.cleanup_rules().age(age) != Some(days) => {
                        self.save_upkeep(upkeep::storage(age.key(), json!(days)));
                    }
                    // Not a number of days that there can be.
                    _ => self.fill_upkeep(),
                }
                return;
            }
        };
        let value = typed.trim();
        if value == self.saved_text(field) {
            self.fill_upkeep();
        } else {
            self.save_upkeep(settings::patch(key, json!(value)));
        }
    }

    fn save_upkeep(&mut self, payload: Value) {
        self.change_settings_then(payload, |main, refused| {
            if let Some(why) = refused {
                main.notify(Notice::error("Setting not saved").text(why));
            }
            main.fill_upkeep();
        });
    }

    pub fn set_cleanup_flag(&mut self, flag: Flag, on: bool) {
        self.save_upkeep(upkeep::storage(flag.key(), json!(on)));
    }

    pub fn set_worktree_keep(&mut self, keep: Keep) {
        self.save_upkeep(upkeep::storage("worktreeKeepWhen", json!(keep.word())));
    }

    /// Whether the field of a custom age stands beside its list.
    #[must_use]
    pub fn custom_age(&self, age: Age) -> bool {
        let saved = self.cleanup_rules().age(age);
        self.upkeep.custom.contains(&age)
            || saved.is_some_and(|days| !upkeep::PRESETS.contains(&days))
    }

    /// One of the list of an age: `off`, `custom` or a number of days.
    pub fn choose_age(&mut self, age: Age, chosen: &str) {
        let saved = self.cleanup_rules().age(age);
        self.upkeep.custom.retain(|one| *one != age);
        self.upkeep.drafts[Field::Days(age).at()].typed = false;
        match chosen {
            // Nothing is saved until a number is.
            "custom" => self.upkeep.custom.push(age),
            "off" if saved.is_some() => {
                self.save_upkeep(upkeep::storage(age.key(), Value::Null));
            }
            days => {
                let days = days.parse::<u32>().ok();
                if days.is_some() && days != saved {
                    self.save_upkeep(upkeep::storage(age.key(), json!(days)));
                }
            }
        }
        self.fill_upkeep();
    }

    pub fn set_branch_naming(&mut self, naming: Naming) {
        self.save_upkeep(settings::patch("branchNamingMode", json!(naming.word())));
    }

    pub fn reset_setting_of_upkeep(&mut self, key: &str, value: &str) {
        for field in [Field::Location, Field::Prefix, Field::Instructions] {
            self.upkeep.drafts[field.at()].typed = false;
        }
        self.save_upkeep(settings::patch(key, json!(value)));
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
        self.save_upkeep(settings::patch("newWorktreesStartFromOrigin", json!(on)));
    }

    /// `recursive`, `top-level` or `none`; null takes it back to what a project's file says.
    pub fn set_submodules(&mut self, value: Value) {
        self.save_upkeep(settings::patch("worktreeSubmodules", value));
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
            && upkeep::any_rule(self.server_config().settings())
    }

    /// Whether the session may change settings.
    #[must_use]
    pub fn upkeep_may_write(&self) -> bool {
        self.upkeep.may_run
    }

    /// Scenes and tests say it without a server.
    pub fn set_may_run_cleanup(&mut self, may: bool) {
        self.upkeep.may_run = may;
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

    /// "Delete now" was pressed: it is asked first.
    pub fn ask_delete_now(&mut self) {
        if self.may_delete_now() {
            self.upkeep.asking = Some(None);
        }
    }

    /// The question is on the screen.
    pub fn cleanup_question_shown(&mut self, clock: f64) {
        if let Some(shown) = &mut self.upkeep.asking {
            shown.get_or_insert(clock);
        }
    }

    pub fn keep_everything(&mut self) {
        self.upkeep.asking = None;
    }

    /// "Delete now" of the question, pressed at `clock`.
    pub fn confirm_delete_now(&mut self, clock: f64, double_click: f64) {
        let shown = self.upkeep.asking.flatten();
        if shown.is_none_or(|shown| clock - shown < double_click.max(DOUBLE_CLICK)) {
            return;
        }
        self.upkeep.asking = None;
        if !self.may_delete_now() {
            return;
        }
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
                    let title = format!("Could not run cleanup on {machine}");
                    main.notify(Notice::error(title).text(refusal.text));
                }
            }
        });
    }

    /// Called when a page of the settings is opened or left.
    pub(super) fn sync_upkeep(&mut self) {
        let page = self.settings_page();
        // Leaving a page takes back what was typed and not saved, as the web app does.
        for draft in &mut self.upkeep.drafts {
            draft.typed = false;
        }
        self.upkeep.custom.clear();
        self.upkeep.asking = None;
        self.upkeep.background = false;
        self.sync_diagnostics();
        if matches!(
            page,
            Some(Page::Worktrees | Page::Maintenance | Page::Diagnostics)
        ) {
            self.fill_upkeep();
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
            News::Again => main.upkeep.lost = false,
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
        self.read_session();
    }

    /// Whether this session may run the cleanup and save the export.
    fn read_session(&mut self) {
        self.get_file(
            Source::Own(SESSION.to_owned()),
            |_| None,
            |main, file| {
                let session = file
                    .ok()
                    .and_then(|file| serde_json::from_slice(&file.bytes).ok());
                main.upkeep.may_run = session.is_some_and(|one| upkeep::may_run(&one));
            },
        );
    }
}
