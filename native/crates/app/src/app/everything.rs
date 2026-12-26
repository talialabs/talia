//! "Update everything": what is behind on every machine, in one plan, and the run that updates it
//! (`updateEverything.logic.ts`, `useUpdateEverything.ts` and `updateEverythingRun.tsx` of the web
//! app). The arrow at the foot of the sidebar opens it.
//!
//! Nothing is updated here in a new way: a run presses what the machines' own pages have
//! ([`super::updates`]) and what installs a version of this app ([`super::updater`]), in upstream's
//! order: the agents' programs of a machine, then its server, and this app after all others,
//! because it restarts. It waits until each server has taken its update on, and not for the end of
//! that: what is left of a run is written down, and the app that starts goes on with it
//! (`startDesktopUpdateLaunchNotice`). A machine that failed holds nothing up.

use rune::WakeKey;
use serde_json::json;
use talia_native_client::Call;
use talia_native_client::connection::State as Connection;
use talia_native_client::limits::driver_name;
use talia_native_client::time::Millis;
use talia_native_client::updater::states::{Action, Failed as AppFailed, Status};
use talia_native_client::updates::kept::{self, Kept};
use talia_native_client::updates::{self as update, Handed, Method, Stage, Way};

use super::{App, Main};

pub(crate) const WAKE: WakeKey = WakeKey::new(259);
/// How long no agent may work before what waited for that starts.
const QUIET: Millis = 5_000;
/// How long the machines may take to look for newer programs. After it the window says no longer
/// that it looks.
const LOOKS: Millis = 60_000;
/// Why nothing is done on such a machine now. It is offered again by itself.
const AWAY: &str = "not connected. It is offered when it is back.";

/// What of talia a machine gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    ThisApp,
    Server,
    DesktopApp,
}

impl What {
    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::ThisApp => "This app",
            Self::Server => "Server",
            Self::DesktopApp => "Desktop app",
        }
    }
}

/// A machine in the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// None: the computer this app runs on, where no server of its own is known.
    pub server: Option<String>,
    pub label: String,
    pub what: Option<What>,
    /// The version it goes to.
    pub to: Option<String>,
    pub programs: Vec<String>,
    /// What stays as it is, and why.
    pub skipped: Vec<String>,
    /// Threads whose run the restart ends, and whether they go on by themselves after it.
    pub running: usize,
    pub continues: bool,
    /// What its restart waits for: "the installation of Antigravity".
    pub after: Option<String>,
}

impl Row {
    #[must_use]
    pub fn updates(&self) -> bool {
        self.what.is_some() || !self.programs.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub rows: Vec<Row>,
}

impl Plan {
    pub fn updating(&self) -> impl Iterator<Item = &Row> {
        self.rows.iter().filter(|row| row.updates())
    }

    pub fn skipped(&self) -> impl Iterator<Item = (&Row, &str)> {
        let rows = self.rows.iter();
        rows.flat_map(|row| row.skipped.iter().map(move |why| (row, why.as_str())))
    }

    /// The version this app goes to.
    #[must_use]
    pub fn app(&self) -> Option<&str> {
        let row = { self.rows.iter() }.find(|row| row.what == Some(What::ThisApp))?;
        row.to.as_deref()
    }

    /// Something else than this app is behind.
    #[must_use]
    pub fn has_others(&self) -> bool {
        self.updating()
            .any(|row| !row.programs.is_empty() || row.what != Some(What::ThisApp))
    }

    /// talia itself is updated somewhere, not only agents' programs.
    #[must_use]
    pub fn has_talia(&self) -> bool {
        self.rows.iter().any(|row| row.what.is_some())
    }

    /// Threads that are interrupted, and how many of them go on by themselves.
    #[must_use]
    pub fn interrupted(&self) -> (usize, usize) {
        let mut all = (0, 0);
        for row in self.updating() {
            all.0 += row.running;
            all.1 += if row.continues { row.running } else { 0 };
        }
        all
    }

