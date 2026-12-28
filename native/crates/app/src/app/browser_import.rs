//! Cookies of another browser on this computer, copied once into a profile of the browser that runs in
//! the app: "Import from" of "Add profile" on the settings page Browser.
//!
//! What begins anything here takes a [`Press`], which only the buttons of `browser_import_view.rs`
//! can make: nothing that a server, a page, an agent or a trial says leads to a listing or an import.

use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

use rune::Waker;
use serde_json::Value;
use talia_native_client::browser_import::wizard::{Check, Step, directory_in};
use talia_native_client::browser_import::{
    Computer, Count, Imported, Jar, Reason, Refused, Source, SourceId, list_now, read_now,
};
use talia_native_client::browser_settings::{self, profiles};
use talia_native_client::time::Millis;

use super::settings::Page;
use super::{App, Main, Screen};
use crate::browser_import_view::Press;
use crate::web_engine::tab::{Clear, Import, Profile, Tabs};

pub(super) const WAKE: rune::WakeKey = rune::WakeKey::new(298);
/// How often it is looked whether macOS lets the app read Safari's file, while it is asked for.
const LOOKS_EVERY: Millis = 1500;

#[derive(Default)]
pub struct State {
    /// Whose browsers are looked at. Only the app itself has one: a picture and a test have none, or
    /// a made-up one.
    pub computer: Option<Computer>,
    /// The menu "Add profile" is open.
    pub(crate) adding: bool,
    /// What was found last, or why the administrator's policy forbids it.
    pub(crate) found: Option<Result<Vec<Source>, String>>,
    pub(crate) wizard: Option<Wizard>,
    /// Counts the listings: only the last one says what there is.
    listed: u64,
    work: Option<Work>,
    heard: Option<(Sender<Heard>, Receiver<Heard>)>,
}

/// The dialog, from the choice of a browser on.
pub(crate) struct Wizard {
    pub source: Source,
    /// The server on this computer: its environment and its name.
    pub environment: (String, String),
    pub step: Step,
    /// The folder of the profile they are taken from.
    pub from: String,
    pub into: Target,
    pub error: Option<&'static str>,
    /// macOS lets the app read by now.
    pub is_granted: bool,
    /// System Settings did not open.
    pub not_opened: bool,
    /// The listing that the step waits for.
    waits: Option<u64>,
    looks_at: Option<Millis>,
}

impl Wizard {
    pub(crate) fn new(source: Source, environment: (String, String), into: Target) -> Self {
        Self {
            step: Step::first(&source),
            from: directory_in(&source, ""),
            source,
            environment,
            into,
            error: None,
            is_granted: false,
            not_opened: false,
            waits: None,
            looks_at: None,
        }
    }
}

/// The profile that the cookies go into.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    New,
    /// By its id.
    Existing(String),
}

/// An import that runs. It goes on, whatever is shown.
struct Work {
    source: SourceId,
    environment: String,
    /// The id of the profile, and its name unless it is a new one.
    id: String,
    name: Option<String>,
    writes: Option<(Count, Receiver<Vec<usize>>)>,
}

enum Heard {
    /// The number, whether every browser was looked at, and what was found.
    Listed(u64, bool, Result<Vec<Source>, String>),
    Read(Result<Jar, Refused>),
    /// Whether System Settings opened.
    Opened(bool),
}

/// What the menu has under "Import from".
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Offer {
    /// Nothing, and why.
    Says(String),
    /// Whether there is a server on this computer whose browser could have them.
    Browsers(Vec<SourceId>, bool),
}

impl State {
    /// Runs it on a thread of its own, which can wait for the disk and for the person.
    fn work(
        &mut self,
        waker: Option<Waker>,
        work: impl FnOnce() -> Heard + Send + 'static,
    ) -> bool {
        let (tell, _) = self.heard.get_or_insert_with(channel);
        let tell = tell.clone();
        let started = std::thread::Builder::new()
            .name("browser-import".to_owned())
            .spawn(move || {
                if tell.send(work()).is_ok()
                    && let Some(waker) = &waker
                {
                    waker();
                }
            });
        started.is_ok()
    }

