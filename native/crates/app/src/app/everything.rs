//! "Update everything": what is behind on every machine, in one plan, and the run that updates it
//! (`updateEverything.logic.ts`, `useUpdateEverything.ts` and `updateEverythingRun.tsx` of the web
//! app). The arrow at the foot of the sidebar opens it.
//!
//! Nothing is updated here in a new way: a run presses what the machines' own pages have
//! ([`super::updates`]) and what installs a version of this app ([`super::updater`]), in upstream's
//! order: the agents' programs of a machine, then its server, and this app after all others,
//! because it restarts. It waits until each server has taken its update on, and not for the end of
//! that. What is left of a run is written down whenever it changes, and the app that starts goes on
//! with it and says how it went (`startDesktopUpdateLaunchNotice`). A machine that failed holds no
//! other up; this app then restarts only when the person says so.
//!
//! The window is for what is to be updated. Once that began, the foot of the sidebar says how far it
//! is ([`capsule`]).

use std::collections::HashSet;

use rune::WakeKey;
use serde_json::json;
use talia_native_client::Call;
use talia_native_client::connection::State as Connection;
use talia_native_client::limits::driver_name;
use talia_native_client::releases;
use talia_native_client::time::Millis;
use talia_native_client::updater::states::{Action, Failed as AppFailed, Status};
use talia_native_client::updates::kept::{self, Kept, KeptApp, KeptRun};
use talia_native_client::updates::{self as update, Handed, Method, Stage, Way};

use super::updater::versions::{Stands, Works};
use super::updates::RESUME;
use super::{App, Main, Notice};

pub mod capsule;

pub(crate) const WAKE: WakeKey = WakeKey::new(259);
/// How long no agent may work before what waited for that starts.
const QUIET: Millis = 5_000;
/// How long the machines may take to look for newer programs. After it the window says no longer
/// that it looks.
const LOOKS: Millis = 60_000;
/// Why nothing is done on such a machine now. It is offered again by itself.
const AWAY: &str = "Not connected. It is offered when it is back.";
const OFF: &str = "Turned off. It is offered when it is on again.";
/// How long a machine whose agents are waited for may be without a connection. A network that is gone
/// for a moment, or a server that restarts, is no reason to give its update up.
const BACK: Millis = 60_000;
/// How long the machines may take to be there after a start, before it is said how the run went that
/// the start before it began.
const SOON: Millis = 10_000;
/// How long that is said.
const SAID: Millis = 30_000;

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
    /// Some of that is the person's to do, on that machine or on a page.
    pub by_hand: bool,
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

    /// Something stays old until the person does it by hand.
    #[must_use]
    pub fn needs_a_hand(&self) -> bool {
        self.rows.iter().any(|row| row.by_hand)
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
    /// When its update began.
    pub started: Millis,
    pub programs: Part,
    /// Its server, or the desktop app it is in.
    pub itself: Part,
    /// The person saw that its restart interrupts agents, and pressed "Update".
    pub interrupts: bool,
    /// What its restart waits for.
    pub after: Option<String>,
    /// Until when its connection is waited for, while it is gone.
    pub away: Option<Millis>,
    /// How far its server is.
    pub stage: Option<Stage>,
    /// What it says of that itself: "Its files are being published…".
    pub note: Option<String>,
    /// Its server has taken the update on, so it ends without this app.
    pub handed: Option<Handed>,
    /// Its server is at it and would go on without this app, but has not taken it on.
    pub begun: Option<Handed>,
    /// That was before this app restarted.
    pub before: bool,
    /// And nobody follows it yet.
    pub left: bool,
}

impl Step {
    /// One with nothing to do.
    #[must_use]
    pub fn of(server: &str, label: &str) -> Self {
        Self {
            server: server.to_owned(),
            label: label.to_owned(),
            started: 0,
            programs: Part::No,
            itself: Part::No,
            interrupts: false,
            after: None,
            away: None,
            stage: None,
            note: None,
            handed: None,
            begun: None,
            before: false,
            left: false,
        }
    }

