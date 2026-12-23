//! Opening from outside: what a start of the app was given, by itself or by a second start that
//! handed over, and what becomes of it once the server has said what there is. Only one app runs.
//!
//! What may be opened at all is decided in [`talia_native_client::outside`].

use std::collections::VecDeque;
use std::ffi::OsStr;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rune::{AppHandle, Tx, WakeKey};
use talia_native_client::connection::State as Connection;
#[cfg(unix)]
use talia_native_client::outside::socket::{self, Claim, Primary};
use talia_native_client::outside::{self, Arguments, Request, Target, ThreadLink};
use talia_native_client::starts;
use talia_native_client::time::Millis;
use talia_native_client::{Call, Store};

use super::notices::Notice;
use super::right::Surface;
use super::updater::{self, Installed};
use super::{App, Main};

const WAKE: WakeKey = WakeKey::new(69);
/// How long a target waits for a server that is there, and a page for its folder to be listed.
const PATIENCE: Millis = 30_000;
/// How many targets wait at once.
const MOST: usize = 8;
const NOT_HERE: &str = "The app does not find the data of the server shown on this computer, \
                        so it cannot give it this computer's files.";

/// What was asked for and is not opened yet, the oldest first. It outlives a change of the server
/// shown.
#[derive(Default)]
pub struct Waiting {
    queue: VecDeque<Pending>,
    /// Set when the app begins to quit, for the thread that takes requests.
    quitting: Option<Arc<AtomicBool>>,
}

impl Waiting {
    pub(super) fn leaving(&self) {
        if let Some(quitting) = &self.quitting {
            quitting.store(true, Ordering::SeqCst);
        }
    }
}

struct Pending {
    target: String,
    /// None while there is no server: no time counts then.
    until: Option<Millis>,
    /// The server that was switched to for it, and every server it was tried with.
    switching: Option<String>,
    tried: Vec<String>,
    /// A folder dropped on the list: it is named where it fails.
    dropped: bool,
}

impl Pending {
    fn could_not(&self) -> String {
        if self.dropped {
            let name = Path::new(&self.target).file_name();
            let name = name.map_or(self.target.as_str().into(), OsStr::to_string_lossy);
            format!("Could not add \"{name}\"")
        } else {
            format!("Could not open the {}", Target::noun(&self.target))
        }
    }
}

#[derive(Default)]
pub struct State {
    /// A page to open once the list has the project for threads without one.
    page: Option<Page>,
    /// A call whose answer opens something is under way.
    calling: bool,
}

struct Page {
    project: String,
    path: String,
    until: Option<Millis>,
}

impl App {
    /// Opens what a start of the program was given, after what was asked for before.
    ///
    /// # Errors
    /// When too much waits already.
    pub fn open_from_outside(&mut self, target: String, tx: &mut Tx) -> Result<(), String> {
        if self.outside.queue.len() >= MOST {
            return Err("The app has too much waiting to be opened already.".to_owned());
        }
        self.queue_outside(target, false, tx);
        Ok(())
    }

    /// A folder dropped on the list. However many were dropped together, each is taken.
    pub(crate) fn open_dropped_folder(&mut self, path: String, tx: &mut Tx) {
        self.queue_outside(path, true, tx);
    }

    fn queue_outside(&mut self, target: String, dropped: bool, tx: &mut Tx) {
        self.outside.queue.push_back(Pending {
            target,
            until: None,
            switching: None,
            tried: Vec::new(),
            dropped,
        });
        let now = self.time();
        tick(self, now, tx);
    }

    /// How many targets are not opened yet.
    #[must_use]
    pub fn outside_waiting(&self) -> usize {
        self.outside.queue.len()
    }

