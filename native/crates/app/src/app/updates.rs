//! Updating a server and the agents' programs: the state, and what changes it.
//!
//! An update of the server is followed to its end: the lifecycle stream says when a process is
//! ready again, and only one of the new version (or the launcher's word that it did not work)
//! ends it. Nothing here starts an update by itself: every path begins at a press.

pub mod install;

use std::collections::HashSet;
use std::time::Duration;

use rune::{Tx, WakeKey};
use serde_json::{Value, json};
use talia_native_client::connection::{State as Connection, WayOut};
use talia_native_client::failure::Cause;
use talia_native_client::limits::driver_name;
use talia_native_client::time::Millis;
use talia_native_client::updates::{
    self as update, Accepted, Handed, Joined, Method, Offer, Pill, Ran, Ready, Stage, Told, Way,
};
use talia_native_client::usage;
use talia_native_client::{Action, Call, Follow, News, Refusal};

use super::{App, Main, Notice};

const WAKE: WakeKey = WakeKey::new(92);
/// How long a server may take to come back (the launcher's trial and a roll back).
pub(super) const RESUME: Millis = 32 * 60 * 1000;
/// While a server restarts, the connection is tried again this often.
const NUDGE: Millis = 1000;
/// How long the pill of a success stays.
const PASSES: Millis = 3000;
/// An installer of an agent's program can take a while.
const INSTALL: Duration = Duration::from_secs(30 * 60);
/// How often a desktop app is asked again to install what it prepared.
const COMMITS: u8 = 3;
/// A "yes" that comes sooner is the second press of a double press, which has not read the
/// question.
const READING: Millis = 500;
/// After what the session may do could not be read.
const REREAD: Millis = 10_000;

/// An update of the server under way, or one that failed.
pub struct Run {
    /// Which press this is: what an earlier one still hears is not this one's.
    number: u64,
    /// "Box server".
    pub label: String,
    /// The version the server had at the press.
    from: String,
    pub to: String,
    /// `to` is a release of talia.
    talia: bool,
    pub stage: Stage,
    /// What the server says that it waits for, or that it was at one already.
    pub note: Option<String>,
    /// When it was pressed.
    begun: Millis,
    /// It is part of a run over every machine, which says how it went.
    quiet: bool,
    /// Why it did not work.
    pub failed: Option<String>,
    method: Method,
    /// The server says how far it is.
    reports: bool,
    accepted: Option<Accepted>,
    /// When the process that took the update on said it was ready.
    accepted_at: Option<String>,
    ready: Option<Ready>,
    /// The stream of the way back; none between its end and the next.
    lifecycle: Option<u64>,
    /// The server ended it and it was followed again at once: the next time it waits.
    refollowed: bool,
    follow_due: Option<Millis>,
    /// The last that the server said of how far it is, so it took the request.
    progress: Option<Value>,
    deadline: Option<Millis>,
    nudge: Option<Millis>,
    commits: u8,
    /// The message that says why it failed.
    notice: Option<u64>,
}

/// Where an update stands that a machine does over SSH.
pub(super) enum OverSsh {
    /// The machine has not taken it on.
    Begins,
    /// It has, under this id.
    Goes(String),
    /// It says that it is done.
    Done,
}

/// A server and this app that speak different versions of the protocol: which one is the older.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Apart {
    Server(Way),
    App,
}

impl Run {
    pub(crate) fn number(&self) -> u64 {
        self.number
    }

    fn handed(&self, accepted: &Accepted, until: Millis) -> Handed {
        Handed {
            target: accepted.target.clone(),
            update_id: accepted.update_id.clone(),
            to: self.to.clone(),
            talia: self.talia,
            until,
            ssh: self.method == Method::Ssh,
        }
    }

    fn unheard(&self) -> Accepted {
        Accepted::unheard(&self.to, self.progress.as_ref().unwrap_or(&Value::Null))
    }

    /// How far it is, in words.
    #[must_use]
    pub fn says(&self) -> &str {
        self.note.as_deref().unwrap_or(self.stage.words())
    }

    fn version(&self) -> String {
        let name = if self.talia { "talia " } else { "t3@" };
        format!("{name}{}", self.to)
    }
}

#[derive(Default)]
struct Session {
    maintain: bool,
    providers: bool,
}

#[derive(Default)]
pub struct State {
    /// The release of talia that this app is, or goes to: its servers go there too.
    goal: Option<String>,
    /// This app has started the server over SSH and is connected to its machine.
    ours: bool,
    /// What this session may do, once read.
    session: Option<Session>,
    reading: bool,
    /// The last reading failed: it is tried again, at `reread`.
    unread: bool,
    reread: Option<Millis>,
    run: Option<Run>,
    presses: u64,
    /// The question before a desktop app is updated, and since when it is there.
    confirming: Option<Millis>,
    /// The clock on the wall, noted before what happens is taken.
    pub(super) now: Millis,
    /// The instances whose update was asked for and not answered.
    asking: HashSet<String>,
    /// "Update all": how many are still to answer, and how the others went.
    all: Option<(usize, Vec<Ran>)>,
    /// What went wrong in the last "Update all", until a run of everything has taken it.
    pub(super) all_failed: Option<String>,
    /// The server was asked to look for newer programs and has not answered.
    pub(super) looks: bool,
    /// What finished before this is not told (when this app first looked).
    after: Option<String>,
    dismissed: HashSet<String>,
    /// The success that is shown and when it goes.
    passing: Option<(Vec<String>, Millis)>,
    /// Programs that are installed or removed.
    pub installs: install::State,
}