    /// As it is written down for the next start.
    fn kept(&self) -> Kept {
        const EARLY: &str = "talia was closed before this was done.";
        let goes_on = self.handed.clone().or_else(|| self.begun.clone());
        let goes_on = goes_on.filter(|_| self.itself == Part::Runs);
        let why = |part: &Part, ends: bool| {
            let early = (part.is_open() && ends).then_some(EARLY);
            part.failure().or(early).map(str::to_owned)
        };
        Kept {
            server: self.server.clone(),
            label: self.label.clone(),
            programs: why(&self.programs, true),
            failed: why(&self.itself, goes_on.is_none()),
            handed: goes_on,
        }
    }

    fn taken_up(kept: Kept) -> Self {
        let itself = match (kept.failed, &kept.handed) {
            (Some(why), _) => Part::Failed(why),
            (None, Some(_)) => Part::Runs,
            (None, None) => Part::Done,
        };
        let goes_on = itself == Part::Runs;
        // It is waited for so long from the moment on that the server had it.
        let started = { kept.handed.as_ref() }.map_or(0, |handed| handed.until - RESUME);
        Self {
            started,
            programs: kept.programs.map_or(Part::No, Part::Failed),
            itself,
            stage: goes_on.then_some(Stage::Resuming),
            handed: kept.handed,
            before: true,
            left: goes_on,
            ..Self::of(&kept.server, &kept.label)
        }
    }

    /// Somebody else began the update of its server.
    fn is_joined(&self) -> bool {
        { self.handed.as_ref() }.is_some_and(|one| one.talia && one.update_id.is_none())
    }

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

/// How this app itself stands in a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Own {
    /// For the servers, and for its own download.
    Waits,
    /// It counts down, waits for something, or the person is being asked.
    Restarts,
    /// It is ready. Not everything went well, so the person says when it restarts.
    Asks,
    Done,
    Failed(String),
}

/// This app in a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnStep {
    pub to: String,
    pub stands: Own,
}

impl OwnStep {
    #[must_use]
    pub fn failure(&self) -> Option<&str> {
        match &self.stands {
            Own::Failed(why) => Some(why),
            _ => None,
        }
    }

