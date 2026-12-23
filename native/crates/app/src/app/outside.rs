//! Opening from outside: what a start of the app was given, by itself or by a second start that
//! handed over, and what becomes of it once the server has said what there is. Only one app runs.
//!
//! What may be opened at all is decided in [`talia_native_client::outside`].

use std::process::ExitCode;

use rune::{Tx, WakeKey};
use talia_native_client::connection::State as Connection;
#[cfg(unix)]
use talia_native_client::outside::socket::{self, Claim, Primary};
use talia_native_client::outside::{self, Request, Target, ThreadLink};
use talia_native_client::starts;
use talia_native_client::time::Millis;
use talia_native_client::{Call, Store};

use super::notices::Notice;
use super::right::Surface;
use super::{App, Main};

const WAKE: WakeKey = WakeKey::new(69);
/// How long a target waits for the server.
const PATIENCE: Millis = 30_000;

/// What was asked for and waits for the server. It outlives a change of the server shown.
#[derive(Default)]
pub struct Waiting(Option<Pending>);

struct Pending {
    target: String,
    until: Millis,
}

#[derive(Default)]
pub struct State {
    /// A page to open once the list has the project for threads without one: that project and
    /// the file.
    page: Option<(String, String)>,
}

impl App {
    /// Opens what a start of the program was given. The last one asked for counts.
    pub fn open_from_outside(&mut self, target: String, tx: &mut Tx) {
        let now = self.time();
        self.outside = Waiting(Some(Pending {
            target,
            until: now.saturating_add(PATIENCE),
        }));
        tick(self, now, tx);
    }

    fn open_target(&mut self, pending: Pending, tx: &mut Tx) {
        let mut origins: Vec<String> = { self.store.machines().into_iter() }
            .map(|machine| machine.origin)
            .collect();
        let known = { self.machines.known.iter() }
            .map(|machine| machine.environment_id.clone())
            .collect::<Vec<_>>();
        let Some(main) = self.main_mut() else { return };
        let current = main.address.as_ref().map(|(_, id)| id.clone());
        origins.extend(main.address.as_ref().map(|(origin, _)| origin.clone()));
        let title = could_not(&pending.target);
        match outside::target(&pending.target, &origins) {
            Err(why) => {
                main.notify(Notice::error(title).text(why));
            }
            Ok(Target::Folder(path)) => main.open_folder_from_outside(&path),
            Ok(Target::Page(path)) => main.open_page_file(&path),
            Ok(Target::Thread(link)) => match &link.environment {
                Some(other) if current.as_ref() != Some(other) => {
                    if known.contains(other) {
                        let other = other.clone();
                        self.switch_machine(&other, tx);
                        // Once that server has said what there is.
                        if self.machines.current.as_ref() == Some(&other) {
                            self.outside = Waiting(Some(pending));
                            let now = self.time();
                            tx.wake_at_unix_key(WAKE, now);
                        }
                    } else {
                        let why = "This thread is on a server this app is not paired with.";
                        main.notify(Notice::error(title).text(why));
                    }
                }
                _ => main.open_linked(&link),
            },
        }
    }
}

fn could_not(target: &str) -> String {
    format!("Could not open the {}", Target::noun(target))
}

/// Opens what waits, once it can be. True when something changed.
pub(super) fn tick(app: &mut App, now: Millis, tx: &mut Tx) -> bool {
    let mut changed = app.main_mut().is_some_and(Main::open_waiting_page);
    let Some(until) = app.outside.0.as_ref().map(|pending| pending.until) else {
        return changed;
    };
    let ready = app.main().is_some_and(Main::ready_for_outside);
    if !ready && now < until {
        tx.wake_at_unix_key(WAKE, until);
        return changed;
    }
    let Some(pending) = app.outside.0.take() else {
        return changed;
    };
    if ready {
        app.open_target(pending, tx);
        changed = true;
    } else if let Some(main) = app.main_mut() {
        let title = could_not(&pending.target);
        main.notify(Notice::error(title).text("The server did not answer."));
        changed = true;
    }
    changed
}

impl Main {
    fn ready_for_outside(&self) -> bool {
        matches!(self.view.connection, Connection::Connected { .. })
            && self.view.shell.loaded
            && !self.server_config().value().is_null()
    }