    fn open_target(&mut self, mut pending: Pending, tx: &mut Tx) {
        let machines = self.store.machines();
        let current = self.machines.current.clone();
        let Some(main) = self.main_mut() else { return };
        let mut origins: Vec<String> = { machines.iter() }
            .map(|machine| machine.origin.clone())
            .collect();
        origins.extend((!main.origin.is_empty()).then(|| main.origin.clone()));
        let title = pending.could_not();
        let target = match outside::target(&pending.target, &origins) {
            Ok(target) => target,
            Err(why) => {
                main.notify(Notice::error(title).text(why));
                return;
            }
        };
        // The server to show first, if the one shown cannot open it.
        let other = match &target {
            Target::Thread(link) => {
                let named = link.environment.as_ref();
                named.filter(|named| current.as_ref() != Some(*named))
            }
            Target::Folder(_) | Target::Page(_) if !main.has_these_files() => {
                // A paired server of this machine takes it.
                let mut all = machines.iter();
                let next = all.find(|machine| {
                    current.as_ref() != Some(&machine.environment_id)
                        && !pending.tried.contains(&machine.environment_id)
                        && outside::on_this_machine(&machine.origin)
                });
                if next.is_none() {
                    main.notify(Notice::error(title).text(NOT_HERE));
                    return;
                }
                next.map(|machine| &machine.environment_id)
            }
            _ => None,
        };
        if let Some(other) = other.cloned() {
            if !{ machines.iter() }.any(|machine| machine.environment_id == other) {
                let why = "This thread is on a server this app is not paired with.";
                main.notify(Notice::error(title).text(why));
                return;
            }
            pending.tried.extend(current);
            pending.tried.push(other.clone());
            pending.switching = Some(other.clone());
            pending.until = None;
            self.outside.queue.push_front(pending);
            self.switch_machine(&other, tx);
            tx.wake_at_unix_key(WAKE, self.time());
            return;
        }
        match target {
            Target::Folder(path) => {
                let failed = if pending.dropped {
                    title
                } else {
                    "Failed to add project".to_owned()
                };
                main.open_folder_from_outside(&path, failed);
            }
            Target::Page(path) => main.open_page_file(&path),
            Target::Thread(link) => main.open_linked(&link),
        }
    }
}

/// Opens what waits, once it can be. True when something changed.
pub(super) fn tick(app: &mut App, now: Millis, tx: &mut Tx) -> bool {
    let (mut changed, page_due) = app
        .main_mut()
        .map_or((false, None), |main| main.page_tick(now));
    let wake = |tx: &mut Tx, due: Option<Millis>| {
        if let Some(due) = due.into_iter().chain(page_due).min() {
            tx.wake_at_unix_key(WAKE, due);
        }
    };
    let shown = app.main().map(|main| {
        let current = app.machines.current.clone();
        (main.ready_for_outside(), main.busy_from_outside(), current)
    });
    let Some(pending) = app.outside.queue.front_mut() else {
        wake(tx, None);
        return changed;
    };
    // No time counts while there is no server.
    let Some((ready, busy, current)) = shown else {
        pending.until = None;
        return changed;
    };
    let until = *pending
        .until
        .get_or_insert_with(|| now.saturating_add(PATIENCE));
    let arrived = pending.switching.is_none() || pending.switching == current;
    let late = now >= until;
    // One at a time, so that what was asked for last is what shows.
    if !late && !(ready && arrived && !busy) {
        wake(tx, Some(until));
        return changed;
    }
    let Some(pending) = app.outside.queue.pop_front() else {
        return changed;
    };
    if ready && arrived {
        app.open_target(pending, tx);
        changed = true;
    } else {
        let machines = app.store.machines();
        let gone = pending.switching.as_ref().is_some_and(|wanted| {
            !{ machines.iter() }.any(|machine| machine.environment_id == *wanted)
        });
        let why = if gone {
            "The app is not paired with that server any more."
        } else {
            "The server did not answer."
        };
        if let Some(main) = app.main_mut() {
            main.notify(Notice::error(pending.could_not()).text(why));
            changed = true;
        }
    }
    wake(tx, (!app.outside.queue.is_empty()).then_some(now));
    changed
}

impl Main {
    fn ready_for_outside(&self) -> bool {
        matches!(self.view.connection, Connection::Connected { .. })
            && self.view.shell.loaded
            && !self.server_config().value().is_null()
    }

    fn busy_from_outside(&self) -> bool {
        self.outside.calling || self.outside.page.is_some() || self.places.added.is_some()
    }

    /// Whether the server shown has this machine's files, so that a path here is a path there.
    fn has_these_files(&self) -> bool {
        outside::data_is_here(self.server_config().value())
    }

