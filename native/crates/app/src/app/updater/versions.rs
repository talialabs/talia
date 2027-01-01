//! Updates out of a folder on this computer ([`talia_native_client::updater::versions`]), for
//! whoever builds talia: the app finds a new version by itself while it runs, says so with the
//! line of what is new, and one press restarts it into that. Without the folder nothing is
//! looked for, and all of this is as if it were not there.
//!
//! Also the restart that begins by itself: it counts down, and what it waits for is said.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use rune::{Latest, Tx, WakeKey, Waker};
use talia_native_client::connection::State as Connection;
use talia_native_client::first_run::Status as Local;
use talia_native_client::releases::Newer;
use talia_native_client::time::Millis;
use talia_native_client::updater::fetch::Source;
use talia_native_client::updater::states::Status;
use talia_native_client::updater::versions::{self, Needs};

use crate::app::dictation::Spoken;
use crate::app::notices::Notice;
use crate::app::{App, Main};

pub(crate) const WAKE: WakeKey = WakeKey::new(258);
/// How often the folder is looked at.
const LOOK: Millis = 10_000;
/// How often it is looked whether there is one.
const RARELY: Millis = 60 * 1_000;
/// Upstream's `UPDATE_RESTART_DELAY_MS`. Nothing may come between in that time: an agent that is asked
/// to go on by a message that waited is between two turns for a moment.
const COUNTDOWN: Millis = 5_000;
/// How often it is looked whether somebody is back.
const AWAY: Millis = 5_000;
const SECOND: Millis = 1_000;
/// How long dictated words may take to be written down.
const WORDS: Millis = 20_000;
const SAID: Millis = 20_000;

/// Runs of agents on the server that ends with the app: the server, the thread, and when it was asked
/// for. A later run of the same thread is another one.
pub type Works = HashSet<(String, String, Option<Millis>)>;

/// How the restart stands that begins by itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stands {
    /// It begins in so many seconds.
    In(i64),
    /// So many agents work, and the person did not agree that they are interrupted.
    Agents(usize),
    /// It is not known whether agents work.
    Unheard,
    /// This app updates other machines.
    Others,
    /// Nobody is at the computer, or the window is closed.
    Away,
    Dictates,
    /// This is on the screen and nowhere else.
    Unsent(String),
    /// The keyboard is in a field whose words are not kept.
    Field,
    /// A dialog is open.
    Open,
}

impl Stands {
    #[must_use]
    pub fn counts(&self) -> bool {
        matches!(self, Self::In(_))
    }

    #[must_use]
    pub fn words(&self) -> String {
        match self {
            Self::In(1) => "Restarts in 1 second".to_owned(),
            Self::In(seconds) => format!("Restarts in {seconds} seconds"),
            Self::Agents(1) => "Restarts when 1 agent is done".to_owned(),
            Self::Agents(count) => format!("Restarts when {count} agents are done"),
            Self::Unheard => "Restarts when the server on this computer answers".to_owned(),
            Self::Others => "Restarts when the other machines are updated".to_owned(),
            Self::Away => "Restarts when you are back".to_owned(),
            Self::Dictates => "Restarts when you have finished dictating".to_owned(),
            Self::Unsent(what) => format!("Restarts when you have sent or discarded {what}"),
            Self::Field => "Restarts when you have left the field you write in".to_owned(),
            Self::Open => "Restarts when you have closed what is open".to_owned(),
        }
    }
}

struct Wait {
    /// Since when nothing is in the way.
    since: Option<Millis>,
    stands: Stands,
}

#[derive(Default)]
pub struct Versions {
    /// The folder to look in. None: nowhere.
    pub folder: Option<PathBuf>,
    /// None: there is no such folder.
    look: Latest<Option<Option<Newer>>>,
    due: Option<Millis>,
    /// What the version that lies ready asks for. None: it is not out of a folder.
    pub(super) needs: Option<Needs>,
    /// The versions the person was told of, and why they cannot be installed.
    told: Vec<(String, Option<String>)>,
    /// The version that could not be taken, which is said once.
    pub(super) failed: Option<String>,
    /// The restart under way was not asked about: no agent worked. Whether the person had chosen to
    /// wait for that.
    pub(super) unasked: Option<bool>,
    /// What that restart ends, as it was when it began.
    ends: Vec<String>,
    /// The app restarts by itself, as soon as it may.
    waits: Option<Wait>,
    /// The person agreed that these are interrupted.
    agreed: Works,
    /// What in the window is in the way, as it was last looked at.
    in_use: Option<Stands>,
    /// When that was.
    looked: Option<Millis>,
    /// The window is to be looked at: nothing else is in the way.
    look_at_window: bool,
    /// The countdown is over: the restart begins, unless that look finds something.
    counted: bool,
    /// When it is looked again.
    again: Option<Millis>,
    /// Until when dictated words are waited for.
    words: Option<Millis>,
}