    /// Looks for browsers, or at one alone, and gives the number of the listing.
    fn looks(&mut self, waker: Option<Waker>, only: Option<SourceId>) -> u64 {
        self.listed += 1;
        let number = self.listed;
        let computer = self.computer.clone();
        let list = move || {
            let found =
                computer.map_or_else(|| Ok(Vec::new()), |computer| list_now(computer, only));
            Heard::Listed(number, only.is_none(), found)
        };
        if !self.work(waker, list) && self.found.is_none() {
            self.found = Some(Ok(Vec::new()));
        }
        number
    }

    pub(crate) fn is_importing(&self) -> bool {
        self.work.is_some()
    }
}

impl App {
    /// Opens the menu, which looks for the browsers each time, or closes it.
    pub(crate) fn toggle_add_profile(&mut self, _: Press) {
        if std::mem::take(&mut self.browser_import.adding) || self.browser_import.is_importing() {
            return;
        }
        self.browser_import.adding = true;
        let Some(main) = self.main() else { return };
        // Nothing is looked at where nothing could be imported.
        if self.why_no_import().is_some() {
            return;
        }
        let (engine, waker) = main.web_engine();
        if let Some(engine) = engine {
            engine.tries_tabs(false, waker.clone());
        }
        self.browser_import.looks(waker, None);
    }

    pub(crate) fn close_add_profile(&mut self) {
        self.browser_import.adding = false;
    }

    /// Why no cookies can come into a browser on this computer, whatever other browsers there are.
    fn why_no_import(&self) -> Option<String> {
        let main = self.main()?;
        if !browser_settings::on_this_computer(main.device()) {
            return Some(
                "Cookies are imported only for pages that open on this computer".to_owned(),
            );
        }
        if let Some(why) = main.why_not_here() {
            return Some(why);
        }
        let engine = main.web_engine().0?;
        (!engine.keeps_profiles()).then(|| {
            "Importing cookies needs macOS 14: before it, profiles last only until talia quits"
                .to_owned()
        })
    }

    pub(crate) fn import_offer(&self) -> Offer {
        let state = &self.browser_import;
        let server = self.server_here();
        // Upstream's app asks the server alone; what is in the files is asked with the listing.
        if let Some(words) = server.and_then(|(_, main)| denied_by_server(main)) {
            return Offer::Says(words);
        }
        if let Some(words) = self.why_no_import() {
            return Offer::Says(words);
        }
        let runs = self.main().map(Main::tabs_run_here);
        let found = state.found.as_ref().filter(|_| runs == Some(Tabs::Run));
        match found {
            None => Offer::Says("Looking for browsers\u{2026}".to_owned()),
            Some(Err(words)) => Offer::Says(words.clone()),
            Some(Ok(found)) => {
                let hidden = [Reason::NotInstalled, Reason::UnsupportedPlatform];
                let can =
                    |one: &&Source| !one.profiles.as_ref().is_err_and(|why| hidden.contains(why));
                let ids: Vec<_> = found.iter().filter(can).map(|one| one.id).collect();
                if ids.is_empty() {
                    Offer::Says("No supported browsers found".to_owned())
                } else {
                    Offer::Browsers(ids, server.is_some())
                }
            }
        }
    }

    /// The server on this computer, with its environment.
    fn server_here(&self) -> Option<(&str, &Main)> {
        let shown = self
            .main()
            .map(|main| (main.quotes.environment.as_str(), main));
        let parked = self.machines.every_parked_by_id();
        shown
            .into_iter()
            .chain(parked)
            .find(|(id, main)| main.is_server_here() && !id.is_empty())
    }

    fn server_here_mut(&mut self) -> Option<&mut Main> {
        let shown = match &mut self.screen {
            Screen::Main(main) => Some(&mut **main),
            Screen::Pairing(_) => None,
        };
        let mut all = shown.into_iter().chain(self.machines.every_parked());
        all.find(|main| main.is_server_here())
    }

    /// A browser was chosen in the menu.
    pub(crate) fn import_from(&mut self, _: Press, id: SourceId) {
        self.close_add_profile();
        if self.browser_import.is_importing() {
            return;
        }
        let Some((environment, server)) = self.server_here() else {
            return;
        };
        let environment = (environment.to_owned(), server.environment.clone());
        let Some(Ok(found)) = &self.browser_import.found else {
            return;
        };
        let Some(source) = found.iter().find(|one| one.id == id).cloned() else {
            return;
        };
        let targets = self.import_targets();
        let into = match targets.first() {
            Some(first) if !self.can_add_profile() => Target::Existing(first.id.clone()),
            _ => Target::New,
        };
        self.browser_import.wizard = Some(Wizard::new(source, environment, into));
    }

