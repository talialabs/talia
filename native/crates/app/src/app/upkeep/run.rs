//! "Delete now" of the page Maintenance (`CleanupSection` of `StorageSettings.tsx`). About all
//! servers it cleans each that takes it, and each says what came of it. The page's server asks the
//! others through the app; each of them runs only by the rules that the question showed for it.

use std::rc::Rc;

use serde_json::Value;
use talia_native_client::Call;
use talia_native_client::time::Millis;
use talia_native_client::upkeep::{self, Report};

use super::{Asked, DOUBLE_CLICK, LONGEST_RUN, Session, maybe_done};
use crate::app::notices::Notice;
use crate::app::pull_sharing::address;
use crate::app::settings::Page;
use crate::app::{App, Main};

/// What a server that can do it is called in its capabilities.
const RUNS: &str = "storageCleanupRun";

/// The keys of the settings a run goes by.
const RUN_KEYS: [&str; 3] = [
    "storageCleanup",
    "worktreeCleanup",
    "projectSettingsOverrides",
];

/// What of the settings a run goes by.
fn run_rules(settings: &Value) -> Value {
    let rules = RUN_KEYS.map(|key| (key.to_owned(), settings[key].clone()));
    Value::Object(rules.into_iter().collect())
}

/// Whether this change of the settings is of what a run goes by.
pub(in crate::app) fn changes_a_run(payload: &Value) -> bool {
    { RUN_KEYS.iter() }.any(|key| payload["patch"].get(key).is_some())
}

/// A server whose files a run deletes, as it stands now.
#[derive(Clone, PartialEq)]
pub struct Cleaner {
    /// None for the one the page is drawn from.
    pub id: Option<String>,
    pub name: String,
    address: String,
    /// What of its settings the run goes by.
    pub rules: Value,
    /// This connection may have it run.
    pub allowed: bool,
    /// A change of the rules is not answered there.
    saving: bool,
    running: bool,
    /// Why it does not run there now.
    pub why: Option<&'static str>,
    pub report: Option<Rc<Report>>,
    loading: bool,
    lost: bool,
}

impl Cleaner {
    /// Why it cannot run, or how the last run went.
    #[must_use]
    pub fn words(&self, now: Millis) -> String {
        if let Some(why) = self.why {
            return why.to_owned();
        }
        match &self.report {
            Some(report) => report.words(now),
            None if self.lost => "Could not load the last run.".to_owned(),
            None if self.loading => "Loading last run…".to_owned(),
            None => "Cleanup hasn't run yet.".to_owned(),
        }
    }
}

/// What a page about all servers has of the others, and what another's page has of this one.
#[derive(Default)]
pub(super) struct Shared {
    /// The others that can be cleaned, on a page about all.
    others: Vec<Cleaner>,
    /// The page of another server shows how this one stands.
    watched: bool,
    /// The servers that are to run, each with its name and the rules that were agreed to.
    runs: Vec<(String, String, Value)>,
    /// What came of the runs, to be said on the window.
    told: Vec<Notice>,
}

impl App {
    /// Has the servers run what was agreed to, tells the page about all of them how each stands,
    /// and says what came of it. For every `poll`.
    pub(in crate::app) fn tend_cleanup(&mut self) -> bool {
        let mut changed = self.hand_out_runs();
        changed |= self.watch_cleanup();
        changed | self.say_runs()
    }

    fn hand_out_runs(&mut self) -> bool {
        let mut changed = false;
        for from in self.all_servers() {
            let runs = self.server_mut(&from);
            let runs = runs.map(|main| std::mem::take(&mut main.upkeep.shared.runs));
            for (to, name, rules) in runs.unwrap_or_default() {
                changed = true;
                let there = self.server_mut(&to).filter(|main| main.takes_settings());
                if let Some(main) = there {
                    main.take_run(name, &rules);
                } else if let Some(main) = self.server_mut(&from) {
                    let title = format!("Could not run cleanup on {name}");
                    let notice = Notice::error(title).text("Environment disconnected");
                    main.upkeep.shared.told.push(notice);
                }
            }
        }
        changed
    }