impl Versions {
    pub(in crate::app) fn set_waker(&self, waker: Waker) {
        self.look.set_waker(waker);
    }

    /// What the version that lies ready asks for, where it is out of a folder.
    #[must_use]
    pub fn needs(&self) -> Option<Needs> {
        self.needs
    }

    /// The app restarts by itself, as soon as it may.
    #[must_use]
    pub fn waits(&self) -> bool {
        self.waits.is_some()
    }

    /// How that restart stands.
    #[must_use]
    pub fn stands(&self) -> Option<&Stands> {
        self.waits.as_ref().map(|wait| &wait.stands)
    }

    /// When the restart that waits is to be looked at again.
    pub(in crate::app) fn again(&self) -> Option<Millis> {
        self.again.filter(|_| self.waits.is_some())
    }

    /// Whether the window is to be looked at now, said once.
    pub(crate) fn takes_a_look(&mut self) -> bool {
        std::mem::take(&mut self.look_at_window)
    }

    /// The person decided something else.
    pub(in crate::app) fn wait_no_more(&mut self) {
        self.ends_the_wait();
        self.agreed.clear();
    }

    fn ends_the_wait(&mut self) {
        self.waits = None;
        self.in_use = None;
        self.looked = None;
        self.look_at_window = false;
        self.counted = false;
        self.again = None;
        self.words = None;
    }

    pub(in crate::app) fn look_now(&mut self) {
        self.due = None;
    }
}

/// Where `release` is taken from: `usual`, or the folder it lies in.
pub(super) fn source(release: Option<&Newer>, usual: &Arc<Source>) -> Arc<Source> {
    let folder = release.and_then(|release| release.folder.clone());
    folder.map_or_else(|| usual.clone(), |folder| Arc::new(Source::folder(folder)))
}

fn ready_title(version: &str) -> String {
    format!("Update {version} is ready")
}

fn is_heard(main: &Main) -> bool {
    let shell = &main.view.shell;
    matches!(main.view.connection, Connection::Connected { .. }) && shell.loaded && !shell.copied
}

impl App {
    /// The screens of all servers, also while the page that adds one is shown and has none.
    pub(super) fn screens_to_ask(&self) -> Vec<(&str, &Main)> {
        match self.main() {
            Some(main) => self.every_screen(main).collect(),
            None => self.machines.every_parked_by_id().collect(),
        }
    }

    /// Right before the quit: agents that began to work since the press are asked about, or
    /// waited for again.
    pub(super) fn stops_agents_unasked(&mut self) -> bool {
        let unasked = self.updater.versions.unasked;
        let Some(waited) = unasked.filter(|_| !self.stops_only_agreed()) else {
            return false;
        };
        if waited {
            self.begin_the_wait();
        } else {
            self.updater.asking = true;
        }
        true
    }

    /// What a restart loses of what is written, and whether it leaves other machines alone.
    fn restart_ends(&self) -> Vec<String> {
        let screens = self.screens_to_ask().into_iter();
        let written = screens.flat_map(|(server, screen)| {
            let lost = screen.only_on_screen().into_iter();
            lost.map(move |what| format!("{server}: {what}"))
        });
        let others = self.is_updating_others().then(|| "the updates".to_owned());
        written.chain(others).collect()
    }

    /// Notes it when the restart begins.
    pub(super) fn note_what_ends(&mut self) {
        self.updater.versions.ends = self.restart_ends();
    }

    /// The window can be used until the quit where nobody was asked. What was begun there since is
    /// waited for.
    pub(super) fn waits_for_what_began(&mut self) -> bool {
        let versions = &self.updater.versions;
        let began = |what: &String| !versions.ends.contains(what);
        let waits = versions.unasked.is_some() && self.restart_ends().iter().any(began);
        if waits {
            self.begin_the_wait();
        }
        waits
    }

    /// The same after a quit that waited for files or for an answer. True when the app stays.
    pub(in crate::app) fn stays_for_agents(&mut self, tx: &mut Tx) -> bool {
        if !self.updater.is_replaced() || !self.stops_agents_unasked() {
            return false;
        }
        self.updater.stays();
        tx.cancel_quit();
        true
    }