    /// "Update 2 machines".
    #[must_use]
    pub fn title(&self) -> String {
        match self.updating().count() {
            1 => "Update 1 machine".to_owned(),
            count => format!("Update {count} machines"),
        }
    }
}

/// One of the two things that a machine is updated in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    /// There is nothing to do.
    No,
    Waits,
    Runs,
    Done,
    Failed(String),
}

impl Part {
    fn is_open(&self) -> bool {
        matches!(self, Self::Waits | Self::Runs)
    }

    fn failure(&self) -> Option<&str> {
        match self {
            Self::Failed(why) => Some(why),
            _ => None,
        }
    }
}

/// A machine of a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub server: String,
    pub label: String,
    pub programs: Part,
    /// Its server, or the desktop app it is in.
    pub itself: Part,
    /// The person saw that its restart interrupts agents, and pressed "Update".
    pub interrupts: bool,
    /// What its restart waits for.
    pub after: Option<String>,
    /// How far its server is.
    pub stage: Option<Stage>,
    /// Its server has taken the update on, so it ends without this app.
    pub handed: Option<Handed>,
    /// That was before this app restarted, and nobody follows it yet.
    pub left: bool,
}

impl Step {
    /// As it is written down when this app restarts.
    fn kept(&self) -> Kept {
        const EARLY: &str = "This app restarted before the server had taken the update on.";
        let early = self.needs_the_app().then_some(EARLY);
        Kept {
            server: self.server.clone(),
            label: self.label.clone(),
            failed: self.failure().or(early).map(str::to_owned),
            handed: self.handed.clone().filter(|_| self.is_open()),
        }
    }

    fn taken_up(kept: Kept) -> Self {
        let itself = match (kept.failed, &kept.handed) {
            (Some(why), _) => Part::Failed(why),
            (None, Some(_)) => Part::Runs,
            (None, None) => Part::Done,
        };
        let goes_on = itself == Part::Runs;
        Self {
            server: kept.server,
            label: kept.label,
            programs: Part::No,
            itself,
            interrupts: false,
            after: None,
            stage: goes_on.then_some(Stage::Resuming),
            handed: kept.handed,
            left: goes_on,
        }
    }
}

impl Step {
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.programs.is_open() || self.itself.is_open()
    }

    /// This app has something to do for it yet.
    fn needs_the_app(&self) -> bool {
        self.is_open() && self.handed.is_none()
    }

    #[must_use]
    pub fn failure(&self) -> Option<&str> {
        self.programs.failure().or_else(|| self.itself.failure())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Run {
    pub steps: Vec<Step>,
    /// The version this app restarts into once the others are done.
    pub app: Option<String>,
    /// The same for this app's restart as [`Step::interrupts`].
    pub interrupts: bool,
}

impl Run {
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.steps.iter().any(Step::is_open)
    }

    fn needs_the_app(&self) -> bool {
        self.steps.iter().any(Step::needs_the_app)
    }

    #[must_use]
    pub fn has_failed(&self) -> bool {
        self.steps.iter().any(|step| step.failure().is_some())
    }

    /// "1 of 2 updated".
    #[must_use]
    pub fn words(&self) -> String {
        let done = { self.steps.iter() }.filter(|step| !step.is_open() && step.failure().is_none());
        format!("{} of {} updated", done.count(), self.steps.len())
    }
}

#[derive(Default)]
pub struct State {
    /// The window is open.
    pub open: bool,
    /// So is its list of what is skipped.
    pub unfolded: bool,
    run: Option<Run>,
    /// Until when the machines are waited for that look for newer programs.
    looks: Option<Millis>,
    /// The arrow was pressed to look.
    pressed: bool,
    /// The person chose to start once no agent works. Since when none does.
    waits: Option<Option<Millis>>,
}

impl State {
    #[must_use]
    pub fn run(&self) -> Option<&Run> {
        self.run.as_ref()
    }

    /// It starts once no agent works.
    #[must_use]
    pub fn waits(&self) -> bool {
        self.waits.is_some()
    }