    /// The new thread of the folder's project, which is added if it is not there.
    fn open_folder_from_outside(&mut self, path: &str, failed: String) {
        self.close_settings();
        self.close_page();
        if let Some(project) = self.project_at(path) {
            self.new_thread_in(&project);
            return;
        }
        let project = self.new_id("project");
        let command = self.new_id("command");
        let call = outside::add_folder(&command, &project, path);
        self.outside.calling = true;
        self.call(call, move |main, answer| {
            main.outside.calling = false;
            match answer {
                Ok(_) => {
                    main.places.added = Some(project);
                    main.open_added_project();
                }
                Err(refusal) => {
                    main.notify(Notice::error(failed).text(refusal.text));
                }
            }
        });
    }

    fn open_linked(&mut self, link: &ThreadLink) {
        let mut named = link.threads.iter();
        if let Some(thread) = named.find(|id| self.view.shell.thread(id).is_some()) {
            self.close_settings();
            self.open_thread(thread);
        } else {
            let why = "This thread is not in the list of threads.";
            self.notify(Notice::error("Could not open the link").text(why));
        }
    }

    /// A web page from a file, in the thread's browser: the open thread's if that shows the
    /// browser already, else a new thread's without a project.
    fn open_page_file(&mut self, path: &str) {
        if !self.browser_supported() {
            let why = "The integrated browser is unavailable in this runtime.";
            self.notify(Notice::error("Could not open the file").text(why));
            return;
        }
        self.close_settings();
        self.close_page();
        if self.shows_beside(|surface| matches!(surface, Surface::Browser(_)))
            && let Some(thread) = self.thread_id().map(str::to_owned)
        {
            self.show_page_file(thread, path);
            return;
        }
        if self.scratch_root().is_none() {
            let why = "Off on this server: its data folder is inside a git repo";
            self.notify(Notice::error("Could not open the file").text(why));
            return;
        }
        let path = path.to_owned();
        let call = Call::change("projects.ensureScratch", starts::ensure_scratch());
        self.outside.calling = true;
        self.call(call, move |main, answer| {
            main.outside.calling = false;
            match answer {
                Ok(answer) => {
                    if let Some(project) = answer["projectId"].as_str() {
                        main.outside.page = Some(Page {
                            project: project.to_owned(),
                            path,
                            until: None,
                        });
                        // The next tick opens it, in the pane the person is in then: this answer
                        // runs in the pane that asked, which may show something else by now.
                    }
                }
                Err(refusal) => {
                    main.notify(Notice::error("Could not open the file").text(refusal.text));
                }
            }
        });
    }

    /// The page that waits for its folder: opened, or given up. With when to look again.
    fn page_tick(&mut self, now: Millis) -> (bool, Option<Millis>) {
        if self.open_waiting_page() {
            return (true, None);
        }
        let Some(page) = &mut self.outside.page else {
            return (false, None);
        };
        let until = *page
            .until
            .get_or_insert_with(|| now.saturating_add(PATIENCE));
        if now < until {
            return (false, Some(until));
        }
        self.outside.page = None;
        let why = "The server did not list the folder for it.";
        self.notify(Notice::error("Could not open the file").text(why));
        (true, None)
    }

    fn open_waiting_page(&mut self) -> bool {
        let Some(page) = &self.outside.page else {
            return false;
        };
        if !{ self.view.shell.projects.iter() }.any(|one| one.id == page.project) {
            return false;
        }
        let Some(Page { project, path, .. }) = self.outside.page.take() else {
            return false;
        };
        self.new_thread_in(&project);
        let new = self.new_draft();
        if let Some(thread) = new
            .filter(|draft| draft.row.project_id == project)
            .map(|draft| draft.row.id.clone())
        {
            self.show_page_file(thread, &path);
        }
        true
    }

    fn show_page_file(&mut self, thread: String, path: &str) {
        let call = outside::page(&thread, path);
        self.outside.calling = true;
        self.call(call, move |main, answer| {
            main.outside.calling = false;
            let address = answer.map_err(|refusal| refusal.text).and_then(|answer| {
                outside::page_address(&main.origin, &answer)
                    .ok_or_else(|| "The server gave no address for it.".to_owned())
            });
            match address {
                Ok(address) => main.new_browser_tab_in(thread, Some(address), |refusal| {
                    Notice::error("Could not open the file").text(refusal.text.clone())
                }),
                Err(why) => {
                    main.notify(Notice::error("Could not open the file").text(why));
                }
            }
        });
    }
}