    fn watch_cleanup(&mut self) -> bool {
        let Some(main) = self.main() else {
            return false;
        };
        let about = main.settings_about().unwrap_or(self.fronted()).to_owned();
        let shares = self.server_screen(&about).is_some_and(|subject| {
            subject.settings_page() == Some(Page::Maintenance)
                && subject.shares_settings()
                && subject.settings_scope().is_none()
        });
        let servers = self.all_servers();
        let mut changed = false;
        let mut others = Vec::new();
        for id in &servers {
            let Some(main) = self.server_mut(id) else {
                continue;
            };
            // One that comes back is asked anew what it did and what it lets this app do.
            let watched = shares && *id != about && main.can_clean(RUNS) && main.takes_settings();
            if main.upkeep.shared.watched != watched {
                main.upkeep.shared.watched = watched;
                main.follow_cleanup();
                changed = true;
            }
            if watched {
                others.push(main.cleaner(Some(id.clone())));
            }
        }
        for id in &servers {
            let others = if *id == about {
                std::mem::take(&mut others)
            } else {
                Vec::new()
            };
            let Some(main) = self.server_mut(id) else {
                continue;
            };
            if main.upkeep.shared.others != others {
                main.upkeep.shared.others = others;
                changed = true;
            }
            // Nobody is left who could be asked for it.
            if main.asking_cleanup() && main.agreed().is_empty() {
                main.keep_everything();
                changed = true;
            }
        }
        changed
    }

    fn say_runs(&mut self) -> bool {
        // It waits while the window pairs with a server.
        if self.main().is_none() {
            return false;
        }
        let mut told = Vec::new();
        for id in self.all_servers() {
            if let Some(main) = self.server_mut(&id) {
                told.append(&mut main.upkeep.shared.told);
            }
        }
        let any = !told.is_empty();
        if let Some(main) = self.main_mut() {
            for notice in told {
                main.notify(notice);
            }
        }
        any
    }
}

impl Main {
    /// Whether the report of the last run is to be followed here.
    pub(super) fn shows_cleanup(&self) -> bool {
        self.own_settings_page() == Some(Page::Maintenance) || self.upkeep.shared.watched
    }

    fn cleaner(&self, id: Option<String>) -> Cleaner {
        let state = &self.upkeep;
        let saving = self.rules_on_their_way();
        Cleaner {
            id,
            name: self.environment.clone(),
            address: address(self).to_owned(),
            rules: run_rules(&self.machine_settings()),
            allowed: state.may_run,
            saving,
            running: state.running,
            why: match state.session {
                _ if state.may_run => saving.then_some("Saving the rules…"),
                Session::Asking => Some("Checking what this connection may do…"),
                Session::Read => Some("This connection does not have permission to run it."),
                Session::Lost => Some("Could not check whether this connection may run it."),
            },
            report: state.report.clone(),
            loading: state.loading,
            lost: state.lost,
        }
    }

    /// The servers the page can clean: its own, and about all servers each of the others that is
    /// there and can.
    #[must_use]
    pub fn cleaners(&self) -> Vec<Cleaner> {
        let others = &self.upkeep.shared.others;
        let own = self.can_clean(RUNS).then(|| self.cleaner(None));
        let mut all: Vec<Cleaner> = own.into_iter().chain(others.iter().cloned()).collect();
        if others.is_empty() {
            for own in &mut all {
                self.machine_name().clone_into(&mut own.name);
            }
        }
        // Two of one name are told apart by their addresses.
        let names: Vec<String> = all.iter().map(|one| one.name.clone()).collect();
        for one in &mut all {
            if names.iter().filter(|name| **name == one.name).count() > 1 {
                one.name = format!("{} ({})", one.name, one.address);
            }
        }
        all
    }

    /// Whether "Delete now" can be pressed: one that may run it has a rule. With several, all that
    /// may run it do, as in the web app: also without a rule something goes.
    #[must_use]
    pub fn may_delete_now(&self) -> bool {
        let all = self.cleaners();
        self.upkeep.shared.runs.is_empty() && !all.iter().any(|one| one.running || one.saving) && {
            all.iter()
        }
        .any(|one| one.allowed && upkeep::any_rule(&one.rules))
    }

    /// Whether a run is under way on one of them.
    #[must_use]
    pub fn cleaning(&self) -> bool {
        !self.upkeep.shared.runs.is_empty() || self.cleaners().iter().any(|one| one.running)
    }

    /// Whether a change of what a run goes by is not answered yet: the server may still delete by
    /// the old rules.
    fn rules_on_their_way(&self) -> bool {
        self.project_entries_on_their_way() || { self.upkeep.sent.iter() }
            .any(|(_, payload)| changes_a_run(payload))
    }