    /// Whether it is known that a restart stops no agent.
    pub(in crate::app) fn is_quiet(&self) -> bool {
        self.hears_who_works() && self.threads_running().0 == 0
    }

    fn hears_who_works(&self) -> bool {
        let ends = |server: &str| self.here.ends_with_the_app(server);
        { self.screens_to_ask().into_iter() }
            .all(|(server, screen)| !ends(server) || is_heard(screen))
    }

    /// What a restart now would interrupt.
    #[must_use]
    pub fn works_here(&self) -> Works {
        let mut works = Works::new();
        for (server, screen) in self.screens_to_ask() {
            if self.here.ends_with_the_app(server) {
                let runs = screen.runs_now();
                works.extend(runs.map(|(thread, asked)| (server.to_owned(), thread, asked)));
            }
        }
        works
    }

    /// How many agents a restart would stop without the person's leave.
    fn stops_unagreed(&self) -> usize {
        let agreed = &self.updater.versions.agreed;
        self.works_here().difference(agreed).count()
    }

    /// Whether it is known that a restart stops no agent but those that the person agreed to.
    fn stops_only_agreed(&self) -> bool {
        self.hears_who_works() && self.stops_unagreed() == 0
    }

    /// "Install": one press where that stops nobody's work, the question where it does or where
    /// that is not known. What GitHub released is asked about as before.
    pub(in crate::app) fn begin_restart(&mut self) {
        if self.updater.preparing {
            return;
        }
        self.updater.versions.wait_no_more();
        self.updater.asking = self.updater.ready.is_some();
        if self.updater.versions.needs.is_some() && self.is_quiet() {
            self.updater.versions.unasked = Some(false);
            self.restart();
        }
    }

    /// The person has just said that this app restarts: only agents that work are asked about.
    pub(in crate::app) fn restart_as_told(&mut self) {
        self.begin_restart();
        if self.updater.asking && self.is_quiet() {
            self.updater.versions.unasked = Some(false);
            self.restart();
        }
    }

    /// The app restarts by itself, as soon as it may. `agreed`: what the person agreed to interrupt.
    pub fn restart_when_free(&mut self, agreed: Works) {
        self.updater.versions.wait_no_more();
        self.updater.versions.agreed = agreed;
        self.begin_the_wait();
    }

    fn begin_the_wait(&mut self) {
        // One message about it is enough, and these ask for a press that is not needed any more.
        let version = self.updater.update().and_then(|update| update.version());
        let ready = ready_title(version.unwrap_or_default());
        for server in self.all_servers() {
            if let Some(main) = self.server_mut(&server) {
                main.dismiss_titled(&ready);
                main.dismiss_titled(super::DOWNLOADED);
            }
        }
        self.updater.versions.waits = Some(Wait {
            since: None,
            stands: Stands::Unheard,
        });
        self.tend_the_wait(self.time());
    }

    /// What is in the way of the restart, the longest first. Whoever only moves the mouse is not.
    fn restart_waits_for(&self) -> Option<Stands> {
        match self.stops_unagreed() {
            0 => {}
            many => return Some(Stands::Agents(many)),
        }
        if !self.hears_who_works() {
            return Some(Stands::Unheard);
        }
        // "Retry" of a machine that failed.
        if self.is_updating_others() {
            return Some(Stands::Others);
        }
        // The restart would open a window that the person has closed.
        if !self.presence.is_there() || self.is_window_closed() {
            return Some(Stands::Away);
        }
        if self.is_dictated_to() {
            return Some(Stands::Dictates);
        }
        // The page that adds a server has neither a sidebar nor messages, so nothing would be said.
        // The first page is for setting the app up.
        if self.main().is_none_or(Main::welcome_shown) {
            return Some(Stands::Open);
        }
        let screens = self.screens_to_ask().into_iter();
        let unsent = { screens }.find_map(|(_, screen)| screen.only_on_screen().into_iter().next());
        let unsent = unsent.map(Stands::Unsent);
        unsent.or_else(|| self.updater.versions.in_use.clone())
    }