    /// The profiles that cookies can go into: those that are kept.
    pub(crate) fn import_targets(&self) -> Vec<profiles::Profile> {
        let all = self.main().map(|main| profiles::all(main.device()));
        let mut all = all.unwrap_or_default();
        let goes = |id: &str| self.main().is_some_and(|main| main.removing_profile(id));
        all.retain(|one| one.id != profiles::INCOGNITO_ID && !goes(&one.id));
        all
    }

    pub(crate) fn can_add_profile(&self) -> bool {
        self.main()
            .is_some_and(|main| !profiles::is_full(main.device()))
    }

    pub(crate) fn choose_import_from(&mut self, directory: &str) {
        if let Some(wizard) = &mut self.browser_import.wizard {
            directory.clone_into(&mut wizard.from);
        }
    }

    pub(crate) fn choose_import_into(&mut self, into: Target) {
        if let Some(wizard) = &mut self.browser_import.wizard {
            wizard.into = into;
            wizard.error = None;
        }
    }

    /// Closes the dialog, but not while cookies are on their way.
    pub(crate) fn leave_import(&mut self) {
        let wizard = &mut self.browser_import.wizard;
        if wizard.as_ref().is_some_and(|one| one.step.can_close()) {
            *wizard = None;
        }
    }

    /// "I've quit it", and "Continue" once macOS lets the app read.
    pub(crate) fn import_checks(&mut self, press: Press) {
        let step = self.browser_import.wizard.as_ref().map(|one| &one.step);
        let check = match step {
            Some(Step::Quit) => Check::Browser,
            // The import that failed for it goes on.
            Some(Step::FullDiskAccess { imports: true, .. }) => return self.import(press),
            Some(Step::FullDiskAccess { .. }) => Check::FullDiskAccess,
            _ => return,
        };
        let waker = self.main().and_then(|main| main.web_engine().1);
        let number = self.browser_import.looks(waker, None);
        if let Some(wizard) = &mut self.browser_import.wizard {
            wizard.step = Step::Checking(check);
            wizard.waits = Some(number);
        }
    }

    /// "Allow": the page of System Settings where the person switches it on.
    pub(crate) fn import_asks_access(&mut self, _: Press) {
        let waker = self.main().and_then(|main| main.web_engine().1);
        let computer = self.browser_import.computer.clone();
        let opens =
            move || Heard::Opened(computer.is_some_and(|computer| (computer.asks_access)()));
        let begun = self.browser_import.work(waker, opens);
        if let Some(wizard) = &mut self.browser_import.wizard {
            wizard.not_opened = !begun;
        }
    }

    /// "Import", and "Try again".
    pub(crate) fn import(&mut self, _: Press) {
        if self.browser_import.is_importing() {
            return;
        }
        let targets = self.import_targets();
        let id = self.main_mut().map(|main| main.new_id("profile"));
        let state = &mut self.browser_import;
        let (Some(wizard), Some(id)) = (&mut state.wizard, id) else {
            return;
        };
        let (id, name) = match &wizard.into {
            Target::New => (id, None),
            Target::Existing(id) => match targets.into_iter().find(|one| one.id == *id) {
                Some(one) => (one.id, Some(one.name)),
                None => {
                    wizard.error = Some(NO_LONGER);
                    wizard.step = Step::Configure;
                    return;
                }
            },
        };
        wizard.error = None;
        wizard.step = Step::Importing;
        let (source, from) = (wizard.source.id, wizard.from.clone());
        state.work = Some(Work {
            source,
            environment: wizard.environment.0.clone(),
            id,
            name,
            writes: None,
        });
        let computer = state.computer.clone();
        let read = move || {
            let nothing = || Err(Reason::NotInstalled.into());
            Heard::Read(computer.map_or_else(nothing, |computer| read_now(computer, source, from)))
        };
        let waker = self.main().and_then(|main| main.web_engine().1);
        if !self.browser_import.work(waker, read) {
            self.import_ends(Err(Reason::ReadFailed.into()));
        }
    }

