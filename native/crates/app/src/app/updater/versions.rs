//! Updates out of a folder on this computer ([`talia_native_client::updater::versions`]), for
//! whoever builds talia: the app finds a new version by itself while it runs, says so with the
//! line of what is new, and one press restarts it into that. Without the folder nothing is
//! looked for, and all of this is as if it were not there.
//!
//! Also what a restart waits for: the agents, when the person chose that, and words that are still
//! being written down.

use std::path::PathBuf;
use std::sync::Arc;

use rune::{Latest, WakeKey, Waker};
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
/// How long no agent may work before the app restarts: one that is asked to go on by a message that
/// waited is between two turns for a moment.
const QUIET: Millis = 5_000;
/// How long dictated words may take to be written down.
const WORDS: Millis = 20_000;
const SAID: Millis = 20_000;

#[derive(Default)]
pub struct Versions {
    /// The folder to look in. None: nowhere.
    pub folder: Option<PathBuf>,
    /// None: there is no such folder.
    look: Latest<Option<Seen>>,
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
    /// The person chose to restart once no agent works. Since when none does.
    waits: Option<Option<Millis>>,
    /// The person agreed that agents are interrupted: only a moment without them is waited for.
    interrupts: bool,
    /// The window is to be looked at: nothing else is in the way of the restart.
    look_at_window: bool,
    /// Until when dictated words are waited for.
    words: Option<Millis>,
    /// The person was told that the version that runs is withdrawn.
    told_of_this: bool,
}

/// What the folder says at one look.
struct Seen {
    newest: Option<Newer>,
    /// The version that was fetched is withdrawn, and why.
    fetched: Option<(String, String)>,
    /// Why the version that runs is.
    this: Option<String>,
}

impl Versions {
    pub(in crate::app) fn set_waker(&self, waker: Waker) {
        self.look.set_waker(waker);
    }

    /// The app restarts once no agent works.
    #[must_use]
    pub fn waits(&self) -> bool {
        self.waits.is_some()
    }