    /// A new thread has the panel beside it where a page was opened in it from outside.
    #[must_use]
    pub(crate) fn page_beside_draft(&self) -> bool {
        self.new_draft().is_some() && matches!(self.surface(), Some(Surface::Browser(_)))
    }

    /// Whether the server shown has this machine's files; says so where it has not.
    fn has_these_files(&mut self, noun: &str) -> bool {
        let origin = self.address.as_ref().map(|(origin, _)| origin.as_str());
        let system = &self.server_config().value()["environment"]["platform"]["os"];
        let here = origin.is_some_and(outside::on_this_machine) && system == outside::SYSTEM;
        if !here {
            let why = "The app shows a server on another machine, which has none of this \
                       machine's files.";
            self.notify(Notice::error(format!("Could not open the {noun}")).text(why));
        }
        here
    }

    /// The new thread of the folder's project, which is added if it is not there.
    fn open_folder_from_outside(&mut self, path: &str) {
        if !self.has_these_files("folder") {
            return;
        }
        self.close_settings();
        self.close_page();
        if let Some(project) = self.project_at(path) {
            self.new_thread_in(&project);
            return;
        }
        let project = self.new_id("project");
        let command = self.new_id("command");
        let call = outside::add_folder(&command, &project, path);
        self.call(call, move |main, answer| match answer {
            Ok(_) => {
                main.places.added = Some(project);
                main.open_added_project();
            }
            Err(refusal) => {
                main.notify(Notice::error("Failed to add project").text(refusal.text));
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
        if !self.has_these_files("file") {
            return;
        }
        if !self.browser_supported() {
            let why = "The integrated browser is unavailable in this runtime.";
            self.notify(Notice::error("Could not open the file").text(why));
            return;
        }
        self.close_settings();
        self.close_page();
        if matches!(self.surface(), Some(Surface::Browser(_)))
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
        self.call(call, move |main, answer| match answer {
            Ok(answer) => {
                if let Some(project) = answer["projectId"].as_str() {
                    main.outside.page = Some((project.to_owned(), path));
                    main.open_waiting_page();
                }
            }
            Err(refusal) => {
                main.notify(Notice::error("Could not open the file").text(refusal.text));
            }
        });
    }

    fn open_waiting_page(&mut self) -> bool {
        let Some((wanted, _)) = &self.outside.page else {
            return false;
        };
        if !{ self.view.shell.projects.iter() }.any(|one| one.id == *wanted) {
            return false;
        }
        let Some((project, path)) = self.outside.page.take() else {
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
        self.call(call, move |main, answer| {
            let origin = main.address.as_ref().map(|(origin, _)| origin.as_str());
            let address = answer.map_err(|refusal| refusal.text).and_then(|answer| {
                origin
                    .and_then(|origin| outside::page_address(origin, &answer))
                    .ok_or_else(|| "The server gave no address for it.".to_owned())
            });
            match address {
                Ok(address) => main.new_browser_tab_in(thread, Some(address)),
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
    let asked = outside::request(std::env::args_os().skip(1), folder.as_deref());
    // Pictures and scripts run by themselves.
    let Some(mut request) = asked else {
        return Ok(Start::alone(None));
    };
    request.activation = std::env::var("XDG_ACTIVATION_TOKEN")
        .or_else(|_| std::env::var("DESKTOP_STARTUP_ID"))
        .ok();
    claim_in(&Store::in_home(&crate::home()), request)
}

#[cfg(unix)]
fn claim_in(store: &Store, request: Request) -> Result<Start, ExitCode> {
    match socket::claim(store, &request) {
        Ok(Claim::Run(primary)) => Ok(Start {
            target: request.target,
            primary: Some(primary),
        }),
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

    /// Runs the app until it is quit.
    pub fn run(self) {
        let host = crate::host();
        if let Some(target) = self.target {
            let handle = host.handle();
            handle.update(move |app, tx| app.open_from_outside(target, tx));
        }
        #[cfg(unix)]
        if let Some(primary) = self.primary {
            let handle = host.handle();
            std::thread::spawn(move || {
                primary.serve(move |request| {
                    if let Some(target) = request.target {
                        handle.update(move |app, tx| app.open_from_outside(target, tx));
                    }
                    // Comes forward.
                    handle.activate(request.activation.unwrap_or_default());
                });
            });
        }
        host.run();
    }
}