    /// Machines still look for newer programs.
    #[must_use]
    pub fn looks(&self) -> bool {
        self.looks.is_some()
    }

    /// Any run, for scenes and tests.
    pub fn show(&mut self, run: Run) {
        self.run = Some(run);
    }
}

/// What the arrow at the foot of the sidebar shows (`DesktopUpdateStatusIconState`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sign {
    Checking,
    /// This app has a newer version that is not fetched yet.
    Available,
    /// So many percent, where that is known.
    Downloading(Option<f64>),
    Downloaded,
    /// talia is behind on other machines, and maybe agents' programs too.
    Everything,
    /// Only agents' programs are behind.
    Programs,
    /// A run is under way.
    Updating,
    Failed,
}

fn is_connected(main: &Main) -> bool {
    matches!(main.view.connection, Connection::Connected { .. })
}

impl App {
    /// The version this app goes to by a press.
    fn updates_to(&self) -> Option<&str> {
        let update = self.updater.update()?;
        let offered = matches!(update.action(), Action::Download | Action::Install)
            || update.status == Status::Downloading;
        update.version().filter(|_| offered)
    }

    /// Every server of talia goes to the release that this app is, or goes to by the same press.
    /// Not the app's own: it is replaced with the app. True when that is another one than before.
    pub(crate) fn aim_servers(&mut self) -> bool {
        let goal = self.updates_to().or(self.releases.this.as_deref());
        let goal = goal.map(str::to_owned);
        let own = { self.here.environment_id() }.filter(|id| self.here.ends_with_the_app(id));
        let own = own.map(str::to_owned);
        let goal_of = |server: &str| { goal.as_deref() }.filter(|_| own.as_deref() != Some(server));
        let shown = self.shown_server().to_owned();
        let mut changed = false;
        if let Some(main) = self.main_mut() {
            changed |= main.go_for(goal_of(&shown));
        }
        for (server, main) in self.machines.parked_mut() {
            changed |= main.go_for(goal_of(server));
        }
        changed
    }

    /// What is behind on every machine.
    #[must_use]
    pub fn everything(&self) -> Plan {
        let Some(main) = self.main() else {
            return Plan::default();
        };
        let mut rows: Vec<Row> = Vec::new();
        for (server, screen) in self.every_screen(main) {
            // One that shows beside another is drawn in more than one place.
            if rows.iter().any(|row| row.server.as_deref() == Some(server)) {
                continue;
            }
            rows.push(self.row(server, screen));
        }
        for known in &self.machines.known {
            let id = known.environment_id.as_str();
            if !rows.iter().any(|row| row.server.as_deref() == Some(id)) {
                rows.push(Row {
                    skipped: vec![AWAY.to_owned()],
                    ..Row::of(Some(id), known.label.clone())
                });
            }
        }
        self.add_this_app(&mut rows);
        rows.retain(|row| row.updates() || !row.skipped.is_empty());
        Plan { rows }
    }

    /// The name of a machine, as the list of machines has it.
    fn machine(&self, server: &str, screen: &Main) -> String {
        let known = { self.machines.known.iter() }.find(|one| one.environment_id == server);
        let named = || screen.server_config().value()["environment"]["label"].as_str();
        known
            .map(|one| one.label.as_str())
            .or_else(named)
            .unwrap_or("This computer")
            .to_owned()
    }

