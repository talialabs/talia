//! The update of this app: when a newer version is fetched, and the restart into it. The rules are
//! upstream's (`DesktopUpdates.ts`): what a look found is fetched by itself, and nothing is
//! installed before a person presses. The work itself, with every check, is in
//! [`talia_native_client::updater`].

pub mod versions;

use std::ffi::OsString;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use rune::{AppHandle, QuitResponse, Tx};
use talia_native_client::Store;
use talia_native_client::dock_icon::Dock;
use talia_native_client::first_run::{self, Marker};
use talia_native_client::releases::{self, Newer};
use talia_native_client::updater::fetch::Source;
use talia_native_client::updater::place::Folder;
use talia_native_client::updater::signature;
use talia_native_client::updater::states::{Action, Status, Update};
use talia_native_client::updater::swap::{self, Here, NotApplied, Start, Watcher};
use talia_native_client::updater::versions::{Needs, needs};
use talia_native_client::updater::{self, Failure, Package, Ready, attempts};

use super::App;
use super::notices::Notice;
use super::releases::built_as;
use crate::release_view::open_page_in;

/// Milliseconds for which it is said that an update went wrong.
const FAILED: i64 = 30_000;
/// How long the window of a new version has to stay before that counts as running.
const STAYS: Duration = Duration::from_secs(2);
const LOOK: Duration = Duration::from_millis(50);
/// Rune's mark of the first frame that was on the screen.
const SHOWN: &str = "frame.first.presented";

/// This program as it lies on the disk.
#[derive(Clone, Debug)]
pub struct Installed {
    pub package: Package,
    pub app: PathBuf,
    /// The version it was released as.
    pub this: String,
}

/// None for a build from source and for a program that does not lie as a release has it. To be
/// asked at the very start: later its name may be another version's.
#[must_use]
pub fn installed() -> Option<Installed> {
    let package = Package::here()?;
    let app = package.app_of(&std::env::current_exe().ok()?)?;
    let this = built_as()?.to_owned();
    Some(Installed { package, app, this })
}

/// The setting that turns updates off. As upstream's (`T3CODE_DISABLE_AUTO_UPDATE`) it is of the
/// environment, and nothing is looked for then.
const OFF: &str = "TALIA_DISABLE_AUTO_UPDATE";
/// The title of what is said when a download that somebody pressed for is done.
const DOWNLOADED: &str = "Update downloaded";

/// Whether a value of [`OFF`] says yes, in the words that upstream's settings take.
fn says_yes(value: &str) -> bool {
    matches!(value.trim(), "true" | "yes" | "on" | "1" | "y")
}

#[must_use]
pub fn turned_off() -> bool {
    std::env::var(OFF).is_ok_and(|value| says_yes(&value))
}

/// The two starts of the program that are no app: it is asked for its version, or finishes an
/// update after the app has quit.
#[must_use]
pub fn no_app(installed: Option<&Installed>) -> Option<ExitCode> {
    let given: Vec<OsString> = std::env::args_os().skip(1).collect();
    if let [asked, app, version] = given.as_slice()
        && asked == CHECK
    {
        return Some(check(Path::new(app), &version.to_string_lossy()));
    }
    let mut given = given.into_iter();
    let (Some(one), None) = (given.next(), given.next()) else {
        return None;
    };
    if one == swap::RELEASE {
        let this = built_as()?;
        println!("talia {this}");
        eprintln!("{}", needs());
        return Some(ExitCode::SUCCESS);
    }
    if one != swap::WATCHER {
        return None;
    }
    let Some(Installed { package, app, this }) = installed else {
        return Some(ExitCode::FAILURE);
    };
    let from = std::io::stdin().lock();
    let world = Here::new(*package)
        .idle(rune::system_idle_time)
        .store(Store::in_home(&crate::home()));
    match swap::finish(*package, app, this, from, &world) {
        swap::Outcome::Before(_) => Some(ExitCode::FAILURE),
        swap::Outcome::Left | swap::Outcome::Runs | swap::Outcome::Undecided => {
            Some(ExitCode::SUCCESS)
        }
    }
}

/// Asks of a version whether this app would install it, as far as its signature and its number go.
const CHECK: &str = "--check-version";