    fn is_open(&self) -> bool {
        matches!(self.stands, Own::Waits | Own::Restarts)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Run {
    pub steps: Vec<Step>,
    /// This app, unless it stays as it is or the person put its restart off.
    pub app: Option<OwnStep>,
    /// The version that everything goes to, as it was at the press.
    pub goal: Option<String>,
    /// The agents of this app's own server that the window named when the person pressed "Update".
    pub interrupts: Works,
    /// The person said that this app restarts although not everything went well.
    pub agreed: bool,
    /// The version that this app did not go to: its restart was put off, or it was closed before.
    pub behind: Option<String>,
}

impl Run {
    /// Until when a connection is waited for. One of a machine that is through is not: its time would
    /// be over, and wake the window again and again.
    #[must_use]
    pub fn waits_until(&self) -> Option<Millis> {
        let open = self.steps.iter().filter(|step| step.is_open());
        open.filter_map(|step| step.away).min()
    }

    /// Something of it still goes on by itself.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.steps.iter().any(Step::is_open) || self.app.as_ref().is_some_and(OwnStep::is_open)
    }

    fn needs_the_app(&self) -> bool {
        self.steps.iter().any(Step::needs_the_app)
    }

    /// How this app stands in it.
    #[must_use]
    pub fn own(&self) -> Option<&Own> {
        self.app.as_ref().map(|app| &app.stands)
    }

    #[must_use]
    pub fn has_failed(&self) -> bool {
        let own = self.app.as_ref().and_then(OwnStep::failure);
        own.is_some() || self.steps.iter().any(|step| step.failure().is_some())
    }

    /// "1 of 2 updated", without this app: it comes after them.
    #[must_use]
    pub fn words(&self) -> String {
        match (self.steps.len(), self.own()) {
            (0, Some(Own::Asks)) => "Ready".to_owned(),
            (0, Some(Own::Done)) => "Updated".to_owned(),
            (0, _) => "Updating…".to_owned(),
            (all, _) => {
                let done = |step: &&Step| !step.is_open() && step.failure().is_none();
                let done = self.steps.iter().filter(done).count();
                format!("{done} of {all} updated")
            }
        }
    }

    fn is_empty(&self) -> bool {
        self.steps.is_empty() && self.app.is_none()
    }

    /// Nobody has to look at it any more.
    fn is_through(&self) -> bool {
        !self.is_open() && !self.has_failed() && self.own() != Some(&Own::Asks)
    }
}

#[derive(Default)]
pub struct State {
    /// The window is open.
    pub open: bool,
    /// The list over the foot of the sidebar is open.
    pub listed: bool,
    /// So is its list of what is skipped, where the person has pressed it.
    pub unfolded: Option<bool>,
    run: Option<Run>,
    /// The run as it is written down.
    kept: Option<KeptRun>,
    /// The person has been told how it went.
    told: bool,
    /// They are to be told, by then at the latest.
    tells: Option<Option<Millis>>,
    /// The message that this app will restart, on which server's screen it stands, and what it says.
    restarts: Option<(String, u64, String)>,
    /// When the time of a machine is drawn again.
    minute: Option<Millis>,
    /// A look for newer versions answered while a run was open.
    looked: bool,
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

pub(super) fn is_connected(main: &Main) -> bool {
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
    /// Not the app's own: it is replaced with the app. A run goes where it went at the press. True
    /// when that is another one than before.
    pub(crate) fn aim_servers(&mut self) -> bool {
        let run = { self.everything.run.as_ref() }.filter(|run| run.is_open());
        let run = run.and_then(|run| run.goal.as_deref());
        let goal = run.or_else(|| self.updates_to());
        let goal = goal.or(self.releases.this.as_deref());
        let goal = goal.map(str::to_owned);
        let own = { self.here.environment_id() }.filter(|id| self.here.ends_with_the_app(id));
        let own = own.map(str::to_owned);
        let goal_of = |server: &str| { goal.as_deref() }.filter(|_| own.as_deref() != Some(server));
        let shown = self.shown_server().to_owned();
        let parked = { self.machines.every_parked_by_id() }.map(|(server, _)| server);
        let ours: HashSet<String> = { parked.chain([shown.as_str()]) }
            .filter(|server| self.owns_over_ssh(server))
            .map(str::to_owned)
            .collect();
        let mut changed = false;
        if let Some(main) = self.main_mut() {
            changed |= main.go_for(goal_of(&shown), ours.contains(&shown));
        }
        for (server, main) in self.machines.parked_mut() {
            changed |= main.go_for(goal_of(server), ours.contains(server));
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
                let why = if self.is_switched_off(id) { OFF } else { AWAY };
                rows.push(Row {
                    skipped: vec![why.to_owned()],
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
            row.by_hand = offer.denial.is_none() && !matches!(offer.way, Way::Run { .. });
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
            row.by_hand |= screen.updates.may_manage();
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
                let row = self.row_of_this_computer(rows);
                row.skipped.push(words);
                row.by_hand = true;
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
        let update = self.updater.update();
        let fetched = { update.filter(|_| self.updater.is_downloading()) }
            .map(|update| (Sign::Downloading(update.percent), update.words()));
        if let Some(capsule) = self.capsule() {
            let run = state.run.as_ref();
            let sign = if run.is_some_and(|run| run.steps.iter().any(Step::is_open)) {
                Sign::Updating
            } else if let Some((sign, _)) = fetched {
                sign
            } else {
                match run {
                    Some(run) if run.has_failed() && !run.is_open() => Sign::Failed,
                    Some(run) if run.own() == Some(&Own::Asks) => Sign::Downloaded,
                    _ => Sign::Updating,
                }
            };
            return Some((sign, capsule.sentence));
        }
        if fetched.is_some() {
            return fetched;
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

    /// What is said of a run that went well. Right after a start it is not known yet that there is a
    /// newer version, but the run knows.
    fn updated_by(&self, run: Option<&Run>) -> &'static str {
        let behind = run.is_some_and(|run| run.behind.is_some());
        if behind || self.updates_to().is_some() || self.everything().needs_a_hand() {
            "Everything else is updated"
        } else {
            "Everything is updated"
        }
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

    /// The window, or the list of what goes on.
    pub fn open_updates(&mut self) {
        if self.capsule().is_some() {
            self.everything.listed = true;
        } else {
            self.choose_updates();
        }
    }

    /// The window: what else can be updated, also while this app waits with its restart.
    pub fn choose_updates(&mut self) {
        self.everything.listed = false;
        self.everything.open = true;
        // What a machine heard long ago may be old by now.
        self.ask_the_machines();
    }

    /// The foot was pressed while an update goes on.
    pub(crate) fn press_capsule(&mut self) {
        if self.everything.listed {
            self.close_updates();
        } else {
            self.everything.listed = true;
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
        self.everything.listed = false;
        self.everything.unfolded = None;
        // One that is through has been seen.
        if self.everything.run.as_ref().is_some_and(Run::is_through) {
            self.everything.run = None;
        }
        self.keep_run();
    }

    /// "Dismiss" of a run that failed. This app does not restart after it: the arrow offers that.
    pub fn dismiss_updates(&mut self) {
        let run = self.everything.run.take();
        // One that was chosen on the About page meanwhile is not the run's.
        if run.is_some_and(|run| run.own() == Some(&Own::Restarts)) {
            self.updater.versions.wait_no_more();
        }
        self.close_updates();
    }

    /// "Later": this app stays as it is until somebody presses the arrow (`postponeUpdateRestart`).
    pub fn restart_later(&mut self) {
        let update = { self.updater.update() }.filter(|one| one.action() == Action::Install);
        let ready = update
            .and_then(|update| update.version())
            .map(str::to_owned);
        if let Some(run) = &mut self.everything.run {
            run.leaves_the_app();
            // Also where the restart was none of the run's: "Retry" does not take this back.
            run.behind = ready.or(run.behind.take());
        }
        self.update_later();
        self.close_updates();
        self.go_on(self.time());
    }

    /// "Restart to update" of a run in which not everything went well, or that goes on without this
    /// app.
    pub fn restart_after_all(&mut self) {
        let update = self.updater.update();
        let is_ready = update.is_some_and(|update| update.action() == Action::Install);
        if self.own_stands() != Some(Own::Asks) {
            return;
        }
        let to = self.updates_to().unwrap_or_default().to_owned();
        let Some(run) = &mut self.everything.run else {
            return;
        };
        let asks = |app: &OwnStep| app.stands == Own::Asks;
        let app = OwnStep {
            to,
            stands: Own::Asks,
        };
        let app = run.app.take().filter(asks).unwrap_or(app);
        let app = run.app.insert(app);
        run.behind = None;
        self.everything.listed = false;
        // The app that starts says how the rest went.
        self.everything.told = false;
        run.agreed = true;
        if is_ready {
            app.stands = Own::Restarts;
            self.restart_as_told();
        } else {
            // A newer one was found since, and is not there yet.
            app.stands = Own::Waits;
        }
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
        self.everything.listed = false;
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
        let before = self.everything.run.take();
        // "Later" was said to this app's restart, and "Retry" is about what failed.
        let stays = before.as_ref().is_some_and(|run| run.behind.is_some());
        self.everything.open = false;
        self.everything.waits = None;
        self.everything.told = false;
        self.everything.tells = None;
        self.aim_servers();
        let plan = self.everything();
        let now = self.time();
        let own = { plan.rows.iter() }.find(|row| row.what == Some(What::ThisApp));
        let own_step = |to: &str| OwnStep {
            to: to.to_owned(),
            stands: Own::Waits,
        };
        let goal = self.updates_to().or(self.releases.this.as_deref());
        let mut run = Run {
            app: plan.app().filter(|_| !stays).map(own_step),
            goal: goal.map(str::to_owned),
            interrupts: if agreed && own.is_some() {
                self.works_here()
            } else {
                Works::new()
            },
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
                programs,
                itself: if itself { Part::Waits } else { Part::No },
                interrupts: agreed && row.running > 0,
                started: now,
                ..Step::of(server, &row.label)
            });
        }
        if let Some(before) = before {
            run.keeps(before, &plan);
        }
        // One that is not fetched yet is, while the others are updated.
        let action = self.updater.update().map(|update| update.action());
        if run.app.is_some() && action == Some(Action::Download) {
            self.press_update();
        }
        if run.app.is_some() {
            // What was agreed to for this app's restart before is not any more.
            self.updater.versions.wait_no_more();
        }
        self.everything.run = Some(run);
        self.go_on(now);
    }

    /// A look for newer versions changes nothing now: a run brings everything to the version that it
    /// began with.
    pub(super) fn is_on_a_run(&self) -> bool {
        self.everything.run.as_ref().is_some_and(Run::is_open)
    }

    /// What was found meanwhile is taken up after the run.
    pub(super) fn looks_after_the_run(&mut self) -> bool {
        self.everything.looked |= self.is_on_a_run();
        self.is_on_a_run()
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
        // After it, which begins an update.
        let (replaces, new) = self.replace_servers(now);
        changed |= new;
        if !self.is_on_a_run() && std::mem::take(&mut self.everything.looked) {
            self.update_looked();
            changed = true;
        }
        let next = { self.everything.run.as_ref() }.and_then(|run| run.next_minute(now));
        changed |= std::mem::replace(&mut self.everything.minute, next).is_some_and(|at| now >= at);
        // It hangs on the foot, and does not come back with it.
        if self.everything.listed && !(self.shows_the_foot() && self.capsule().is_some()) {
            self.close_updates();
            changed = true;
        }
        let quiet = self.everything.waits.flatten().map(|since| since + QUIET);
        let back = self.everything.run.as_ref().and_then(Run::waits_until);
        let due = [
            self.everything.looks,
            quiet,
            back,
            self.everything.tells.flatten(),
            replaces,
            next,
        ];
        (due.into_iter().flatten().min(), changed)
    }

    fn go_on(&mut self, now: Millis) -> bool {
        let Some(mut run) = self.everything.run.take() else {
            self.say_of_restart(false);
            self.keep_run();
            return false;
        };
        let before = run.clone();
        for step in &mut run.steps {
            if step.is_open() {
                self.go_on_with_step(step, now);
            }
            self.settle(step, run.goal.as_deref());
        }
        if !run.needs_the_app() {
            self.go_on_with_own(&mut run);
        }
        let mut changed = run != before;
        self.say_of_restart(run.own() == Some(&Own::Restarts));
        changed |= self.tell_how_it_went(&run, now);
        if before.is_open() && !run.is_open() && !run.is_empty() {
            self.tell_the_end(&run);
        }
        let is_seen = self.everything.listed && !run.is_empty();
        if !run.is_through() || is_seen || self.everything.tells.is_some() {
            self.everything.run = Some(run);
        }
        self.keep_run();
        changed
    }

    fn go_on_with_step(&mut self, step: &mut Step, now: Millis) {
        // The app has just started, and its screens come one after the other.
        let known = { self.machines.known.iter() }.any(|one| one.environment_id == step.server);
        let comes = step.left && step.handed.as_ref().is_some_and(|one| now < one.until);
        let why = match self.server_mut(&step.server) {
            Some(main) => {
                if std::mem::take(&mut step.left)
                    && let Some(handed) = step.handed.clone()
                {
                    main.note_time(now);
                    main.follow_handed_over(handed);
                }
                main.go_on_with(step, now);
                return;
            }
            None if known && comes => return,
            None if known && step.left => "It did not come back.",
            None if known => "It is not connected any more.",
            None => "The machine was removed.",
        };
        for part in [&mut step.programs, &mut step.itself] {
            if part.is_open() {
                *part = Part::Failed(why.to_owned());
            }
        }
    }

    /// What failed is done once the machine is up to date, whoever did that
    /// (`retryFailedUpdateRunServers`), and so is what an earlier start of this app began.
    fn settle(&mut self, step: &mut Step, goal: Option<&str>) {
        let itself = match step.itself {
            Part::Failed(_) => true,
            Part::Runs => step.before || step.is_joined(),
            _ => false,
        };
        if !itself && step.programs.failure().is_none() {
            return;
        }
        let Some(main) = self.server_mut(&step.server) else {
            return;
        };
        if itself && main.has_reached(goal) {
            main.update_is_there();
            step.itself = Part::Done;
        }
        if step.programs.failure().is_some() && main.has_new_programs() {
            step.programs = Part::Done;
        }
    }

    /// This app, once every server has its update (`waitForUpdateRestart`).
    fn go_on_with_own(&mut self, run: &mut Run) {
        let asks = run.has_failed() && !run.agreed;
        let version = self.updates_to().map(str::to_owned);
        let Some(app) = &mut run.app else {
            return;
        };
        let state = &self.updater;
        let update = state.update();
        let refused = update.and_then(|update| update.refused.clone());
        match app.stands {
            // Chosen on the About page while the others were updated.
            Own::Waits if state.versions.waits() => app.stands = Own::Restarts,
            Own::Waits if state.is_downloading() || state.is_restarting() => {}
            Own::Waits if update.is_none_or(|update| update.action() != Action::Install) => {
                let failed = update.filter(|update| update.failed.is_some());
                let why = refused.or_else(|| failed?.message.clone());
                let unknown = || "Its new version was not downloaded.".to_owned();
                app.stands = Own::Failed(why.unwrap_or_else(unknown));
            }
            Own::Waits if asks => app.stands = Own::Asks,
            Own::Waits => {
                app.stands = Own::Restarts;
                let unknown = self.threads_running().0 == 0 && !self.is_quiet();
                if unknown && run.interrupts.is_empty() {
                    // This app's own server does not say who works: the person is asked.
                    self.everything.listed = false;
                    self.begin_restart();
                } else {
                    self.restart_when_free(run.interrupts.clone());
                }
            }
            // A server that had taken its update on failed after all.
            Own::Restarts if asks && !state.is_replaced() => {
                app.stands = Own::Asks;
                self.update_later();
            }
            // The person said "Later", or it cannot be installed any more.
            Own::Restarts if !state.is_restarting() => match refused {
                Some(why) => app.stands = Own::Failed(why),
                None => run.leaves_the_app(),
            },
            // A newer one may have been found since.
            Own::Asks => app.to = version.unwrap_or_else(|| app.to.clone()),
            _ => {}
        }
    }

    /// The new version could not be installed, and why.
    pub(super) fn own_update_failed(&mut self, why: &str) {
        let app = { self.everything.run.as_mut() }.and_then(|run| run.app.as_mut());
        if let Some(app) = app.filter(|app| app.stands == Own::Restarts) {
            app.stands = Own::Failed(why.to_owned());
        }
    }

    /// The message with "Restart now" and "Later", while this app is about to restart by itself and
    /// there is no sidebar to say so at its foot. `of_run`: a run ends with that. Any other restart
    /// is only said once it counts down.
    fn say_of_restart(&mut self, of_run: bool) {
        let in_foot = self.shows_the_foot();
        let stands = self.updater.versions.stands();
        let said = stands.filter(|stands| !in_foot && (of_run || stands.counts()));
        // Not each second: a screen reader reads all of it.
        let said = said.map(|stands| match stands {
            Stands::In(_) => (true, "Restarts in a few seconds.".to_owned()),
            _ => (false, format!("{}.", stands.words())),
        });
        let Some((counts, words)) = said else {
            if let Some((server, number, _)) = self.everything.restarts.take()
                && let Some(main) = self.server_mut(&server)
            {
                main.dismiss_notice(number);
            }
            return;
        };
        let before = self.everything.restarts.take();
        if let Some(before) = before.as_ref().filter(|(_, _, said)| *said == words) {
            self.everything.restarts = Some(before.clone());
            return;
        }
        let version = self.updates_to().unwrap_or_default();
        let notice = Notice::info(format!("talia {version} is ready"))
            .text(words.clone())
            .other("Later", |main| main.restart_later = true)
            .action("Restart now", |main| main.restart_now = true)
            .stays();
        if let Some((server, number, _)) = before {
            if let Some(main) = self.server_mut(&server)
                && main.has_notice(number)
            {
                main.replace_notice(number, notice);
                self.everything.restarts = Some((server, number, words));
                return;
            }
            // Closed by the person: said once more right before it happens.
            if !counts {
                self.everything.restarts = Some((server, number, words));
                return;
            }
        }
        let server = self.shown_server().to_owned();
        if let Some(main) = self.main_mut() {
            self.everything.restarts = Some((server, main.notify(notice), words));
        }
    }

    /// Once nothing of it goes on any more, to whoever does not have its list open.
    fn tell_the_end(&mut self, run: &Run) {
        self.everything.told = true;
        self.everything.tells = None;
        // The programs of the agents have a message of their own.
        let has_servers = run.steps.iter().any(|step| step.itself != Part::No);
        if self.everything.listed || !(has_servers || run.has_failed()) {
            return;
        }
        let notice = run.told(self.updated_by(Some(run)));
        if let (Some(notice), Some(main)) = (notice, self.main_mut()) {
            main.notify(notice.lasting(SAID));
        }
    }

    /// After a start: how the run went that the start before it began.
    fn tell_how_it_went(&mut self, run: &Run, now: Millis) -> bool {
        let Some(until) = self.everything.tells else {
            return false;
        };
        if self.main().is_none() {
            return false;
        }
        let until = until.unwrap_or(now + SOON);
        self.everything.tells = Some(Some(until));
        // One that failed may be up to date by now.
        let unheard = { run.steps.iter() }
            .filter(|step| step.failure().is_some())
            .any(|step| { self.server_mut(&step.server) }.is_none_or(|main| !is_connected(main)));
        if unheard && now < until {
            return false;
        }
        self.everything.tells = None;
        self.everything.told = true;
        let notice = run.told(self.updated_by(Some(run)));
        if let (Some(notice), Some(main)) = (notice, self.main_mut()) {
            main.notify(notice.lasting(SAID));
        }
        true
    }

    /// A restart now would end something that this app does on another machine.
    pub(super) fn is_updating_others(&self) -> bool {
        self.everything.run.as_ref().is_some_and(Run::needs_the_app)
    }

    /// Writes down what the next start has to say or to follow, whenever that changes: the app may
    /// be replaced, be quit or crash. Only the app that runs alone does.
    pub(super) fn keep_run(&mut self) {
        if !self.updater.is_ours() {
            return;
        }
        let run = self.kept_run();
        if run == self.everything.kept {
            return;
        }
        if let Err(error) = kept::keep(&self.store, run.as_ref()) {
            eprintln!("talia: how the updates of other machines went was not kept: {error}");
        }
        self.everything.kept = run;
    }

    /// What the next start would find.
    #[must_use]
    pub fn kept_run(&self) -> Option<KeptRun> {
        let run = { self.everything.run.as_ref() }.filter(|run| !run.is_through())?;
        let kept = |to: &str, failed: Option<&str>| KeptApp {
            to: to.to_owned(),
            failed: failed.map(str::to_owned),
            replaced: self.updater.is_replaced(),
        };
        let app = { run.app.as_ref() }.map(|app| kept(&app.to, app.failure()));
        let app = app.or_else(|| Some(kept(run.behind.as_deref()?, None)));
        Some(KeptRun {
            goal: run.goal.clone(),
            app,
            steps: run.steps.iter().map(Step::kept).collect(),
            told: self.everything.told,
        })
    }

    /// Once the machines are known: what an earlier start left, whatever it says.
    pub(super) fn take_up_run(&mut self) {
        if self.updater.is_ours()
            && let Some(kept) = kept::take(&self.store)
        {
            self.go_on_with_run(kept);
            self.keep_run();
        }
    }

    pub fn go_on_with_run(&mut self, kept: KeptRun) {
        let this = self.releases.this.clone().unwrap_or_default();
        let mut behind = None;
        let own = |app: KeptApp| {
            let stands = if !releases::offered(&this, &app.to) {
                Own::Done
            } else if let Some(why) = app.failed {
                Own::Failed(why)
            } else if app.replaced {
                Own::Failed("The new version was not installed.".to_owned())
            } else {
                // It was closed before that: the arrow offers it.
                behind = Some(app.to);
                return None;
            };
            Some(OwnStep { to: app.to, stands })
        };
        let app = kept.app.and_then(own);
        self.everything.run = Some(Run {
            steps: kept.steps.into_iter().map(Step::taken_up).collect(),
            app,
            goal: kept.goal,
            behind,
            ..Run::default()
        });
        self.everything.told = kept.told;
        self.everything.tells = (!kept.told).then_some(None);
    }
}

impl Run {
    /// "Retry": the machines of the run before that have nothing to do now stay in it. What failed
    /// says why it cannot be tried again.
    fn keeps(&mut self, before: Run, plan: &Plan) {
        let place = |server: &str| before.steps.iter().position(|step| step.server == server);
        let mut steps = std::mem::take(&mut self.steps);
        for old in &before.steps {
            if steps.iter().any(|step| step.server == old.server) {
                continue;
            }
            let mut step = old.clone();
            if step.failure().is_some() {
                let row = { plan.rows.iter() }.find(|row| row.server.as_ref() == Some(&old.server));
                let why = row.and_then(|row| row.skipped.first().cloned());
                if let Some(why) = why {
                    let itself = step.itself.failure().is_some();
                    let part = if itself {
                        &mut step.itself
                    } else {
                        &mut step.programs
                    };
                    *part = Part::Failed(why);
                }
            }
            steps.push(step);
        }
        steps.sort_by_key(|step| place(&step.server).unwrap_or(usize::MAX));
        self.steps = steps;
        if self.app.is_none() {
            self.app = before.app;
            self.behind = before.behind;
        }
    }

    /// This app stays as it is until the person presses the arrow.
    fn leaves_the_app(&mut self) {
        if let Some(app) = self.app.take() {
            self.behind = Some(app.to);
        }
    }

    /// What is said of it in a message (`getUpdateEverythingToastView`). `well`: when all of it went
    /// well.
    fn told(&self, well: &str) -> Option<Notice> {
        const BEHIND: &str = "This app is not updated yet: see the foot of the sidebar.";
        // This app alone was to be updated, and was closed before: the arrow says it.
        if self.is_empty() {
            return None;
        }
        let mut lines: Vec<String> = Vec::new();
        for step in &self.steps {
            lines.extend(step.failure().map(|why| format!("{}: {why}", step.label)));
        }
        let own = self.app.as_ref().and_then(OwnStep::failure);
        lines.extend(own.map(|why| format!("This app: {why}")));
        let failed = !lines.is_empty();
        let open = self.steps.iter().filter(|step| step.is_open());
        let open: Vec<String> = open.map(|step| step.label.clone()).collect();
        let is = if open.len() == 1 { "is" } else { "are" };
        if !open.is_empty() {
            let names = update::listed(&open);
            lines.push(format!("{names} {is} still being updated."));
        }
        lines.extend(self.behind.as_ref().map(|_| BEHIND.to_owned()));
        let title = match (failed, self.own()) {
            (true, _) => {
                return Some(Notice::error("Not everything was updated").text(lines.join("\n")));
            }
            (false, _) if open.is_empty() => {
                let notice = Notice::success(well);
                let behind = self.behind.is_some();
                return Some(if behind { notice.text(BEHIND) } else { notice });
            }
            (false, Some(Own::Done)) => "This app is updated",
            // It is said when they are done.
            (false, _) => return None,
        };
        Some(Notice::success(title).text(lines.join("\n")))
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
            by_hand: false,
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

    /// None of its agents' programs is behind.
    fn has_new_programs(&self) -> bool {
        let said = !self.server_says().is_empty() && is_connected(self) && !self.is_installing();
        said && update::outdated(self.providers_said()).is_empty()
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
        if step.itself == Part::Waits && !is_connected(self) {
            if now < *step.away.get_or_insert(now + BACK) {
                step.after = Some("its connection".to_owned());
                return;
            }
            // Also where its programs are still said to be installed: nobody hears the end of that.
            step.away = None;
            step.after = None;
            step.itself = Part::Failed(self.why_not_update_server().unwrap_or_default());
            return;
        }
        step.away = None;
        let works = is_connected(self) && self.running_threads() > 0;
        if works && step.itself == Part::Waits && !step.interrupts {
            step.after = Some("its agents".to_owned());
            return;
        }
        match step.itself {
            // The end of an installer is heard a moment after its answer.
            Part::Waits if !self.is_installing() => {
                self.start_quiet_update();
                step.started = now;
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
            step.note = self.updates.run().and_then(|run| run.note.clone());
            step.handed = self.handed_over();
            step.begun = self.begun_there();
        }
    }
}