impl State {
    #[must_use]
    pub fn run(&self) -> Option<&Run> {
        self.run.as_ref()
    }

    #[must_use]
    pub fn confirming(&self) -> bool {
        self.confirming.is_some()
    }

    fn session_read(&self) -> bool {
        self.session.is_some()
    }

    /// The session may update the agents' programs.
    #[must_use]
    pub fn may_manage(&self) -> bool {
        self.session.as_ref().is_some_and(|one| one.providers)
    }

    #[must_use]
    pub fn asked(&self, instance: &str) -> bool {
        self.asking.contains(instance)
    }

    #[must_use]
    pub fn updating_all(&self) -> bool {
        self.all.is_some()
    }
}

impl Main {
    /// What the server's version calls for.
    #[must_use]
    pub fn server_offer(&self) -> Option<Offer> {
        let State { goal, ours, .. } = &self.updates;
        let config = self.server_config().value();
        update::offer_to(config, update::APP_VERSION, goal.as_deref(), *ours)
    }

    /// Which end is to be updated, and how, where the server and this app speak different versions
    /// of the protocol.
    pub(crate) fn apart(&self) -> Option<Apart> {
        match self.why_unconnected()?.stop.cause? {
            Cause::Newer => Some(Apart::App),
            Cause::Outdated => {
                let State { goal, ours, .. } = &self.updates;
                let environment = &self.server_config().value()["environment"];
                let way = update::unasked(environment, update::APP_VERSION, goal.as_deref(), *ours);
                Some(Apart::Server(way))
            }
            _ => None,
        }
    }

    /// "Update" of a server that is too old to be asked. Its machine is told, over the SSH
    /// connection by which this app has started it ([`App::replace_servers`]).
    pub(crate) fn update_unasked(&mut self) {
        let runs = |way: &Way| matches!(way, Way::Run { .. });
        let is_told = matches!(self.apart(), Some(Apart::Server(way)) if runs(&way));
        if let Some(goal) = self.updates.goal.clone()
            && is_told
            && !self.server_updating()
        {
            self.begin_run(goal, true, Method::Ssh, false);
        }
    }

    /// Its server is away because an update restarts it: nothing has failed.
    pub(crate) fn restarts_to_update(&self) -> bool {
        let run = { self.updates.run() }.filter(|run| run.failed.is_none());
        !matches!(self.view.connection, Connection::Connected { .. })
            && run.is_some_and(|run| run.stage == Stage::Resuming)
    }

    /// Another release is the one to go to, or this app has started the server over SSH (`ours`)
    /// or not any more. True when that is new.
    pub(super) fn go_for(&mut self, goal: Option<&str>, ours: bool) -> bool {
        if self.updates.goal.as_deref() == goal && self.updates.ours == ours {
            return false;
        }
        self.updates.ours = ours;
        self.updates.goal = goal.map(str::to_owned);
        self.sync_updates();
        true
    }

    /// What the server says it is, or an empty text.
    pub(super) fn server_says(&self) -> String {
        let environment = &self.server_config().value()["environment"];
        let release = &environment["capabilities"]["serverInstallation"]["release"];
        let version = release.as_str().or(environment["serverVersion"].as_str());
        version.unwrap_or_default().trim().to_owned()
    }

    /// "Box server", as the messages name it.
    #[must_use]
    pub fn server_label(&self) -> String {
        let named = self.server_config().value()["environment"]["label"].as_str();
        let name = match (self.environment.as_str(), named) {
            ("", Some(name)) => name,
            ("", None) => return "Server".to_owned(),
            (name, _) => name,
        };
        format!("{name} server")
    }

    /// How many threads have a run that a restart would stop.
    #[must_use]
    pub fn running_threads(&self) -> usize {
        self.runs_now().count()
    }

    /// Each such thread, and when its run was asked for.
    pub(super) fn runs_now(&self) -> impl Iterator<Item = (String, Option<Millis>)> {
        { self.view.shell.threads.iter() }
            .filter(|row| row.is_running())
            .map(|row| (row.id.clone(), row.run.requested))
    }

    /// How many threads run on this provider.
    #[must_use]
    pub fn running_on(&self, instance: &str) -> usize {
        { self.view.shell.threads.iter() }
            .filter(|row| row.is_running() && row.selection.instance_id == instance)
            .count()
    }

    /// The programs that are being installed, or were just asked to be.
    fn installing(&self) -> impl Iterator<Item = &Value> {
        { self.providers_said().as_array().into_iter().flatten() }.filter(|one| {
            let instance = one["instanceId"].as_str().unwrap_or_default();
            update::active(one)
                || self.updates.asked(instance)
                || self.updates.installs.busy(instance)
        })
    }