/// `scripts/check-version`: opens nothing and changes nothing.
fn check(app: &Path, version: &str) -> ExitCode {
    if signature::TRIAL {
        println!("no: this app was built for a trial, and takes any signature");
        return ExitCode::FAILURE;
    }
    match signature::verify(app, version) {
        Ok(()) => {
            println!("yes: {version} would be installed");
            ExitCode::SUCCESS
        }
        Err(why) => {
            println!("no: {why}");
            ExitCode::FAILURE
        }
    }
}

/// A start by the person while an update decides which version runs. It waits for that, and goes on in
/// this process as the version under the app's name, with what it was given. `is_apart`: that one hands
/// over or has the system start the app ([`open`]), and the wait ends when the person signs out.
///
/// Answers only when that version cannot be started, or nobody is there any more.
pub fn after_the_update(installed: &Installed, given: Vec<OsString>, is_apart: bool) -> ExitCode {
    let goes_on = || !is_apart || swap::is_signed_in();
    let decided = swap::wait_while(&installed.app, swap::DECIDES, goes_on);
    if !goes_on() {
        return ExitCode::SUCCESS;
    }
    // Not waited for a second time.
    let by_update = (!decided).then_some(swap::STARTED);
    let mut program = Command::new(installed.package.program(&installed.app));
    become_program(program.args(by_update).args(given))
}

fn become_program(program: &mut Command) -> ExitCode {
    let error = program.exec();
    eprintln!("talia: the app could not be started after its update: {error}");
    ExitCode::FAILURE
}

/// The same for a start that the system shows as an app (a Mac's Dock): the new version would come
/// beside it and get a second icon. So another process waits, and this one ends at once.
pub fn wait_apart(installed: &Installed, given: Vec<OsString>) -> ExitCode {
    let program = installed.package.program(&installed.app);
    match swap::wait_apart(&installed.app, &program, &given) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => after_the_update(installed, given, false),
    }
}

/// A process that waited apart, once no app runs. macOS starts the app; only where it does not, this
/// process becomes it.
pub fn open(installed: &Installed, given: &[OsString]) -> ExitCode {
    if !swap::is_signed_in() || swap::open(&installed.app, given) {
        return ExitCode::SUCCESS;
    }
    // The start fails at a sign-out too.
    if !swap::is_signed_in() {
        return ExitCode::SUCCESS;
    }
    let mut program = Command::new(installed.package.program(&installed.app));
    become_program(program.args(given).env_remove(swap::APART))
}

/// Before the window is made, by the only app that runs. True when this version was just installed
/// and has yet to show that it runs.
#[must_use]
pub fn starts(installed: &Installed, store: &Store) -> bool {
    let Installed { package, app, this } = installed;
    let world = Here::new(*package).store(store.clone());
    match swap::starting(*package, app, this, &world) {
        Start::GoOn => false,
        Start::Tell => true,
        Start::Before => {
            let error = swap::become_before(*package, app);
            eprintln!("talia: the version before could not be started: {error}");
            false
        }
    }
}

/// Whether the server beside the app is left over from an update that could be neither finished nor
/// undone, and belongs to another version. To be asked after [`starts`].
#[must_use]
pub fn is_apart(installed: &Installed) -> bool {
    let Installed { package, app, this } = installed;
    !swap::has_its_server(*package, app, this)
}

/// What a start finds of the files of the app, before its window is made.
#[derive(Debug)]
pub struct Found {
    /// Only for the app that runs alone, which looks after its files.
    pub installed: Option<Installed>,
    proving: bool,
    apart: bool,
}

impl Found {
    #[must_use]
    pub fn at_start(installed: Option<Installed>, is_alone: bool, store: &Store) -> Self {
        let lies = installed.clone();
        let installed = installed.filter(|_| is_alone);
        let proving = installed.as_ref().is_some_and(|one| starts(one, store));
        // Asked of every start: each would start the server beside it.
        let apart = lies.as_ref().is_some_and(is_apart);
        Self {
            installed,
            proving,
            apart,
        }
    }