    /// Counts down while nothing is in the way. True when it stands otherwise than before.
    fn tend_the_wait(&mut self, now: Millis) -> bool {
        if !self.updater.versions.waits() {
            return false;
        }
        let holds = self.restart_waits_for();
        let versions = &mut self.updater.versions;
        let Some(wait) = &mut versions.waits else {
            return false;
        };
        let in_window = matches!(holds, None | Some(Stands::Field | Stands::Open));
        let stands = if let Some(holds) = holds {
            wait.since = None;
            versions.counted = false;
            // Agents, servers and other machines are heard. Nothing tells that somebody comes back or
            // closes what is open.
            versions.again = match holds {
                Stands::Agents(_) | Stands::Unheard | Stands::Others => None,
                Stands::Away => Some(now + AWAY),
                _ => Some(now + SECOND),
            };
            holds
        } else {
            let since = *wait.since.get_or_insert(now);
            let left = (since + COUNTDOWN - now).clamp(0, COUNTDOWN);
            versions.counted |= left == 0;
            let seconds = (left + SECOND - 1) / SECOND;
            let next = left - (seconds - 1) * SECOND;
            versions.again = Some(now + if left == 0 { SECOND } else { next });
            Stands::In(seconds.max(1))
        };
        if in_window {
            let lately = |at: Millis| (at..at + SECOND / 2).contains(&now);
            versions.look_at_window |= versions.counted || !versions.looked.is_some_and(lately);
        } else {
            versions.in_use = None;
            versions.looked = None;
            versions.look_at_window = false;
        }
        std::mem::replace(&mut wait.stands, stands.clone()) != stands
    }

    /// The window was looked at. `in_use`: what in it is in the way. True when there is something new
    /// to draw.
    pub(crate) fn window_looked(&mut self, in_use: Option<Stands>) -> bool {
        let now = self.time();
        let versions = &mut self.updater.versions;
        versions.in_use = in_use;
        versions.looked = Some(now);
        let counted = std::mem::take(&mut versions.counted);
        let changed = self.tend_the_wait(now);
        let counts = self.updater.versions.stands().is_some_and(Stands::counts);
        if counted && counts {
            self.restart_agreed();
        }
        changed || counted
    }

    /// Stops no agent but those that the person agreed to: one that begins until the quit is waited
    /// for again.
    fn restart_agreed(&mut self) {
        self.updater.versions.ends_the_wait();
        self.everything.listed = false;
        self.everything.open = false;
        self.updater.asking = self.updater.ready.is_some();
        self.updater.versions.unasked = Some(true);
        self.restart();
    }

    /// The question before the restart is shown. Not where nobody was asked and the foot of the
    /// sidebar says that it has begun.
    pub(crate) fn shows_the_question(&self) -> bool {
        let state = &self.updater;
        let unasked = state.preparing && state.versions.unasked.is_some();
        state.asking && !(unasked && self.shows_the_foot())
    }

    /// A scene in which the restart has begun.
    pub(crate) fn show_restarting(&mut self) {
        self.updater.versions.ends_the_wait();
        self.updater.versions.unasked = Some(true);
        self.updater.asking = true;
        self.updater.preparing = true;
    }

    /// "Restart now": the question where it would stop an agent that the person did not agree to.
    pub fn restart_now(&mut self) {
        if !self.updater.versions.waits() {
            return;
        }
        if self.stops_only_agreed() {
            self.restart_agreed();
        } else {
            self.everything.listed = false;
            self.begin_restart();
        }
    }

    fn is_dictated_to(&self) -> bool {
        let mut screens = self.screens_to_ask().into_iter();
        screens.any(|(_, screen)| screen.is_dictated_to())
    }

    /// "When they are done" of the question.
    pub fn update_when_done(&mut self) {
        if self.updater.asking && !self.updater.preparing {
            self.updater.asking = false;
            self.restart_when_free(Works::new());
        }
    }

    /// The last thing before the update is prepared: nothing that is said into a microphone is lost.
    pub(super) fn write_down_first(&mut self) {
        let until = self.time() + WORDS;
        self.updater.versions.words = Some(until);
        self.written_down(self.time());
    }

    fn written_down(&mut self, now: Millis) -> bool {
        let Some(until) = self.updater.versions.words else {
            return false;
        };
        let mut spoken = Spoken::Nothing;
        if let Some(main) = self.main_mut() {
            spoken = spoken.max(main.end_dictation());
        }
        for main in self.machines.every_parked() {
            spoken = spoken.max(main.end_dictation());
        }
        if spoken == Spoken::OnItsWay && now < until {
            return false;
        }
        self.updater.versions.words = None;
        if spoken == Spoken::Nothing {
            self.prepare_update();
        } else {
            self.updater.asking = false;
            self.updater.preparing = false;
            let words = "What you dictated is not written down yet. Try it again, or discard it.";
            if let Some(main) = self.main_mut() {
                main.notify(Notice::error("talia was not restarted").text(words));
            }
        }
        true
    }