    fn row(&self, server: &str, screen: &Main) -> Row {
        let mut row = Row::of(Some(server), self.machine(server, screen));
        if !is_connected(screen) {
            row.skipped.push(AWAY.to_owned());
            return row;
        }
        // One of this app's own is replaced with the app.
        let own = self.here.ends_with_the_app(server);
        if let Some(offer) = screen.server_offer().filter(|_| !own) {
            let why = match (&offer.denial, &offer.way) {
                (Some(denial), _) => Some(denial.clone()),
                (None, Way::Run { method, .. }) if screen.why_not_even_later().is_none() => {
                    row.what = Some(if *method == Method::Desktop {
                        What::DesktopApp
                    } else {
                        What::Server
                    });
                    row.running = screen.running_threads();
                    row.continues = offer.continues;
                    row.to = Some(offer.to.clone());
                    row.after = screen.what_installs();
                    None
                }
                (None, Way::Run { .. }) => screen.why_not_even_later(),
                (None, Way::Copy { .. }) => Some("needs a manual update".to_owned()),
                (None, Way::Note(why)) => Some(why.clone()),
            };
            row.skipped.extend(why);
        }
        let name = |one: &serde_json::Value| {
            driver_name(one["driver"].as_str().unwrap_or_default()).to_owned()
        };
        let behind = update::outdated(screen.providers_said());
        if screen.updates.may_manage() {
            let at_once = screen.updatable_at_once().into_iter();
            row.programs = at_once.map(name).collect();
        }
        for one in behind {
            let name = name(one);
            if row.programs.contains(&name) || update::active(one) {
                continue;
            }
            row.skipped.push(if screen.updates.may_manage() {
                format!("{name} needs a manual update")
            } else {
                format!("{name}: no permission")
            });
        }
        row
    }

    /// The computer that the app runs on has its own server's row, or one of its own.
    fn add_this_app(&self, rows: &mut Vec<Row>) {
        let Some(update) = self.updater.update() else {
            if let Some(newer) = self.releases.told() {
                let words = format!("This app to {}: get it from its page", newer.version);
                self.row_of_this_computer(rows).skipped.push(words);
            }
            return;
        };
        let offered = self.updates_to().is_some();
        if !offered && update.refused.is_none() {
            return;
        }
        let running = self.threads_running().0;
        let row = self.row_of_this_computer(rows);
        if let Some(why) = update.refused.as_ref().filter(|_| !offered) {
            let version = update.version().unwrap_or_default();
            row.skipped.push(format!("This app to {version}: {why}"));
            return;
        }
        row.what = Some(What::ThisApp);
        row.to = update.version().map(str::to_owned);
        row.running = running;
    }