    /// The version that is to say that it runs. One beside another version's server does not: it
    /// starts none, so the version before can still come back.
    #[must_use]
    pub fn proves(&self) -> Option<&Installed> {
        { self.installed.as_ref() }.filter(|_| self.proving && !self.apart)
    }
}

/// Says that this version runs, once its window was shown and still answers a moment later.
pub fn prove(installed: Installed, window: AppHandle<App>) {
    std::thread::spawn(move || {
        let shown = || rune::marks::marks().iter().any(|(name, _)| *name == SHOWN);
        while !shown() {
            std::thread::sleep(LOOK);
        }
        std::thread::sleep(STAYS);
        let (answers, answered) = mpsc::channel();
        window.update(move |_, _| answers.send(()).unwrap_or_default());
        if answered.recv().is_ok() {
            let is_said = swap::runs(installed.package, &installed.app);
            window.update(move |app, _| match is_said {
                true => app.proven(),
                false => app.stays_unproven(),
            });
        }
    });
}

enum Heard {
    Installed(Result<(), Failure>, Option<NotApplied>),
    Received(f64),
    /// With what it asks for, where that has to be looked at.
    Fetched(Result<Ready, Failure>, Option<Needs>),
    Prepared(Result<Watcher, Failure>),
}

pub struct State {
    installed: Option<Installed>,
    /// None while this copy cannot be replaced by the app: then there is the notice alone.
    update: Option<Update>,
    /// Why it cannot.
    refused: Option<Failure>,
    /// Where releases are fetched. Always GitHub's, but in the tests.
    pub source: Arc<Source>,
    tell: Sender<Heard>,
    heard: Receiver<Heard>,
    given_up: Arc<AtomicBool>,
    /// A person pressed for the download under way.
    pressed: bool,
    ready: Option<Ready>,
    /// The release that is fetched or lies ready.
    release: Option<Newer>,
    /// The question before the restart is shown, and was answered with yes.
    asking: bool,
    preparing: bool,
    watcher: Option<Watcher>,
    /// To say once there is a window to say it in.
    trouble: Option<String>,
    proving: bool,
    /// Those out of a folder on this computer.
    pub versions: versions::Versions,
}

impl Default for State {
    fn default() -> Self {
        let (tell, heard) = mpsc::channel();
        Self {
            installed: None,
            update: None,
            refused: None,
            source: Arc::new(Source::github()),
            tell,
            heard,
            given_up: Arc::default(),
            pressed: false,
            ready: None,
            release: None,
            asking: false,
            preparing: false,
            watcher: None,
            trouble: None,
            proving: false,
            versions: versions::Versions::default(),
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        self.given_up.store(true, Ordering::Relaxed);
    }
}

impl State {
    #[must_use]
    pub fn update(&self) -> Option<&Update> {
        self.update.as_ref()
    }

    /// Why this copy cannot be replaced by the app, when it looked at that.
    #[must_use]
    pub fn refused(&self) -> Option<&Failure> {
        self.refused.as_ref()
    }

    /// The release that is fetched or lies ready.
    #[must_use]
    pub fn release(&self) -> Option<&Newer> {
        self.release.as_ref()
    }

    /// The question before the restart is open.
    #[must_use]
    pub fn asking(&self) -> bool {
        self.asking
    }

    /// It was answered with yes, and the last looks are under way.
    #[must_use]
    pub fn preparing(&self) -> bool {
        self.preparing
    }

    /// The new version waits to show that it runs.
    #[must_use]
    pub fn proving(&self) -> bool {
        self.proving
    }

    #[must_use]
    pub fn is_downloading(&self) -> bool {
        let update = self.update.as_ref();
        update.is_some_and(|update| update.status == Status::Downloading)
    }

    /// Nothing about the version is changed by a look now.
    pub(super) fn is_busy(&self) -> bool {
        self.is_downloading()
            || self.asking
            || self.preparing
            || self.versions.waits()
            || self.watcher.is_some()
    }

    /// Unasked, it is said only where nothing was known yet: else nothing is drawn for a look.
    pub(super) fn look_started(&mut self, asked: bool) {
        let update = self.update.as_mut();
        let update = update.filter(|update| asked || update.status == Status::Idle);
        // An offer stays on screen while it is looked again.
        if let Some(update) = update.filter(|update| !update.is_offered()) {
            update.check_started();
        }
    }