    /// The cookies are read and go to the web engine. There they stay: nothing of them is kept here.
    fn import_writes(&mut self, jar: Jar) {
        let now = self.time();
        let Some(work) = &self.browser_import.work else {
            return;
        };
        let (environment, id) = (work.environment.clone(), work.id.clone());
        let Some(main) = self.server_here_mut() else {
            return self.import_ends(Err(Reason::SessionUnavailable.into()));
        };
        let (engine, waker) = main.web_engine();
        let engine = engine.filter(|engine| engine.tabs() == Tabs::Run && engine.keeps_profiles());
        let downloads = main.downloads_here().ok();
        let (Some(engine), Some(downloads)) = (engine, downloads) else {
            return self.import_ends(Err(Reason::SessionUnavailable.into()));
        };
        let profile = main.profile_named(&environment, &id);
        #[expect(clippy::cast_precision_loss, reason = "the milliseconds of our time")]
        let writable = jar.writable(now as f64 / 1000.0, engine.takes_nameless());
        // A profile that gets nothing is not made.
        if writable.cookies.is_empty() {
            return self.import_ends(Ok(writable.count.after(&[])));
        }
        let (done, answer) = channel();
        if let Some(work) = &mut self.browser_import.work {
            work.writes = Some((writable.count, answer));
        }
        engine.import(Import {
            profile,
            cookies: writable.cookies,
            downloads,
            waker,
            done,
        });
    }

    /// The rest of `importBrowserCookiesIntoTarget`: a new profile is listed once it has something.
    fn import_ends(&mut self, outcome: Result<Imported, Refused>) {
        let Some(work) = self.browser_import.work.take() else {
            return;
        };
        let is_there = self.import_targets().iter().any(|one| one.id == work.id);
        let outcome = outcome.and_then(|what| match &work.name {
            Some(name) if is_there => Ok((what, name.clone())),
            // It was removed meanwhile.
            Some(_) => Err(Reason::ReadFailed.into()),
            None if what.imported == 0 => Ok((what, work.source.name().to_owned())),
            None => {
                let main = self.main_mut().ok_or(Reason::ProfileNotSaved)?;
                let name = main.adds_imported(&work.id, work.source.name())?;
                for other in self.machines.every_parked() {
                    other.take_up_choices();
                    other.report_browser_settings();
                }
                Ok((what, name))
            }
        });
        // No sign-in stays behind in a profile that nobody sees.
        if outcome.is_err() && work.name.is_none() {
            self.drop_imported(&work.environment, &work.id);
        }
        if let Some(wizard) = &mut self.browser_import.wizard {
            wizard.is_granted = false;
            wizard.step = match outcome {
                Ok((what, target)) => Step::Done { what, target },
                Err(refused) => Step::after_import(refused),
            };
        }
    }

    fn drop_imported(&self, environment: &str, id: &str) {
        // Whichever server is shown by now: they have one engine.
        let parked = self.machines.every_parked_by_id().map(|(_, main)| main);
        let mut all = self.main().into_iter().chain(parked);
        if let Some((main, engine)) = all.find_map(|main| Some((main, main.web_engine().0?))) {
            let profile: Profile = main.profile_named(environment, id);
            engine.clear(&profile, Clear::All);
        }
    }

    /// Takes what the threads and the web engine have answered. True when something is to be drawn.
    pub(super) fn tend_import(&mut self, now: Millis) -> bool {
        let mut changed = self.import_leaves_page();
        while let Some(heard) = self.import_heard() {
            changed = true;
            match heard {
                Heard::Listed(number, is_whole, found) => {
                    self.import_listed(number, is_whole, found);
                }
                Heard::Read(Ok(jar)) => self.import_writes(jar),
                Heard::Read(Err(refused)) => self.import_ends(Err(refused)),
                Heard::Opened(is_open) => {
                    if let Some(wizard) = &mut self.browser_import.wizard {
                        wizard.not_opened = !is_open;
                    }
                }
            }
        }
        let writes = self.browser_import.work.as_mut();
        if let Some((count, answer)) = writes.and_then(|work| work.writes.take()) {
            match answer.try_recv() {
                Ok(refused) => {
                    self.import_ends(Ok(count.after(&refused)));
                    changed = true;
                }
                Err(TryRecvError::Disconnected) => {
                    self.import_ends(Err(Reason::SessionUnavailable.into()));
                    changed = true;
                }
                Err(TryRecvError::Empty) => {
                    if let Some(work) = &mut self.browser_import.work {
                        work.writes = Some((count, answer));
                    }
                }
            }
        }
        self.import_looks(now);
        changed
    }