    fn row_of_this_computer<'a>(&self, rows: &'a mut Vec<Row>) -> &'a mut Row {
        let own = { rows.iter() }.position(|row| {
            let server = row.server.as_deref();
            server.is_some_and(|server| self.here.ends_with_the_app(server))
        });
        let at = own.unwrap_or_else(|| {
            rows.insert(0, Row::of(None, "This computer".to_owned()));
            0
        });
        &mut rows[at]
    }

    /// The arrow, while there is something to do, being done, or to be tried again. What it says
    /// goes with it.
    #[must_use]
    pub fn update_sign(&self) -> Option<(Sign, String)> {
        let state = &self.everything;
        if let Some(run) = &state.run {
            return Some(if run.is_open() {
                (Sign::Updating, run.words())
            } else if run.has_failed() {
                (Sign::Failed, format!("{}. See what failed.", run.words()))
            } else if run.app.is_some() {
                (Sign::Updating, "Restarting…".to_owned())
            } else {
                let programs = run.steps.iter().all(|step| step.itself == Part::No);
                let sign = if programs {
                    Sign::Programs
                } else {
                    Sign::Everything
                };
                (sign, "Everything is updated".to_owned())
            });
        }
        if state.waits() {
            let words = "The updates start when no agent is working.".to_owned();
            return Some((Sign::Updating, words));
        }
        let update = self.updater.update();
        if let Some(update) = update.filter(|update| update.status == Status::Downloading) {
            return Some((Sign::Downloading(update.percent), update.words()));
        }
        if self.updater.versions.waits() {
            let version = { update }.and_then(|update| update.version());
            let version = version.unwrap_or_default();
            let when = self.updater.versions.waits_for();
            let words = format!("Update {version} is installed {when}.");
            return Some((Sign::Updating, words));
        }
        let plan = self.everything();
        if plan.has_others() {
            // One that is fetched by hand has no sign of its own beside this one.
            let by_hand = update.is_none() && self.releases.told().is_some();
            let sign = if plan.has_talia() || by_hand {
                Sign::Everything
            } else {
                Sign::Programs
            };
            return Some((sign, plan.title()));
        }
        let failed = update.is_some_and(|update| {
            matches!(
                update.failed,
                Some(AppFailed::Download | AppFailed::Install)
            )
        });
        match update.map(|update| (update.action(), update.words())) {
            Some((Action::Install | Action::Download, words)) if failed => {
                return Some((Sign::Failed, words));
            }
            Some((Action::Install, words)) => return Some((Sign::Downloaded, words)),
            Some((Action::Download, words)) => return Some((Sign::Available, words)),
            _ => {}
        }
        if self.releases.checking() || state.pressed {
            return Some((Sign::Checking, "Checking for updates…".to_owned()));
        }
        let why = self.releases.failed()?;
        Some((Sign::Failed, format!("Check for updates: {why}")))
    }

    /// The arrow was pressed.
    pub fn press_updates(&mut self) {
        match self.update_sign() {
            Some((Sign::Checking, _)) => {}
            Some((Sign::Failed, _)) if self.only_looks() => self.look_for_updates(),
            Some(_) => self.open_updates(),
            None => self.look_for_updates(),
        }
    }

    /// There is nothing to show but that the last look failed.
    fn only_looks(&self) -> bool {
        let nothing = { self.updater.update() }.is_none_or(|one| one.action() == Action::None);
        self.everything.run.is_none() && nothing && !self.everything().has_others()
    }

    pub fn open_updates(&mut self) {
        self.everything.open = true;
        if self.everything.run.is_none() {
            // What a machine heard long ago may be old by now.
            self.ask_the_machines();
        }
    }

    /// "Check for updates".
    fn look_for_updates(&mut self) {
        self.everything.pressed = true;
        self.check_releases();
        self.ask_the_machines();
    }

    fn ask_the_machines(&mut self) {
        self.updater.versions.look_now();
        let mut asked = false;
        if let Some(main) = self.main_mut() {
            asked |= main.look_for_programs();
        }
        for main in self.machines.every_parked() {
            asked |= main.look_for_programs();
        }
        if asked {
            self.everything.looks = Some(self.time() + LOOKS);
        } else {
            self.everything.pressed = false;
        }
    }

    pub fn close_updates(&mut self) {
        self.everything.open = false;
        // One that is through has been seen.
        if { self.everything.run.as_ref() }.is_some_and(|run| !run.is_open() && !run.has_failed()) {
            self.everything.run = None;
        }
    }

    /// "Dismiss" of a run that failed.
    pub fn dismiss_updates(&mut self) {
        self.everything.run = None;
        self.everything.open = false;
    }

    /// "When they are done": the run starts once no agent works that it would interrupt.
    pub fn update_everything_when_done(&mut self) {
        // What was agreed to for this app's restart before is not any more.
        self.updater.versions.wait_no_more();
        self.everything.waits = Some(None);
        self.everything.open = false;
    }

    pub fn wait_no_more(&mut self) {
        self.everything.waits = None;
    }

    /// "Update", or "Retry" of a run that failed. The window says only before a run what its restarts
    /// interrupt, so nothing is agreed to by a "Retry".
    pub fn update_everything(&mut self) {
        self.begin(self.everything.run.is_none());
    }

    /// `agreed`: agents that work now may be interrupted. No others ever are.
    fn begin(&mut self, agreed: bool) {
        if self.everything.run.as_ref().is_some_and(Run::is_open) {
            return;
        }
        self.everything.waits = None;
        self.aim_servers();
        let plan = self.everything();
        let now = self.time();
        let own = { plan.rows.iter() }.find(|row| row.what == Some(What::ThisApp));
        let mut run = Run {
            app: plan.app().map(str::to_owned),
            interrupts: agreed && own.is_some_and(|row| row.running > 0),
            ..Run::default()
        };
        for row in plan.updating() {
            let Some(server) = &row.server else {
                continue;
            };
            let itself = matches!(row.what, Some(What::Server | What::DesktopApp));
            if !itself && row.programs.is_empty() {
                continue;
            }
            let Some(main) = self.server_mut(server) else {
                continue;
            };
            main.note_time(now);
            let mut programs = Part::No;
            if !row.programs.is_empty() {
                main.update_all_providers();
                programs = Part::Runs;
            }
            run.steps.push(Step {
                server: server.clone(),
                label: row.label.clone(),
                programs,
                itself: if itself { Part::Waits } else { Part::No },
                interrupts: agreed && row.running > 0,
                after: None,
                stage: None,
                handed: None,
                left: false,
            });
        }
        // One that is not fetched yet is, while the others are updated.
        let action = self.updater.update().map(|update| update.action());
        if run.app.is_some() && action == Some(Action::Download) {
            self.press_update();
        }
        if run.steps.is_empty() && run.app.is_none() {
            return;
        }
        self.everything.run = Some(run);
        self.go_on(now);
    }

    /// Looks how far the run is. Answers when to be woken next, and whether there is something new
    /// to draw.
    pub(crate) fn everything_tick(&mut self, now: Millis) -> (Option<Millis>, bool) {
        let mut changed = self.aim_servers();
        if let Some(until) = self.everything.looks {
            let mut main = self.main().into_iter();
            let looking = main.any(|main| main.updates.looks) || { self.machines.parked_screens() }
                .any(|main| main.updates.looks);
            if now >= until || !looking {
                self.everything.looks = None;
                self.everything.pressed = false;
                changed = true;
            }
        }
        if let Some(since) = self.everything.waits {
            let quiet = self.everything().interrupted().0 == 0;
            let since = quiet.then(|| since.unwrap_or(now));
            self.everything.waits = Some(since);
            if since.is_some_and(|since| now >= since + QUIET) {
                self.begin(false);
                changed = true;
            }
        }
        changed |= self.go_on(now);
        let quiet = self.everything.waits.flatten().map(|since| since + QUIET);
        let due = [self.everything.looks, quiet];
        (due.into_iter().flatten().min(), changed)
    }

    fn go_on(&mut self, now: Millis) -> bool {
        let Some(mut run) = self.everything.run.take() else {
            return false;
        };
        let before = run.clone();
        for step in run.steps.iter_mut().filter(|step| step.is_open()) {
            match self.server_mut(&step.server) {
                Some(main) => {
                    if std::mem::take(&mut step.left)
                        && let Some(handed) = step.handed.clone()
                    {
                        main.follow_handed_over(handed);
                    }
                    main.go_on_with(step, now);
                }
                // The app has just started, and its screens come one after the other.
                None if step.left
                    && { step.handed.as_ref() }.is_some_and(|handed| now < handed.until)
                    && { self.machines.known.iter() }
                        .any(|known| known.environment_id == step.server) => {}
                None => {
                    let gone = || Part::Failed("The machine was removed.".to_owned());
                    for part in [&mut step.programs, &mut step.itself] {
                        if part.is_open() {
                            *part = gone();
                        }
                    }
                }
            }
        }
        let mut changed = run != before;
        // Those that failed say so, and do not keep this app from its new version.
        if !run.needs_the_app() && run.app.is_some() {
            changed |= self.restart_after(&mut run);
        }
        let closes = !run.is_open() && !run.has_failed();
        // What is through and not looked at is told by the machines' own messages.
        if !(closes && run.app.is_none() && !self.everything.open) {
            self.everything.run = Some(run);
        }
        changed
    }

    /// A restart now would end something that this app does on another machine.
    pub(super) fn is_updating_others(&self) -> bool {
        self.everything.run.as_ref().is_some_and(Run::needs_the_app)
    }

    /// Right before this app ends to be replaced: the next one says what failed and follows what
    /// goes on.
    pub(super) fn keep_run(&self) {
        if let Err(error) = kept::keep(&self.store, &self.kept_run()) {
            eprintln!("talia: how the updates of other machines went was not kept: {error}");
        }
    }

    pub(crate) fn kept_run(&self) -> Vec<Kept> {
        let steps = self.everything.run.iter().flat_map(|run| &run.steps);
        steps.map(Step::kept).collect()
    }

    /// The first thing after a start: once, whatever it says.
    pub(super) fn take_up_run(&mut self) {
        let steps = kept::take(&self.store);
        self.go_on_with_run(steps);
    }

    pub(crate) fn go_on_with_run(&mut self, steps: Vec<Kept>) {
        if !steps.is_empty() {
            self.everything.run = Some(Run {
                steps: steps.into_iter().map(Step::taken_up).collect(),
                ..Run::default()
            });
        }
    }

    /// Every server has its update: this app restarts into its new version.
    fn restart_after(&mut self, run: &mut Run) -> bool {
        let state = &self.updater;
        if state.is_downloading() || state.asking() {
            return false;
        }
        let ready = { state.update() }.is_some_and(|update| update.action() == Action::Install);
        // Asked once: when it fails, that is said and the arrow offers it again.
        run.app = None;
        if ready {
            self.everything.open = false;
            let unknown = self.threads_running().0 == 0 && !self.is_quiet();
            if unknown && !run.interrupts {
                // This app's own server does not say who works: the person is asked.
                self.begin_restart();
            } else {
                self.restart_when_free(run.interrupts);
            }
        }
        true
    }
}