    /// Why the button that updates the server cannot be pressed now.
    #[must_use]
    pub fn why_not_update_server(&self) -> Option<String> {
        if !matches!(self.view.connection, Connection::Connected { .. }) {
            return Some("Not connected to the server.".to_owned());
        }
        if let Some(what) = self.what_installs() {
            return Some(format!("Wait for {what}"));
        }
        let why = match &self.updates.session {
            Some(session) if session.maintain => return None,
            Some(_) => "This session may not update the server.",
            None if self.updates.unread => "Could not read what this session may do. Trying again.",
            None => "Checking what this session may do…",
        };
        Some(why.to_owned())
    }

    /// "the installation of Antigravity": the restart would end an installer that runs there.
    pub(super) fn what_installs(&self) -> Option<String> {
        let mut names: Vec<String> = Vec::new();
        let mut updating = false;
        for one in self.installing() {
            let instance = one["instanceId"].as_str().unwrap_or_default();
            updating |= update::active(one) || self.updates.asked(instance);
            let name = driver_name(one["driver"].as_str().unwrap_or_default()).to_owned();
            if !names.contains(&name) {
                names.push(name);
            }
        }
        if names.is_empty() {
            return None;
        }
        let what = if updating { "update" } else { "installation" };
        Some(format!("the {what} of {}", update::listed(&names)))
    }

    /// The programs that "Update all" asks for: none of an agent of which one is being installed.
    #[must_use]
    pub fn updatable_at_once(&self) -> Vec<&Value> {
        let busy: HashSet<&str> = { self.installing() }
            .filter_map(|one| one["driver"].as_str())
            .collect();
        { update::one_click(self.providers_said()).into_iter() }
            .filter(|_| !self.server_updating())
            .filter(|one| !busy.contains(one["driver"].as_str().unwrap_or_default()))
            .collect()
    }

    /// The providers of the configuration.
    #[must_use]
    pub fn providers_said(&self) -> &Value {
        &self.server_config().value()["providers"]
    }

    fn provider_said(&self, instance: &str) -> Option<&Value> {
        { self.providers_said().as_array()? }
            .iter()
            .find(|one| one["instanceId"] == instance)
    }

    /// The pill about the updates of the programs.
    #[must_use]
    pub fn update_pill(&self) -> Option<Pill> {
        let after = self.updates.after.as_deref()?;
        update::pill(self.providers_said(), after, &self.updates.dismissed)
    }

    pub fn dismiss_update_pill(&mut self) {
        if let Some(pill) = self.update_pill() {
            self.updates.dismissed.extend(pill.keys);
        }
    }

    /// The configuration changed. What this session may do is read once something could be
    /// updated, and again after a failure.
    pub(crate) fn sync_updates(&mut self) {
        if self.updates.after.is_none() {
            let providers = self.providers_said().as_array();
            self.updates.after = providers.and_then(|all| {
                { all.iter() }
                    .filter_map(|one| one["checkedAt"].as_str())
                    .max()
                    .map(str::to_owned)
            });
        }
        // A failure says nothing of a server that has another version by now.
        let version = self.server_says();
        if let Some(run) = &mut self.updates.run
            && run.from.is_empty()
        {
            run.from.clone_from(&version);
        }
        if let Some(run) = &self.updates.run
            && run.failed.is_some()
            && !version.is_empty()
            && version != run.from
        {
            if let Some(notice) = run.notice {
                self.dismiss_notice(notice);
            }
            self.forget_update();
        }
        let providers = self.providers_said().as_array();
        let something = self.server_offer().is_some()
            || providers.is_some_and(|all| all.iter().any(|one| update::offered(one).is_some()));
        if !something || self.updates.session.is_some() || self.updates.reading {
            return;
        }
        self.read_session();
    }

    /// Reads what this session may do, unless that is known or asked.
    fn need_session(&mut self) {
        if self.updates.session.is_none() && !self.updates.reading && !self.updates.unread {
            self.read_session();
        }
    }

    fn read_session(&mut self) {
        self.updates.reading = true;
        self.with_session(|main, session| {
            main.updates.reading = false;
            main.updates.unread = session.is_none();
            main.updates.session = session.map(|one| Session {
                maintain: update::may_maintain(&one),
                providers: usage::may_answer(&one),
            });
        });
    }

    // ---- The server ----

    /// The press of "Update". A desktop app is asked about first.
    pub fn update_server(&mut self) {
        let Some(offer) = self.server_offer() else {
            return;
        };
        let Way::Run { method, .. } = offer.way else {
            return;
        };
        if offer.denial.is_some()
            || self.why_not_update_server().is_some()
            || self.server_updating()
        {
            return;
        }
        if method == Method::Desktop {
            self.updates.confirming = Some(self.updates.now);
        } else {
            self.start_server_update();
        }
    }

    pub fn answer_update_question(&mut self, yes: bool) {
        let now = self.updates.now;
        let Some(asked) = self.updates.confirming else {
            return;
        };
        if yes && (0..READING).contains(&(now - asked)) {
            return;
        }
        self.updates.confirming = None;
        if yes {
            self.start_server_update();
        }
    }

    /// Whether an agent's program is being installed there.
    pub(super) fn is_installing(&self) -> bool {
        self.installing().next().is_some()
    }

    pub(crate) fn server_updating(&self) -> bool {
        self.updates.run().is_some_and(|run| run.failed.is_none())
    }