    pub(super) fn look_put_off(&mut self) {
        if let Some(update) = &mut self.update {
            update.check_put_off();
        }
    }

    /// Any state, for scenes and tests.
    pub fn show(&mut self, update: Update, release: Option<Newer>) {
        self.update = Some(update);
        self.release = release;
    }

    /// The app that a scene's update is of.
    pub(crate) fn show_installed(&mut self, installed: Installed) {
        self.installed = Some(installed);
    }

    /// The same with a version that lies ready. It is looked at before it is installed as any is.
    pub fn show_ready(&mut self, installed: Installed, ready: Ready) {
        let mut update = Update::new(&installed.this, true, true);
        update.download_done(&ready.version);
        self.show(update, None);
        self.installed = Some(installed);
        self.ready = Some(ready);
    }

    pub(crate) fn ask(&mut self) {
        self.asking = true;
    }

    /// The restart into the new version is asked about, waited for or under way.
    pub(super) fn is_restarting(&self) -> bool {
        self.asking || self.preparing || self.versions.waits() || self.watcher.is_some()
    }

    /// This app was installed, and it is the one that runs: its files are its own.
    pub(super) fn is_ours(&self) -> bool {
        self.installed.is_some()
    }

    /// The app ends to be replaced by the version that lies ready.
    pub(super) fn is_replaced(&self) -> bool {
        self.watcher.is_some()
    }

    /// The quit did not happen: the watcher ends without having done anything.
    pub(super) fn stays(&mut self) {
        self.watcher = None;
    }

    /// The app is about to be gone.
    pub(super) fn leaves(&mut self) {
        // The person quits a new version before it has shown that it runs.
        if let (true, Some(one)) = (self.proving, &self.installed) {
            swap::leaves(&one.app, &one.this);
        }
        if let (Some(watcher), Some(ready)) = (self.watcher.take(), &self.ready)
            && let Err(error) = watcher.go(ready)
        {
            eprintln!("talia: the update was not installed: {error}");
        }
    }
}

impl App {
    /// The person does not want updates: none is looked for or told about.
    pub fn turn_updates_off(&mut self) {
        let Some(this) = &self.releases.this else {
            return;
        };
        let mut update = Update::new(this, false, false);
        update.message = Some(format!(
            "Automatic updates are disabled by the {OFF} setting."
        ));
        self.updater.update = Some(update);
        self.releases.download = None;
    }

    /// Takes up what the start found, before any server is looked after.
    pub fn found(&mut self, found: Found) {
        if found.apart {
            self.starts_no_server();
        }
        if let Some(installed) = found.installed {
            self.is_installed(installed, found.proving);
        }
    }

    /// The app as it lies on the disk. `proving`: it was just installed.
    pub fn is_installed(&mut self, installed: Installed, proving: bool) {
        self.updater.proving = proving;
        self.updater.installed = Some(installed.clone());
        let this = installed.this.clone();
        if let Some(dock) = Dock::here() {
            self.look_at_dock(dock, installed.app.clone(), self.store.since());
        }
        self.update_job("update-look", move |_| {
            let app = &installed.app;
            let may = updater::may_update(app, &this);
            let failed = swap::not_applied(app, &this);
            if let Some(failed) = failed.as_ref().filter(|failed| !failed.told) {
                swap::told(app, failed);
            }
            Heard::Installed(may, failed)
        });
    }

    /// The server beside the app is another version's ([`is_apart`]): it is not started.
    fn starts_no_server(&mut self) {
        self.here.config = None;
        let reason = "An update of talia was cut off, and the server beside the app is of another \
                      version. If you started `talia` yourself, stop it. Then start the app again; \
                      if this stays, unpack the download again.";
        self.here_failed(reason.to_owned());
    }