impl Row {
    fn of(server: Option<&str>, label: String) -> Self {
        Self {
            server: server.map(str::to_owned),
            label,
            what: None,
            to: None,
            programs: Vec::new(),
            skipped: Vec::new(),
            running: 0,
            continues: false,
            after: None,
        }
    }
}

impl Main {
    /// Why its server cannot be updated now, apart from what a run brings to its end first.
    fn why_not_even_later(&self) -> Option<String> {
        if self.server_updating() {
            return Some("already updating".to_owned());
        }
        if self.is_installing() {
            return None;
        }
        self.why_not_update_server()
    }

    /// Asks the machine to look for newer programs of its agents.
    fn look_for_programs(&mut self) -> bool {
        if !is_connected(self) || self.updates.looks {
            return self.updates.looks;
        }
        self.updates.looks = true;
        let call = Call::read("server.refreshProviders", json!({"omitProviders": true}));
        // What it finds comes with the configuration.
        self.call(call, |main, _| main.updates.looks = false);
        true
    }

    fn go_on_with(&mut self, step: &mut Step, now: Millis) {
        self.note_time(now);
        if step.programs == Part::Runs && !self.updates.updating_all() {
            step.programs = match self.updates.all_failed.take() {
                Some(why) => Part::Failed(why),
                None => Part::Done,
            };
        }
        if step.programs.is_open() {
            return;
        }
        step.after = self.what_installs();
        let works = is_connected(self) && self.running_threads() > 0;
        if works && step.itself == Part::Waits && !step.interrupts {
            step.after = Some("its agents".to_owned());
            return;
        }
        match step.itself {
            // The end of an installer is heard a moment after its answer.
            Part::Waits if !self.is_installing() => {
                self.start_server_update();
                step.itself = if self.server_updating() {
                    Part::Runs
                } else if self.server_offer().is_none() {
                    // Somebody else was quicker.
                    Part::Done
                } else {
                    let why = self.why_not_update_server();
                    let unknown = || "The update could not be started.".to_owned();
                    Part::Failed(why.unwrap_or_else(unknown))
                };
            }
            Part::Runs if !self.server_updating() => {
                let failed = self.updates.run().and_then(|run| run.failed.clone());
                step.itself = failed.map_or(Part::Done, Part::Failed);
            }
            _ => {}
        }
        if step.itself == Part::Runs {
            step.stage = self.updates.run().map(|run| run.stage);
            step.handed = self.handed_over();
        }
    }
}