    /// Without the question that a press asks first for a desktop app.
    pub(super) fn start_server_update(&mut self) {
        let Some(offer) = self.server_offer() else {
            return;
        };
        let Way::Run { method, progress } = offer.way else {
            return;
        };
        if offer.denial.is_some()
            || self.why_not_update_server().is_some()
            || self.server_updating()
        {
            return;
        }
        let number = self.begin_run(offer.to.clone(), offer.talia, method, progress);
        if method == Method::Ssh {
            // Its machine is told, not the server ([`super::App::replace_servers`]).
            return;
        }
        let payload = update::server_payload(&offer.to);
        if progress {
            let follow = Follow::once(update::UPDATE_SERVER_PROGRESS, payload);
            self.follow(follow, move |main, news| main.server_progress(number, news));
        } else {
            let call = Call::change(update::UPDATE_SERVER, payload)
                .within(Duration::from_millis(RESUME.unsigned_abs()));
            self.call(call, move |main, answer| match answer {
                Ok(result) => main.server_accepted(number, &result),
                Err(refusal) => main.server_refused(number, &refusal, true),
            });
        }
    }

    /// The same for a run over every machine, which says itself how it went (`quiet`).
    pub(super) fn start_quiet_update(&mut self) {
        self.start_server_update();
        if let Some(run) = { self.updates.run.as_mut() }.filter(|run| run.failed.is_none()) {
            run.quiet = true;
        }
    }

    /// The foot of the sidebar says how its update goes, with those of the other machines.
    pub(crate) fn updates_in_a_run(&self) -> bool {
        self.updates.run.as_ref().is_some_and(|run| run.quiet)
    }

    /// The number of the update that takes the place of an earlier one.
    fn begin_run(&mut self, to: String, talia: bool, method: Method, reports: bool) -> u64 {
        self.forget_update();
        self.updates.presses += 1;
        let number = self.updates.presses;
        // Before the request, so that the process that takes it on is known.
        let lifecycle = self.follow_lifecycle(number);
        self.updates.run = Some(Run {
            number,
            label: self.server_label(),
            from: self.server_says(),
            to,
            talia,
            stage: Stage::Downloading,
            note: None,
            begun: self.updates.now,
            quiet: false,
            failed: None,
            method,
            reports,
            accepted: None,
            accepted_at: None,
            ready: None,
            lifecycle: Some(lifecycle),
            refollowed: false,
            follow_due: None,
            progress: None,
            deadline: None,
            nudge: None,
            commits: 0,
            notice: None,
        });
        number
    }

    /// The update that the server has taken on, for an app that restarts meanwhile. None also of a
    /// desktop app, which this app still has to tell to install.
    pub(super) fn handed_over(&self) -> Option<Handed> {
        let run = { self.updates.run.as_ref() }.filter(|run| run.failed.is_none())?;
        let accepted = { run.accepted.as_ref() }.filter(|one| !one.desktop)?;
        Some(run.handed(accepted, run.deadline?))
    }

    /// The same where the server only said so far that it is at it: it goes on without this app, so
    /// the next start can follow it.
    pub(super) fn begun_there(&self) -> Option<Handed> {
        let run = { self.updates.run.as_ref() }.filter(|run| run.failed.is_none())?;
        let is_asked = !matches!(run.method, Method::Desktop | Method::Ssh);
        if !is_asked || run.accepted.is_some() || run.progress.is_none() {
            return None;
        }
        let begun = run.unheard();
        // Only a server that says which update it is has a word on it later.
        begun.update_id.as_ref()?;
        Some(run.handed(&begun, run.begun + RESUME))
    }

    /// Its server runs the version of `goal`, or a newer one.
    pub(super) fn has_reached(&self, goal: Option<&str>) -> bool {
        matches!(self.view.connection, Connection::Connected { .. })
            && update::reached(self.server_config().value(), update::APP_VERSION, goal)
    }

    /// It does, whatever an update of it said: that is through.
    pub(super) fn update_is_there(&mut self) {
        let Some(run) = &self.updates.run else {
            return;
        };
        let (notice, goes) = (run.notice, run.failed.is_none() && !run.quiet);
        let title = format!("{} updated", run.label);
        let words = format!("{} runs there now.", run.version());
        self.forget_update();
        if let Some(notice) = notice {
            self.dismiss_notice(notice);
        }
        if goes {
            self.notify(Notice::success(title).text(words));
        }
    }

    /// An update that the server took on before this app restarted is followed to its end.
    pub(super) fn follow_handed_over(&mut self, handed: Handed) {
        let joined = { handed.update_id.is_none() && handed.talia }.then(|| Joined {
            to: handed.to.clone(),
            talia: true,
        });
        let method = match handed.ssh {
            true => Method::Ssh,
            false => Method::BootService,
        };
        let number = self.begin_run(handed.to, handed.talia, method, true);
        let accepted = Accepted {
            target: handed.target,
            desktop: false,
            update_id: handed.update_id,
            token: None,
            // Which process took it on is not known any more.
            unheard: true,
            joined,
        };
        if let Some(run) = self.run_of(number) {
            run.stage = Stage::Resuming;
            run.deadline = Some(handed.until);
            run.quiet = true;
            run.accepted = Some(accepted);
        }
    }