    /// When what waits is installed: "when no agent is working".
    #[must_use]
    pub fn waits_for(&self) -> &'static str {
        if self.interrupts {
            "as soon as you pause"
        } else {
            "when no agent is working"
        }
    }

    /// Whether the window is to be looked at now, said once.
    pub(in crate::app) fn takes_a_look(&mut self) -> bool {
        std::mem::take(&mut self.look_at_window)
    }

    /// The person decided something else.
    pub(super) fn wait_no_more(&mut self) {
        self.waits = None;
        self.interrupts = false;
        self.look_at_window = false;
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
        let unasked = self.updater.versions.unasked.take();
        let Some(waited) = unasked.filter(|_| !self.is_quiet()) else {
            return false;
        };
        if waited {
            self.updater.versions.waits = Some(None);
        } else {
            self.updater.asking = true;
        }
        true
    }

    /// Whether it is known that a restart stops no agent.
    fn is_quiet(&self) -> bool {
        let ends = |server: &str| self.here.ends_with_the_app(server);
        let heard = self
            .screens_to_ask()
            .into_iter()
            .all(|(server, screen)| !ends(server) || is_heard(screen));
        heard && self.threads_running().0 == 0
    }

    /// "Install": one press where that stops nobody's work, the question where it does or where
    /// that is not known. What GitHub released is asked about as before.
    pub(super) fn begin_restart(&mut self) {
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

    /// The restart that was asked for in the updates window, by a press just now.
    pub(in crate::app) fn restart_now(&mut self) {
        self.updater.versions.wait_no_more();
        self.updater.asking = self.updater.ready.is_some();
        self.restart_to_update();
    }

    /// The restart after everything else was updated. That took minutes: the person may be in the
    /// middle of something, or gone. `interrupts`: they agreed that agents are interrupted.
    pub fn restart_when_free(&mut self, interrupts: bool) {
        self.updater.versions.wait_no_more();
        self.updater.versions.waits = Some(None);
        self.updater.versions.interrupts = interrupts;
    }

    /// The restart that waited, unless something came between.
    pub(in crate::app) fn restart_that_waited(&mut self) {
        let versions = &self.updater.versions;
        let interrupts = versions.interrupts;
        if !versions.waits() || !(interrupts || self.is_quiet()) || self.is_dictated_to() {
            return;
        }
        self.updater.versions.wait_no_more();
        self.updater.asking = self.updater.ready.is_some();
        self.updater.versions.unasked = (!interrupts).then_some(true);
        self.restart();
    }

    fn is_dictated_to(&self) -> bool {
        let mut screens = self.screens_to_ask().into_iter();
        screens.any(|(_, screen)| screen.is_dictated_to())
    }

    /// "When they are done" of the question.
    pub fn update_when_done(&mut self) {
        if self.updater.asking && !self.updater.preparing {
            self.updater.asking = false;
            self.restart_when_free(false);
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
        let mut again = None;
        if let Some(since) = self.updater.versions.waits {
            let there = self.presence.is_there();
            // Whoever left did not mean the agents that began since.
            self.updater.versions.interrupts &= there;
            let quiet = self.updater.versions.interrupts || self.is_quiet();
            let since = quiet.then(|| since.unwrap_or(now));
            self.updater.versions.waits = Some(since);
            if let Some(since) = since {
                let long_enough = now >= since + QUIET;
                self.updater.versions.look_at_window |= long_enough && self.presence.pauses();
                // Nothing tells that somebody comes, pauses or closes a menu.
                again = Some(if long_enough { now } else { since } + QUIET);
            }
        }
        let state = &self.updater.versions;
        let due = [state.due, again, state.words];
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
            let (found, fetched, this) = match found {
                Some(seen) => (seen.newest, seen.fetched, seen.this),
                None => (None, None, None),
            };
            let withdrawn = fetched.is_some_and(|(version, why)| self.withdraw(&version, why));
            self.say_this_is_withdrawn(this);
            let state = &self.updater;
            let update = state.update.as_ref();
            changed = withdrawn || self.releases.in_folder != found;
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
            let fetched = state.release.as_ref().filter(|one| one.folder.is_some());
            let fetched = fetched.map(|one| one.version.clone());
            state
                .versions
                .look
                .request((folder, this, fetched), move |(folder, this, fetched)| {
                    let withdrawn = |version: &str| versions::withdrawn(&folder, version);
                    { folder.is_dir() }.then(|| Seen {
                        newest: versions::newest(&folder, &this, package),
                        fetched: fetched.and_then(|one| withdrawn(&one).map(|why| (one, why))),
                        this: withdrawn(&this),
                    })
                });
        }
        changed
    }

    /// Whoever put `version` there found it bad: it is not installed, whatever was pressed.
    fn withdraw(&mut self, version: &str, why: String) -> bool {
        let state = &mut self.updater;
        // One on its way, or being looked at for the last time, is asked about there.
        if state.is_downloading() || state.preparing {
            return false;
        }
        let Some(update) = &mut state.update else {
            return false;
        };
        if update.version() != Some(version) {
            return false;
        }
        update.withdrawn();
        state.ready = None;
        state.release = None;
        state.asking = false;
        // A quit that still asks something then installs nothing.
        state.watcher = None;
        state.versions.needs = None;
        state.versions.wait_no_more();
        if let Some(main) = self.main_mut() {
            let notice = Notice::warning(format!("Update {version} was withdrawn"));
            main.notify(notice.text(why).lasting(SAID));
        }
        true
    }

    /// Nothing goes back by itself: the next version is on its way.
    fn say_this_is_withdrawn(&mut self, why: Option<String>) {
        let (Some(why), false) = (why, self.updater.versions.told_of_this) else {
            return;
        };
        if let Some(main) = self.main_mut() {
            main.notify(Notice::warning("The version you use was withdrawn").text(why));
            self.updater.versions.told_of_this = true;
        }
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
            changed |= state.versions.waits.take().is_some();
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
        let new = { state.release.as_ref() }.map_or("", |release| release.notes.as_str());
        let version = &now.0;
        let notice = match &now.1 {
            Some(why) => {
                Notice::warning(format!("Update {version} cannot be installed")).text(why.clone())
            }
            None => {
                let ready = Notice::success(format!("Update {version} is ready"));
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