    /// The new version runs, and that could not be written down ([`swap::runs`]). It goes on without
    /// a server. If only the folder was not synced, the next start is this version again, with one;
    /// else the watcher or the next start puts the version before back, with its own.
    pub fn stays_unproven(&mut self) {
        let folder = { self.updater.installed.as_ref() }.and_then(|one| Folder::of(&one.app));
        let folder = folder.unwrap_or_default();
        self.here_failed(format!(
            "The update could not be finished, because {} cannot be written to. Until it is, talia \
             starts no server on this computer. Start the app again: it goes on with this version or \
             with the one before. If this stays, quit talia, delete that folder and start it again.",
            folder.display()
        ));
    }

    /// Nobody looks after the server then, so which of the saved ones it is has to be read here for
    /// its banner to say why.
    fn here_failed(&mut self, reason: String) {
        self.here.status = Some(first_run::Status::Failed {
            reason,
            lines: Vec::new(),
        });
        self.name_here();
        self.tell_trouble();
    }

    /// The new version runs: nothing goes back by itself any more, so its server may take up the
    /// data.
    pub fn proven(&mut self) {
        self.updater.proving = false;
        self.start_here();
    }

    /// Works on another thread, and is told what came of it.
    fn update_job(
        &mut self,
        name: &str,
        work: impl FnOnce(&dyn Fn(Heard)) -> Heard + Send + 'static,
    ) {
        let (tell, waker) = (self.updater.tell.clone(), self.waker.clone());
        let started = std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                let say = |heard| {
                    if tell.send(heard).is_ok()
                        && let Some(waker) = &waker
                    {
                        waker();
                    }
                };
                say(work(&say));
            });
        if let Err(error) = started {
            self.updater.trouble = Some(error.to_string());
        }
    }

    /// A look has answered.
    pub(super) fn update_looked(&mut self) {
        let now = self.time();
        if self.looks_after_the_run() || self.updater.is_busy() {
            return;
        }
        let state = &mut self.updater;
        let Some(update) = &mut state.update else {
            return;
        };
        let newer = self.releases.newer();
        let failed = { self.releases.failed() }
            // What lies in a folder is there also without a network.
            .filter(|_| newer.is_none_or(|newer| newer.folder.is_none()));
        match (failed, newer) {
            (Some(_), _) if update.is_offered() => {}
            (Some(why), _) => update.check_failed(why),
            (None, Some(newer)) => {
                let ready = update.downloaded.as_deref();
                if ready.is_some_and(|ready| releases::offered(&newer.version, ready)) {
                    // The release after it was taken back. What lies ready stays.
                    update.found_none();
                } else if newer.folder.is_some() || !update.has_failed_with(&newer.version) {
                    update.found(&newer.version);
                }
            }
            (None, None) => update.found_none(),
        }
        if update.downloaded.is_none() {
            state.ready = None;
        }
        let Some(version) = update.available.clone() else {
            return;
        };
        // A copy costs nothing, so one out of a folder is only not tried again while the app runs.
        let is_local = newer.is_some_and(|newer| newer.folder.is_some());
        let failed = is_local && state.versions.failed.as_ref() == Some(&version);
        if update.status == Status::Available
            && update.not_applied.as_ref() != Some(&version)
            && !failed
            && (is_local || attempts::begin(&self.store, &version, false, now))
        {
            self.fetch_update(false);
        }
    }

    /// The sign or the row of the About page was pressed: the next step of the update.
    pub fn press_update(&mut self) {
        let Some(update) = &self.updater.update else {
            return;
        };
        match (update.action(), update.available.clone()) {
            (Action::Download, Some(version)) => {
                let now = self.time();
                let _ = attempts::begin(&self.store, &version, true, now);
                self.fetch_update(true);
            }
            (Action::Install, _) => self.begin_restart(),
            _ => {}
        }
    }

    fn fetch_update(&mut self, pressed: bool) {
        let state = &mut self.updater;
        let (Some(installed), Some(update)) = (state.installed.clone(), &mut state.update) else {
            return;
        };
        let Some(version) = update.available.clone() else {
            return;
        };
        let newer = self.releases.newer();
        let newer = newer.filter(|newer| newer.version == version);
        state.release = newer.cloned();
        update.download_started();
        state.pressed = pressed;
        state.ready = None;
        state.versions.needs = None;
        let is_local = { state.release.as_ref() }.is_some_and(|one| one.folder.is_some());
        let source = versions::source(state.release.as_ref(), &state.source);
        let given_up = state.given_up.clone();
        self.update_job("update-download", move |say| {
            let Installed { package, app, this } = &installed;
            let mut said = 0.0;
            let mut heard = |percent: f64| {
                if percent.floor() > said {
                    said = percent.floor();
                    say(Heard::Received(said));
                }
            };
            let fetched = swap::get(
                &source,
                (*package, app),
                (this, &version),
                &Here::new(*package),
                &given_up,
                &mut heard,
            );
            let asks = is_local && fetched.is_ok();
            Heard::Fetched(fetched, asks.then(|| Needs::of(*package, app)))
        });
    }

    /// "Later" of the question.
    pub fn update_later(&mut self) {
        self.updater.asking = false;
        self.updater.preparing = false;
        self.updater.versions.wait_no_more();
    }

    /// "Restart to update" of the question.
    pub fn restart_to_update(&mut self) {
        self.updater.versions.unasked = None;
        self.restart();
    }

    fn restart(&mut self) {
        let state = &mut self.updater;
        let refused = |update: &Update| update.refused.is_some();
        if state.update.as_ref().is_some_and(refused) {
            state.asking = false;
            return;
        }
        if state.asking && !std::mem::replace(&mut state.preparing, true) {
            self.note_what_ends();
            self.write_down_first();
        }
    }

    fn prepare_update(&mut self) {
        let state = &mut self.updater;
        let (Some(installed), Some(ready)) = (state.installed.clone(), state.ready.clone()) else {
            state.asking = false;
            state.preparing = false;
            return;
        };
        // The server that ends with this app: started by it, or taken over from one that is gone.
        let marker = Marker::read(&self.store);
        let ours = { marker.pid }.filter(|_| marker.by == Some(std::process::id()));
        self.update_job("update-prepare", move |_| {
            let Installed { package, app, this } = &installed;
            let world = Here::new(*package).ours(ours);
            Heard::Prepared(swap::prepare(*package, app, this, &ready, &world))
        });
    }

    /// Takes what was heard. True when there is something new to draw.
    pub(super) fn updater_tick(&mut self, tx: &mut Tx) -> bool {
        let said: Vec<Heard> = self.updater.heard.try_iter().collect();
        let mut changed = !said.is_empty();
        for heard in said {
            match heard {
                Heard::Installed(may, failed) => self.update_may(may, failed),
                Heard::Received(percent) => {
                    if let Some(update) = &mut self.updater.update {
                        update.received(percent);
                    }
                }
                Heard::Fetched(fetched, needs) => self.update_fetched(fetched, needs),
                Heard::Prepared(prepared) => self.update_prepared(prepared, tx),
            }
        }
        if self.updater.trouble.is_some() && self.main().is_some() {
            let words = self.updater.trouble.take().unwrap_or_default();
            self.update_error("Could not install update", words);
            changed = true;
        }
        changed
    }

    /// The release that the app could not fetch or install: the person can still get it from its page.
    #[must_use]
    pub fn unfetched(&self) -> Option<&Newer> {
        let update = self.updater.update.as_ref()?;
        let version = update.version().filter(|_| update.needs_its_page())?;
        let known = [self.releases.newer(), self.updater.release()];
        { known.into_iter().flatten() }
            .find(|release| release.version == version && release.folder.is_none())
    }

    fn update_error(&mut self, title: &str, words: String) {
        let page = self.unfetched().map(|release| release.page.clone());
        let Some(main) = self.main_mut() else {
            return;
        };
        // The person may still look at how the app came back.
        let mut notice = Notice::error(title).text(words).lasting(FAILED);
        if let Some(page) = page {
            notice = notice.action_tx("Open downloads", move |main, tx| {
                open_page_in(main, &page, tx);
            });
            notice = notice.action_goes();
        }
        main.notify(notice);
    }

    fn update_may(&mut self, may: Result<(), Failure>, failed: Option<NotApplied>) {
        if let Some(failed) = failed.as_ref().filter(|failed| !failed.told) {
            self.updater.trouble = Some(failed.why.clone());
        }
        let Some(this) = self.updater.installed.as_ref().map(|one| one.this.clone()) else {
            return;
        };
        match may {
            Err(why) => self.updater.refused = Some(why),
            // Turned off.
            Ok(()) if self.updater.update.is_some() => {}
            Ok(()) => {
                let mut update = Update::new(&this, true, true);
                update.not_applied = failed.map(|failed| failed.version);
                self.updater.update = Some(update);
                // A look may have been quicker.
                if self.releases.newer().is_some() {
                    self.update_looked();
                }
            }
        }
    }

    fn update_fetched(&mut self, fetched: Result<Ready, Failure>, needs: Option<Needs>) {
        let state = &mut self.updater;
        let Some(update) = &mut state.update else {
            return;
        };
        let pressed = std::mem::take(&mut state.pressed);
        let is_local = { state.release.as_ref() }.is_some_and(|one| one.folder.is_some());
        // What lies ready out of a folder is told by `versions_tick`.
        state.versions.needs = needs;
        match fetched {
            Ok(ready) => {
                update.download_done(&ready.version);
                attempts::done(&self.store, &ready.version);
                state.ready = Some(ready);
                if let (true, Some(main)) = (pressed && !is_local, self.main_mut()) {
                    let words = "Restart the app from the update button to install it.";
                    main.notify(Notice::success(DOWNLOADED).text(words));
                }
            }
            // The watcher of the last update is about to end: this is looked for again.
            Err(Failure::Busy) if is_local && !pressed => {
                update.forget_offer();
                self.releases.in_folder = None;
            }
            Err(why) => {
                if is_local {
                    state.versions.failed.clone_from(&update.available);
                }
                update.download_failed(&why.to_string());
                if super::trial::updates() {
                    eprintln!("talia: the update was not taken: {why}");
                }
                // Whoever put it into the folder waits for it.
                if pressed || is_local {
                    self.update_error("Could not download update", why.to_string());
                }
            }
        }
    }

    fn update_prepared(&mut self, prepared: Result<Watcher, Failure>, tx: &mut Tx) {
        let state = &mut self.updater;
        state.preparing = false;
        // Taken back meanwhile: the watcher is let go of here.
        if !std::mem::take(&mut state.asking) {
            return;
        }
        match prepared {
            // Between the press and now an agent has begun to work.
            Ok(_) if self.stops_agents_unasked() => {}
            // Or something was written, or other machines are being updated.
            Ok(_) if self.waits_for_what_began() => {}
            // Or it can no longer be installed; the notice says why.
            Ok(_) if { self.updater.update.as_ref() }.is_some_and(|one| one.refused.is_some()) => {}
            Ok(watcher) => {
                self.updater.watcher = Some(watcher);
                // Everything a quit asks about is asked now. `Tx::quit` asks nobody.
                if super::quit_requested(self, tx) == QuitResponse::Quit {
                    tx.quit();
                }
            }
            Err(why) => {
                let state = &mut self.updater;
                let words = why.to_string();
                if let Some(update) = &mut state.update {
                    if matches!(why, Failure::Busy | Failure::Place(_) | Failure::Served) {
                        update.install_failed(&words);
                    } else {
                        // What lies there is of no use, and would not be the next time either.
                        update.not_applied.clone_from(&update.downloaded);
                        update.download_lost();
                        state.ready = None;
                    }
                }
                self.own_update_failed(&words);
                self.update_error("Could not install update", words);
            }
        }
    }

    /// How many threads run on the server that ends with the app, and on others.
    #[must_use]
    pub fn threads_running(&self) -> (usize, usize) {
        let (mut here, mut elsewhere) = (0, 0);
        for (server, screen) in self.screens_to_ask() {
            let running = screen.running_threads();
            if self.here.ends_with_the_app(server) {
                here += running;
            } else {
                elsewhere += running;
            }
        }
        (here, elsewhere)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_setting_is_read_as_upstreams() {
        for yes in ["1", "true", " yes ", "on", "y"] {
            assert!(says_yes(yes), "{yes}");
        }
        for no in ["", "0", "false", "no", "off", "TRUE", "2"] {
            assert!(!says_yes(no), "{no}");
        }
    }
}