    fn follow_lifecycle(&mut self, number: u64) -> u64 {
        let lifecycle = Follow::always(update::LIFECYCLE, json!({}));
        self.follow(lifecycle, move |main, news| match news {
            News::Values(events) => {
                for ready in events.iter().filter_map(Ready::read) {
                    main.server_ready(number, ready);
                }
            }
            News::Ended(_) => main.lifecycle_ended(number),
            News::Again => {}
        })
    }

    /// A server that stops can end the stream; the next one is to be heard all the same.
    fn lifecycle_ended(&mut self, number: u64) {
        let Some(run) = self.run_of(number) else {
            return;
        };
        run.lifecycle = None;
        // A second end without a word between waits, so that a server that refuses is not asked
        // without pause.
        if !std::mem::replace(&mut run.refollowed, true) {
            self.follow_again(number);
        }
    }

    fn follow_again(&mut self, number: u64) {
        let lifecycle = self.follow_lifecycle(number);
        if let Some(run) = self.run_of(number) {
            run.lifecycle = Some(lifecycle);
            run.follow_due = None;
        }
    }

    /// The server was paired again: the update goes on, heard over the new connection.
    pub(super) fn take_over_updates(&mut self, old: State) {
        self.updates.after = old.after;
        self.updates.dismissed = old.dismissed;
        self.updates.presses = old.presses;
        self.take_over_installs(old.installs);
        let Some(mut run) = old.run else {
            return;
        };
        run.lifecycle = None;
        run.nudge = None;
        let number = run.number;
        // A machine that is asked over SSH is asked again by itself.
        let unheard = run.failed.is_none() && run.accepted.is_none() && run.method != Method::Ssh;
        // What the old connection was asked to say is lost with it.
        let taken = run.method != Method::Desktop && (run.progress.is_some() || !run.reports);
        let running = run.failed.is_none();
        let accepted = run.unheard();
        self.updates.run = Some(run);
        if running {
            self.follow_again(number);
        }
        if unheard && taken {
            self.accept(number, accepted);
        } else if unheard {
            let why = "The connection was replaced before the server accepted the update.";
            self.server_failed(number, why.to_owned());
        }
    }

    fn run_of(&mut self, number: u64) -> Option<&mut Run> {
        { self.updates.run.as_mut() }.filter(|run| run.number == number && run.failed.is_none())
    }

    fn server_progress(&mut self, number: u64, news: News) {
        let Some(run) = self.run_of(number) else {
            return;
        };
        match news {
            News::Values(events) => {
                for event in events {
                    if event["type"] == "complete" {
                        self.server_accepted(number, &event["result"]);
                    } else if let Some(run) = self.run_of(number) {
                        if event["stage"] == "installing" {
                            run.stage = Stage::Installing;
                        } else {
                            run.stage = Stage::Downloading;
                        }
                        run.note = event["note"].as_str().map(str::to_owned);
                        run.progress = Some(event);
                    }
                }
            }
            // After the last event nothing that the stream says matters.
            News::Ended(_) if run.accepted.is_some() => {}
            News::Ended(Some(refusal)) => {
                let progressed = run.progress.is_some();
                self.server_refused(number, &refusal, progressed);
            }
            News::Ended(None) => {
                let why = format!(
                    "The {} update ended before the server accepted the restart.",
                    run.version()
                );
                self.server_failed(number, why);
            }
            News::Again => {}
        }
    }

    /// `handed`: a broken connection may mean that the server restarts already.
    fn server_refused(&mut self, number: u64, refusal: &Refusal, handed: bool) {
        let Some(run) = self.run_of(number) else {
            return;
        };
        let gone = update::lost(refusal) || update::interrupted(refusal);
        if handed && gone && run.method != Method::Desktop {
            let accepted = run.unheard();
            self.accept(number, accepted);
        } else if update::is_at_one(refusal) && run.method != Method::Desktop {
            // Another window or person was quicker, or this app before it was closed.
            run.note = Some("It is updating already…".to_owned());
            let accepted = Accepted::joined(&run.to, run.talia);
            self.accept(number, accepted);
        } else {
            self.server_failed(number, update::words(refusal));
        }
    }

    fn server_accepted(&mut self, number: u64, result: &Value) {
        if let Some(accepted) = Accepted::read(result) {
            self.accept(number, accepted);
        } else {
            let why = "The server's answer to the update could not be read.".to_owned();
            self.server_failed(number, why);
        }
    }

    fn accept(&mut self, number: u64, accepted: Accepted) {
        let now = self.updates.now;
        let Some(run) = self.run_of(number) else {
            return;
        };
        // Its machine fetches the new version now, while the server runs on.
        if run.method != Method::Ssh {
            run.stage = Stage::Resuming;
        }
        if accepted.joined.is_none() {
            run.note = None;
        }
        // From now, not from the next look at the clock: a server that is not shown has none.
        if now > 0 {
            run.deadline.get_or_insert(now + RESUME);
        }
        if !run.talia && accepted.joined.is_none() {
            run.to.clone_from(&accepted.target);
        }
        run.accepted = Some(accepted.clone());
        if let Some(token) = accepted.token {
            // What the process that prepared it said before is not its answer to the commit.
            run.ready = None;
            self.commit_desktop(number, &token);
        }
        self.check_resumed(number);
    }