    /// What is agreed to now: each server that is to run, and by what.
    fn agreed(&self) -> Vec<(Option<String>, Value)> {
        let all = self.cleaners().into_iter();
        { all.filter(|one| one.allowed) }
            .map(|one| (one.id, one.rules))
            .collect()
    }

    /// "Delete now" was pressed: it is asked first.
    pub fn ask_delete_now(&mut self) {
        if self.may_delete_now() {
            self.upkeep.asking = Some(Asked {
                shown: None,
                rules: self.agreed(),
                changed: None,
            });
        }
    }

    /// Whether the question has stood for the time of a double click: before that nothing agrees to
    /// it, a key neither.
    #[must_use]
    pub fn cleanup_question_read(&self, clock: f64, double_click: f64) -> bool {
        let shown = self.upkeep.asking.as_ref().and_then(|one| one.shown);
        shown.is_some_and(|shown| clock - shown >= double_click.max(DOUBLE_CLICK))
    }

    /// "Delete now" of the question, pressed at `clock`.
    pub fn confirm_delete_now(&mut self, clock: f64, double_click: f64) {
        if !self.cleanup_question_read(clock, double_click) {
            return;
        }
        let all = self.cleaners();
        // The question stays up until the servers have the rules it names.
        if all.iter().any(|one| one.saving) {
            return;
        }
        if !self.may_delete_now() {
            self.upkeep.asking = None;
            return;
        }
        let rules = self.agreed();
        if let Some(asked) = &mut self.upkeep.asking
            && asked.rules != rules
        {
            // Asked again, about what would go now.
            let same = asked.rules.iter().map(|(id, _)| id);
            asked.changed = Some(if same.eq(rules.iter().map(|(id, _)| id)) {
                "The rules changed while you were asked. This is what goes by them now."
            } else {
                "Other machines can be cleaned now than when you were asked. This is what goes now."
            });
            asked.rules = rules;
            asked.shown = Some(clock);
            return;
        }
        self.upkeep.asking = None;
        let several = !self.upkeep.shared.others.is_empty();
        for one in all.into_iter().filter(|one| one.allowed) {
            match one.id {
                None => self.run_cleanup(several.then_some(one.name)),
                Some(id) => self.upkeep.shared.runs.push((id, one.name, one.rules)),
            }
        }
    }

    /// Runs here what was agreed to on the page of another server, if that still is what it does.
    fn take_run(&mut self, name: String, agreed: &Value) {
        let now = self.cleaner(None);
        let why = match () {
            () if now.running => "It is running already.",
            () if !now.allowed => now.why.unwrap_or("It is not allowed."),
            () if now.saving || now.rules != *agreed => {
                "Its rules changed while you were asked. Nothing was deleted there."
            }
            () => {
                self.run_cleanup(Some(name));
                return;
            }
        };
        let title = format!("Could not run cleanup on {name}");
        { &mut self.upkeep.shared.told }.push(Notice::error(title).text(why));
    }

    /// Has the server delete by its rules. One of several has the name it was asked about by, and
    /// says how it went on whichever server the window shows.
    fn run_cleanup(&mut self, of_several: Option<String>) {
        self.upkeep.running = true;
        let call = Call::change(upkeep::RUN, upkeep::nothing()).within(LONGEST_RUN);
        self.call(call, move |main, answer| {
            main.upkeep.running = false;
            let several = of_several.is_some();
            let machine = of_several.unwrap_or_else(|| main.machine_name().to_owned());
            let notice = match answer {
                Ok(report) => {
                    main.set_cleanup_report(&report);
                    let Some(report) = main.cleanup_report() else {
                        return;
                    };
                    match report.first_failure() {
                        Some(why) => {
                            Notice::error(format!("Cleanup failed on {machine}")).text(why)
                        }
                        None if several => {
                            Notice::success(format!("Cleanup finished on {machine}"))
                                .text(report.counts_words())
                        }
                        None => Notice::success("Cleanup finished").text(report.counts_words()),
                    }
                }
                Err(refusal) => {
                    let title = if maybe_done(&refusal) {
                        format!("Cleanup may have run on {machine}")
                    } else {
                        format!("Could not run cleanup on {machine}")
                    };
                    Notice::error(title).text(refusal.text)
                }
            };
            if several {
                main.upkeep.shared.told.push(notice);
            } else {
                main.notify(notice);
            }
        });
    }
}