    fn import_heard(&self) -> Option<Heard> {
        let (_, heard) = self.browser_import.heard.as_ref()?;
        heard.try_recv().ok()
    }

    fn import_listed(&mut self, number: u64, is_whole: bool, found: Result<Vec<Source>, String>) {
        let state = &mut self.browser_import;
        if let Some(wizard) = state
            .wizard
            .as_mut()
            .filter(|one| one.waits == Some(number))
        {
            wizard.waits = None;
            let id = wizard.source.id;
            let source = found
                .as_ref()
                .map(|all| all.iter().find(|one| one.id == id));
            match (&wizard.step, source) {
                (Step::Checking(check), Ok(Some(source))) => {
                    wizard.step = Step::after_check(*check, source);
                    wizard.from = directory_in(source, &wizard.from);
                    wizard.source = source.clone();
                }
                (Step::Checking(_), Ok(None)) => {
                    wizard.step = Step::Blocked(Reason::ReadFailed.into());
                }
                (Step::Checking(_), Err(words)) => {
                    wizard.step = Step::Blocked(Refused::Policy(words.clone()));
                }
                (Step::FullDiskAccess { .. }, source) => {
                    wizard.is_granted = matches!(source, Ok(Some(one)) if one.profiles.is_ok());
                }
                _ => {}
            }
        }
        if is_whole && number == state.listed {
            state.found = Some(found);
        }
    }

    /// While Full Disk Access is asked for: whether it is there by now.
    fn import_looks(&mut self, now: Millis) {
        let waker = self.main().and_then(|main| main.web_engine().1);
        let is_unseen = self.unseen;
        let state = &mut self.browser_import;
        let Some(wizard) = &mut state.wizard else {
            return;
        };
        if !matches!(wizard.step, Step::FullDiskAccess { .. }) {
            wizard.looks_at = None;
            return;
        }
        // Also while System Settings is in front: this window can be seen beside it.
        if is_unseen || wizard.waits.is_some() || wizard.looks_at.is_some_and(|at| now < at) {
            return;
        }
        wizard.looks_at = Some(now + LOOKS_EVERY);
        let only = Some(wizard.source.id);
        let number = state.looks(waker, only);
        if let Some(wizard) = &mut state.wizard {
            wizard.waits = Some(number);
        }
    }

    /// When it is to be looked again.
    pub(super) fn import_due(&self) -> Option<Millis> {
        let wizard = self.browser_import.wizard.as_ref()?;
        wizard
            .looks_at
            .filter(|_| wizard.waits.is_none() && !self.unseen)
    }

    /// The page was left: nothing goes on that nobody sees, but for an import.
    fn import_leaves_page(&mut self) -> bool {
        let state = &self.browser_import;
        if !state.adding && state.wizard.is_none() {
            return false;
        }
        let shown = self.main().and_then(Main::settings_page);
        // The results of a search have the row too.
        let is_found = shown == Some(Page::Home)
            && self.main().is_some_and(|main| main.preferences.searching());
        if shown == Some(Page::Browser) || is_found || self.browser_import.is_importing() {
            return false;
        }
        self.browser_import.adding = false;
        self.browser_import.wizard = None;
        true
    }
}

/// `managedCapabilityDenial`: what the server on this computer says of the administrator's policy.
fn denied_by_server(main: &Main) -> Option<String> {
    let policy = &main.server_config().value()["managedPolicy"];
    let organization = policy["organization"].as_str()?;
    (policy["limits"]["browserCookieImport"] == Value::Bool(false))
        .then(|| format!("{organization}'s policy does not allow importing browser cookies."))
}

pub(crate) const NO_LONGER: &str =
    "That profile is no longer available. Choose where to import these cookies.";