    fn commit_desktop(&mut self, number: u64, token: &str) {
        let Some(run) = self.run_of(number) else {
            return;
        };
        run.commits += 1;
        let call = Call::change(update::COMMIT_DESKTOP, update::commit_payload(token));
        self.call(call, move |main, answer| {
            if let Err(refusal) = answer
                && !update::lost(&refusal)
                && !update::interrupted(&refusal)
            {
                main.server_failed(number, update::words(&refusal));
            }
        });
    }

    fn server_ready(&mut self, number: u64, ready: Ready) {
        let Some(run) = self.run_of(number) else {
            return;
        };
        let knows = { run.accepted.as_ref() }.is_some_and(|one| one.joined.is_none());
        if !knows && run.accepted_at.is_none() {
            run.accepted_at = Some(ready.at.clone());
        }
        run.ready = Some(ready);
        run.refollowed = false;
        self.check_resumed(number);
    }

    fn check_resumed(&mut self, number: u64) {
        let Some(run) = self.run_of(number) else {
            return;
        };
        let (Some(accepted), Some(ready)) = (&run.accepted, &run.ready) else {
            return;
        };
        if !ready.ends(accepted, run.accepted_at.as_deref()) {
            return;
        }
        if accepted.token.is_some() && ready.version != accepted.target {
            let token = accepted.token.clone().unwrap_or_default();
            let commits = run.commits;
            run.ready = None;
            if commits < COMMITS {
                self.commit_desktop(number, &token);
            } else {
                let why = "The desktop app resumed without installing the prepared update.";
                self.server_failed(number, why.to_owned());
            }
            return;
        }
        match ready.check(accepted) {
            Err(why) => self.server_failed(number, why),
            Ok(()) => {
                let words = if accepted.desktop {
                    format!("Desktop app relaunched on {}.", accepted.target)
                } else if run.talia || accepted.joined.is_some() {
                    let runs = ready.release.as_ref().unwrap_or(&run.to);
                    let name = if run.talia { "talia " } else { "t3@" };
                    format!("{name}{runs} runs there now.")
                } else {
                    format!("Reconnected on t3@{}.", accepted.target)
                };
                let title = format!("{} updated", run.label);
                let quiet = run.quiet;
                self.forget_update();
                if !quiet {
                    self.notify(Notice::success(title).text(words));
                }
            }
        }
    }

    fn server_failed(&mut self, number: u64, why: String) {
        let Some(run) = self.run_of(number) else {
            return;
        };
        run.failed = Some(why.clone());
        run.deadline = None;
        run.nudge = None;
        run.follow_due = None;
        let title = format!("{} update failed", run.label);
        let quiet = run.quiet;
        if let Some(lifecycle) = run.lifecycle.take() {
            self.unfollow(lifecycle);
        }
        if quiet {
            return;
        }
        let notice = self.notify(Notice::error(title).text(why));
        if let Some(run) = &mut self.updates.run {
            run.notice = Some(notice);
        }
    }

    /// Puts a finished or failed update away.
    pub fn forget_update(&mut self) {
        if let Some(lifecycle) = self.updates.run.take().and_then(|run| run.lifecycle) {
            self.unfollow(lifecycle);
        }
    }

    /// The update that this app has a machine do over SSH: the release it goes to, and where it
    /// stands.
    pub(super) fn replaced_over_ssh(&self) -> Option<(String, OverSsh)> {
        let run = { self.updates.run.as_ref() }
            .filter(|run| run.failed.is_none() && run.method == Method::Ssh)?;
        let stands = match &run.accepted {
            None => OverSsh::Begins,
            Some(accepted) => match &accepted.update_id {
                Some(id) => OverSsh::Goes(id.clone()),
                None => OverSsh::Done,
            },
        };
        Some((run.to.clone(), stands))
    }

    /// Its machine has taken the update on, so it goes on without this app. The new server says
    /// how it ended, or its machine does.
    pub(crate) fn taken_over_ssh(&mut self, number: u64, id: String) {
        let accepted = Accepted {
            target: String::new(),
            desktop: false,
            update_id: Some(id),
            token: None,
            unheard: true,
            joined: None,
        };
        self.accept(number, accepted);
    }

    /// Its machine says that it is done. Where nothing had to be restarted for it, no server says
    /// so, and what the server is has to do.
    pub(super) fn done_over_ssh(&mut self, number: u64) {
        let Some(run) = self.run_of(number) else {
            return;
        };
        run.stage = Stage::Resuming;
        let accepted = Accepted::joined(&run.to, run.talia);
        self.accept(number, accepted);
    }

    pub(crate) fn failed_over_ssh(&mut self, number: u64, why: String) {
        self.server_failed(number, why);
    }

    // ---- The agents' programs ----

    /// The press of a card's button: "Update now", "Install v1", "Reinstall".
    pub fn update_provider(&mut self, instance: &str) {
        // A restart of the server would end the installer, and one installer at a time.
        if !self.updates.may_manage()
            || self.updates.asked(instance)
            || self.updates.installs.busy(instance)
            || self.server_updating()
        {
            return;
        }
        let Some(provider) = self.provider_said(instance) else {
            return;
        };
        if update::active(provider) {
            return;
        }
        let target = match update::offered(provider) {
            Some(update::Offered::Install(version)) => Some(version),
            Some(update::Offered::Update { .. }) => None,
            None => return,
        };
        let driver = provider["driver"].as_str().unwrap_or_default().to_owned();
        self.ask_update(
            instance,
            &driver.clone(),
            target.as_deref(),
            move |main, answer| {
                let Err(refusal) = answer else { return };
                let name = driver_name(&driver);
                let notice = if update::lost(&refusal) {
                    let title = format!("Connection lost while updating {name}");
                    Notice::warning(title).text(update::MAY_STILL_RUN)
                } else {
                    let title = format!("Could not update {name}");
                    Notice::error(title).text(update::words(&refusal))
                };
                main.notify(notice);
            },
        );
    }