/// How this process goes on: as the app, unless one runs already and took what it was given.
pub struct Start {
    target: Option<String>,
    #[cfg(unix)]
    primary: Option<Primary>,
}

/// Before anything of a window is made.
///
/// # Errors
/// With the code to end with: another app runs, and was handed what this start was given (or could
/// not be, which is printed).
pub fn claim() -> Result<Start, ExitCode> {
    let folder = std::env::current_dir().ok();
    let tooling: Vec<&str> = { rune::tooling::flags().iter() }
        .flat_map(|flag| [Some(flag.name), flag.short])
        .flatten()
        .collect();
    let given = std::env::args_os().skip(1);
    let mut request = match outside::arguments(given, folder.as_deref(), &tooling) {
        Arguments::Ask(request) => request,
        // Pictures and scripts run by themselves.
        Arguments::Alone => return Ok(Start::alone(None)),
        Arguments::Refused(why) => {
            eprintln!("talia: {why}");
            return Err(ExitCode::from(2));
        }
    };
    request.activation = std::env::var("XDG_ACTIVATION_TOKEN")
        .or_else(|_| std::env::var("DESKTOP_STARTUP_ID"))
        .ok();
    claim_in(&Store::in_home(&crate::home()), request)
}

#[cfg(unix)]
fn claim_in(store: &Store, request: Request) -> Result<Start, ExitCode> {
    match socket::claim(store, &request) {
        Ok(Claim::Run(primary)) => {
            if let Some(error) = primary.trouble() {
                eprintln!("talia: a second start cannot reach this one: {error}");
            }
            Ok(Start {
                target: request.target,
                primary: Some(primary),
            })
        }
        Ok(Claim::Handed(Ok(()))) => Err(ExitCode::SUCCESS),
        Ok(Claim::Handed(Err(why))) => {
            eprintln!("talia: {why}");
            Err(ExitCode::FAILURE)
        }
        Err(error) => {
            eprintln!("talia: a second start will not find this one: {error}");
            Ok(Start::alone(request.target))
        }
    }
}

#[cfg(not(unix))]
fn claim_in(_: &Store, request: Request) -> Result<Start, ExitCode> {
    Ok(Start::alone(request.target))
}

impl Start {
    fn alone(target: Option<String>) -> Self {
        Self {
            target,
            #[cfg(unix)]
            primary: None,
        }
    }

    /// Runs the app until it is quit. `installed`: where it lies, when a release has it so.
    pub fn run(self, installed: Option<Installed>) {
        self.run_with(installed, |_| ());
    }

    /// The same; `first` may change the app before anything of it begins, and stays in touch.
    pub fn run_with(self, installed: Option<Installed>, first: impl FnOnce(AppHandle<App>)) {
        // Pictures and scripts are no start of the app, and only one that runs alone looks after
        // its own files.
        #[cfg(unix)]
        let installed = installed.filter(|_| self.primary.is_some());
        let proving = installed.as_ref().is_some_and(updater::starts);
        let host = crate::host();
        first(host.handle());
        if updater::turned_off() {
            host.handle().update(|app, _| app.turn_updates_off());
        }
        if let Some(installed) = installed {
            if proving {
                updater::prove(installed.clone(), host.handle());
            }
            let handle = host.handle();
            handle.update(move |app, _| app.is_installed(installed, proving));
        }
        if let Some(target) = self.target {
            let handle = host.handle();
            // The first of an empty queue is never refused.
            handle.update(move |app, tx| drop(app.open_from_outside(target, tx)));
        }
        #[cfg(unix)]
        if let Some(primary) = self.primary {
            let handle = host.handle();
            let quitting = primary.quitting();
            handle.update(move |app, _| app.outside.quitting = Some(quitting));
            std::thread::spawn(move || {
                primary.serve(move |request, delivery| {
                    let window = handle.clone();
                    handle.update(move |app, tx| {
                        delivery.open(|| {
                            if let Some(target) = request.target {
                                app.open_from_outside(target, tx)?;
                            }
                            // Comes forward.
                            window.activate(request.activation.unwrap_or_default());
                            Ok(())
                        });
                    });
                });
            });
        }
        host.run();
    }
}