    /// Why the version that lies ready is not installed.
    fn update_refusal(&self) -> Option<String> {
        let needs = self.updater.versions.needs?;
        let others: Vec<String> = { self.screens_to_ask().into_iter() }
            .filter(|(server, screen)| !self.here.ends_with_the_app(server) && is_heard(screen))
            .map(|(server, _)| {
                let known = &self.machines.known;
                let known = known.iter().find(|one| one.environment_id == server);
                known.map_or_else(|| "a server".to_owned(), |one| one.label.clone())
            })
            .collect();
        // One that somebody else runs is used as it is.
        let another = matches!(self.here.status, Some(Local::Ready { .. }))
            && !{ self.screens_to_ask().into_iter() }
                .any(|(server, _)| self.here.ends_with_the_app(server));
        needs.refusal(&others, self.here.looked_after() && !another)
    }

    /// Looks at the folder when it is time, says what lies ready, and restarts once nothing is in
    /// the way. Answers when to be woken next, and whether there is something new to draw.
    pub fn versions_tick(&mut self, now: Millis) -> (Option<Millis>, bool) {
        let mut changed = self.look_in_folder(now);
        changed |= self.say_what_is_ready();
        changed |= self.written_down(now);
        changed |= self.tend_the_wait(now);
        let state = &self.updater.versions;
        let due = [state.due, state.again(), state.words];
        (due.into_iter().flatten().min(), changed)
    }

    fn look_in_folder(&mut self, now: Millis) -> bool {
        let state = &mut self.updater;
        let (Some(_), Some(installed), Some(folder)) =
            (&state.update, &state.installed, &state.versions.folder)
        else {
            return false;
        };
        // While this version has yet to show that it runs, its updater is not done.
        if self.releases.download.is_none() || state.proving {
            return false;
        }
        let mut changed = false;
        if let Some(found) = state.versions.look.take() {
            let next = if found.is_some() { LOOK } else { RARELY };
            state.versions.due = Some(now + next);
            let found = found.flatten();
            let update = state.update.as_ref();
            changed = self.releases.in_folder != found;
            // Also one that was found while an earlier one was fetched.
            let is_new = { found.as_ref() }.is_some_and(|found| {
                update.is_some_and(|update| update.available.as_ref() != Some(&found.version))
            });
            self.releases.in_folder = found;
            if changed || is_new {
                self.update_looked();
            }
        } else if state.versions.due.is_none_or(|due| now >= due) {
            // Until it answers; a look that never does is made again.
            state.versions.due = Some(now + RARELY);
            let (folder, this) = (folder.clone(), installed.this.clone());
            let package = installed.package;
            let look = &mut state.versions.look;
            look.request((folder, this), move |(folder, this)| {
                { folder.is_dir() }.then(|| versions::newest(&folder, &this, package))
            });
        }
        changed
    }

    /// Once for every version out of a folder, and again when it can be installed after all.
    fn say_what_is_ready(&mut self) -> bool {
        let refusal = self.update_refusal();
        let state = &mut self.updater;
        let Some(update) = &mut state.update else {
            return false;
        };
        let mut changed = update.refused != refusal;
        update.refused.clone_from(&refusal);
        // Whoever has just pressed, or waits, is told again.
        let waits = state.preparing || state.asking || state.versions.waits.is_some();
        let pressed = changed && refusal.is_some() && waits;
        if refusal.is_some() && !state.preparing {
            changed |= state.versions.waits();
            state.versions.wait_no_more();
            changed |= std::mem::take(&mut state.asking);
        }
        if state.versions.needs.is_none() || update.status != Status::Downloaded {
            return changed;
        }
        let Some(version) = update.downloaded.clone() else {
            return changed;
        };
        let now = (version, refusal);
        if state.versions.told.contains(&now) && !pressed {
            return changed;
        }
        // The restart that waits for it is said already.
        if now.1.is_none() && state.versions.waits.is_some() {
            state.versions.told.push(now);
            return changed;
        }
        let new = { state.release.as_ref() }.map_or("", |release| release.notes.as_str());
        let version = &now.0;
        let notice = match &now.1 {
            Some(why) => {
                Notice::warning(format!("Update {version} cannot be installed")).text(why.clone())
            }
            None => {
                let ready = Notice::success(ready_title(version));
                let ready = if new.is_empty() {
                    ready
                } else {
                    ready.text(new)
                };
                ready.action("Restart to update", |main| main.update_asked = true)
            }
        };
        let Some(main) = self.main_mut() else {
            return changed;
        };
        main.notify(notice.lasting(SAID));
        self.updater.versions.told.push(now);
        if super::super::trial::updates() {
            eprintln!("talia: an update is ready, restarting");
            self.press_update();
        }
        true
    }
}