    fn ask_update(
        &mut self,
        instance: &str,
        driver: &str,
        target: Option<&str>,
        then: impl FnOnce(&mut Self, Result<Value, Refusal>) + 'static,
    ) {
        self.updates.asking.insert(instance.to_owned());
        let payload = update::provider_payload(driver, instance, target);
        let call = Call::change(update::UPDATE_PROVIDER, payload).within(INSTALL);
        let instance = instance.to_owned();
        self.call(call, move |main, answer| {
            main.updates.asking.remove(&instance);
            then(main, answer);
        });
    }

    /// The press of "Update all": every program that one press can update.
    pub fn update_all_providers(&mut self) {
        if !self.updates.may_manage() || self.updates.updating_all() {
            return;
        }
        let candidates: Vec<(String, String)> = { self.updatable_at_once().into_iter() }
            .filter_map(|one| {
                let instance = one["instanceId"].as_str()?.to_owned();
                Some((instance, one["driver"].as_str()?.to_owned()))
            })
            .collect();
        if candidates.is_empty() {
            return;
        }
        self.updates.all = Some((candidates.len(), Vec::new()));
        self.updates.all_failed = None;
        for (instance, driver) in candidates {
            let (of, asked) = (driver.clone(), instance.clone());
            self.ask_update(&instance, &driver, None, move |main, answer| {
                let run = update::ran(&of, &asked, &main.environment, &answer);
                let Some((left, runs)) = &mut main.updates.all else {
                    return;
                };
                runs.push(run);
                *left -= 1;
                if *left > 0 {
                    return;
                }
                let runs = main.updates.all.take().map(|(_, runs)| runs);
                if let Some((told, title, words)) = runs.and_then(|runs| update::run_summary(&runs))
                {
                    let notice = match told {
                        Told::Success => Notice::success(title),
                        Told::Warning => Notice::warning(title),
                        Told::Error => Notice::error(title),
                    };
                    if !matches!(told, Told::Success) {
                        main.updates.all_failed = Some(words.clone());
                    }
                    main.notify(notice.text(words));
                }
            });
        }
    }

    // ---- Time ----

    /// What waits for time in an update of the server and in reading the session; also of a server
    /// that is not shown. True when something that is drawn changed, and when to look again.
    fn tick_server_update(&mut self, now: Millis) -> (bool, Option<Millis>) {
        let mut changed = false;
        let mut due: Option<Millis> = None;
        let mut at = |when: Millis| due = Some(due.map_or(when, |one| one.min(when)));
        let lost = matches!(
            self.view.connection,
            Connection::Waiting { .. } | Connection::Blocked { .. }
        );
        // Trying again would fail again: another protocol version, not a session that ran out.
        // Over SSH its machine is told, and until that is done the server is the old one.
        let by_ssh = { self.updates.run.as_ref() }.is_some_and(|run| run.method == Method::Ssh);
        let hopeless = match &self.view.connection {
            Connection::Blocked { reason, .. }
                if by_ssh && reason.stop.cause == Some(Cause::Outdated) =>
            {
                None
            }
            Connection::Blocked { reason, way_out } if *way_out != WayOut::Pair => {
                Some(reason.to_string())
            }
            _ => None,
        };
        let (mut retry, mut follow) = (false, false);
        let mut failed = None;
        if let Some(run) = &mut self.updates.run
            && run.failed.is_none()
        {
            if run.lifecycle.is_none() {
                let due = *run.follow_due.get_or_insert(now + NUDGE);
                if due <= now {
                    follow = true;
                } else {
                    at(due);
                }
            }
            if lost && run.method == Method::Ssh && run.accepted.is_some() {
                changed |= run.stage != Stage::Resuming;
                run.stage = Stage::Resuming;
            }
            if run.accepted.is_some() || run.stage == Stage::Resuming {
                let deadline = *run.deadline.get_or_insert(now + RESUME);
                if let Some(reason) = hopeless {
                    failed = Some((run.number, reason));
                } else if now >= deadline {
                    let why = format!(
                        "Could not confirm that the server resumed on {}. Reconnect to check \
                         the update outcome.",
                        run.version()
                    );
                    failed = Some((run.number, why));
                } else {
                    at(deadline);
                    if !lost {
                        run.nudge = None;
                    } else if run.nudge.is_some_and(|due| due <= now) {
                        run.nudge = None;
                        retry = true;
                    } else {
                        at(*run.nudge.get_or_insert(now + NUDGE));
                    }
                }
            }
        }
        if retry {
            self.act(Action::RetryNow);
        }
        if follow && let Some(number) = self.updates.run.as_ref().map(|run| run.number) {
            self.follow_again(number);
        }
        if let Some((number, why)) = failed {
            self.server_failed(number, why);
            changed = true;
        }
        if self.updates.unread && !self.updates.reading {
            let due = *self.updates.reread.get_or_insert(now + REREAD);
            if due <= now {
                self.updates.reread = None;
                self.read_session();
            } else {
                at(due);
            }
        }
        (changed, due)
    }

    /// The success that the pill shows goes by itself.
    fn tick_pill(&mut self, now: Millis) -> (bool, Option<Millis>) {
        let mut changed = false;
        let mut due = None;
        match self.update_pill().filter(|pill| pill.passes) {
            Some(pill) => match &self.updates.passing {
                Some((keys, until)) if *keys == pill.keys => {
                    if *until <= now {
                        self.updates.passing = None;
                        self.updates.dismissed.extend(pill.keys);
                        changed = true;
                    } else {
                        due = Some(*until);
                    }
                }
                _ => {
                    self.updates.passing = Some((pill.keys, now + PASSES));
                    due = Some(now + PASSES);
                }
            },
            None => self.updates.passing = None,
        }
        (changed, due)
    }
}

impl App {
    /// What the server of this machine can go to by itself: one that is replaced with this app has
    /// nothing of its own to update.
    pub(crate) fn server_offer_of(&self, id: &str) -> Option<Offer> {
        let screen = self.screen_of(id)?;
        { screen.server_offer() }.filter(|_| !self.here.ends_with_the_app(id))
    }

    /// The same of one that this app cannot talk to.
    pub(crate) fn apart_of(&self, id: &str) -> Option<Apart> {
        let apart = self.screen_of(id)?.apart()?;
        let is_own = self.here.ends_with_the_app(id);
        (!is_own || apart == Apart::App).then_some(apart)
    }
}

pub(super) fn tick(app: &mut App, now: Millis, tx: &mut Tx) -> bool {
    let mut changed = false;
    let mut due: Vec<Millis> = Vec::new();
    if let Some(main) = app.main_mut() {
        for (one, next) in [main.tick_server_update(now), main.tick_pill(now)] {
            changed |= one;
            due.extend(next);
        }
    }
    for (_, main) in app.machines.parked_mut() {
        let (one, next) = main.tick_server_update(now);
        changed |= one;
        due.extend(next);
    }
    if let Some(due) = due.into_iter().min() {
        tx.wake_at_unix_key(WAKE, due);
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Server;

    fn asked(main: &Main) -> &[Action] {
        match &main.server {
            Server::Scripted(actions) => actions,
            Server::Live(_) => &[],
        }
    }

    fn run(method: Method) -> Run {
        Run {
            number: 1,
            label: "Box server".to_owned(),
            from: "0.1.16".to_owned(),
            to: "0.1.17".to_owned(),
            talia: false,
            stage: Stage::Downloading,
            note: None,
            begun: 0,
            quiet: false,
            failed: None,
            method,
            reports: true,
            accepted: None,
            accepted_at: None,
            ready: None,
            lifecycle: Some(7),
            refollowed: false,
            follow_due: None,
            progress: Some(json!({})),
            deadline: None,
            nudge: None,
            commits: 0,
            notice: None,
        }
    }

    #[test]
    fn this_app_waits_until_the_machine_has_taken_an_update_over_ssh_on() {
        let mut main = Main::new(Server::Scripted(Vec::new()));
        main.updates.now = 1;
        main.updates.run = Some(Run {
            talia: true,
            progress: None,
            ..run(Method::Ssh)
        });
        assert!(main.handed_over().is_none() && main.begun_there().is_none());
        main.taken_over_ssh(1, "this".to_owned());
        let handed = main.handed_over().expect("handed over");
        assert!(handed.ssh);
        assert_eq!(handed.update_id.as_deref(), Some("this"));
        assert_eq!(
            main.updates.run().map(|run| run.stage),
            Some(Stage::Downloading)
        );

        // The next start asks the machine again.
        let mut next = Main::new(Server::Scripted(Vec::new()));
        next.follow_handed_over(handed);
        let (to, stands) = next.replaced_over_ssh().expect("over SSH");
        assert_eq!(to, "0.1.17");
        assert!(matches!(stands, OverSsh::Goes(id) if id == "this"));
        let number = next.updates.run().expect("the update").number();
        next.done_over_ssh(number);
        assert!(matches!(next.replaced_over_ssh(), Some((_, OverSsh::Done))));
    }

    #[test]
    fn pairing_again_keeps_the_update_and_follows_it_on_the_new_connection() {
        let take = |method| {
            let old = State {
                run: Some(run(method)),
                presses: 1,
                ..State::default()
            };
            let mut main = Main::new(Server::Scripted(Vec::new()));
            main.take_over_updates(old);
            main
        };
        let main = take(Method::Respawn);
        let kept = main.updates.run().expect("the update");
        assert_eq!((kept.stage, &kept.failed), (Stage::Resuming, &None));
        assert!(asked(&main).iter().any(|one| {
            matches!(one, Action::Follow { follow, .. } if follow.method == update::LIFECYCLE)
        }));
        // A desktop app that had not prepared anything yet was never told to install.
        let main = take(Method::Desktop);
        assert!(main.updates.run().is_some_and(|run| run.failed.is_some()));
    }
}
