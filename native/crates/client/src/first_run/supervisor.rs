//! The thread that has a server on this computer: it uses the one that runs, or starts one, signs
//! the app in to it, and starts it again when it ends.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use tokio::process::{Child, Command};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use super::keep::{alive, private, program_now, signal};
use super::{
    Made, Marker, Record, log_errors, loopback, pairing_url, record, restart_after,
    service_installed, shown_lines,
};
use crate::access::{Extent, extent};
use crate::http::{self, HttpError};
use crate::pairing::Pairing;
use crate::store::{Session, Store};
use crate::wire::Environment;

/// Between two looks for a server that is awaited, and for one that is there.
const LOOK: Duration = Duration::from_millis(200);
const WATCH: Duration = Duration::from_secs(2);
/// Upstream says after three minutes that its server has not answered, and goes on waiting.
const READY_LOOKS: u32 = 3 * 60 * 5;
/// How long a service is awaited before the app says that it does not run.
const SERVICE_LOOKS: u32 = 10 * 5;
/// The server's exit when another has its data folder.
const TAKEN: i32 = 78;
/// When starts have found the folder taken for so long, the app says so. It goes on. By the time and
/// not by the starts: each waits for the folder itself before it gives up.
const TAKEN_PATIENCE: Duration = Duration::from_secs(3 * 60);
const PAIR_PATIENCE: Duration = Duration::from_secs(30);
const HUNG: &str = "`talia pair` did not finish.";
/// How long a server is given to end while the app quits, as upstream gives its own; then it is
/// killed.
const END_PATIENCE: Duration = Duration::from_secs(5);
/// The switch of `talia pair` for every scope, and how a program from before it refuses it.
const EVERY_SCOPE: &str = "--administrative";
const UNKNOWN_FLAG: &str = "Unrecognized flag: --administrative";
/// What the server that was started prints, in the app's folder.
const OUTPUT: &str = "local-server.log";

/// Where the server on this computer is and how it is started.
#[derive(Clone, Debug)]
pub struct Local {
    /// None: there is no program of a server, so none is started. One that runs is still used.
    pub program: Option<PathBuf>,
    /// Its data folder.
    pub base_dir: PathBuf,
    pub home: PathBuf,
    /// `XDG_CONFIG_HOME`, where systemd's units of the user are.
    pub config_home: Option<PathBuf>,
    /// The environment of what is started. None: the app's, without what `T3CODE_*` and `TALIA_*`
    /// would tell a server, but with the account service of Talia Connect.
    pub env: Option<Vec<(OsString, OsString)>>,
    /// The port asked for until one is kept. None: the server's own choice.
    pub first_port: Option<u16>,
    /// The wait before the second start of one that did not come up.
    pub first_delay: Duration,
}

impl Local {
    /// The program, with the environment and the folder that a server is started with.
    pub(super) fn command(&self, program: &Path) -> Command {
        let mut command = Command::new(program);
        if let Some(env) = &self.env {
            command.env_clear().envs(env.iter().cloned());
        } else {
            for (name, _) in std::env::vars_os().filter(|(name, _)| for_a_server(name)) {
                command.env_remove(name);
            }
        }
        command.current_dir(&self.home).stdin(Stdio::null());
        command
    }

    /// Has macOS look through a program that is new here now, which takes it seconds at the first
    /// start of one, so that the server does not wait for it later. The program is only asked for
    /// its version: it reads and writes no data.
    pub fn warm(&self) {
        if !cfg!(target_os = "macos") {
            return;
        }
        let Some(program) = &self.program else {
            return;
        };
        let mut command = std::process::Command::new(program);
        command.arg("--version").current_dir(&self.home);
        if let Some(env) = &self.env {
            command.env_clear().envs(env.iter().cloned());
        } else {
            for (name, _) in std::env::vars_os().filter(|(name, _)| for_a_server(name)) {
                command.env_remove(name);
            }
        }
        { command.stdin(Stdio::null()) }
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // Not looked at in time, it is looked at when the server starts.
        let _ = std::thread::Builder::new()
            .name("talia-warm".to_owned())
            .spawn(move || command.status());
    }
}

/// What there is to say of the server on this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Looking for one, or waiting for the one just started.
    Starting,
    Ready {
        origin: String,
        environment_id: String,
        /// The sign-in that was just made: the app had none for it, or one that lacks scopes.
        session: Option<Session>,
    },
    /// Nothing more is tried until [`Supervisor::try_again`]; one that comes up is still used.
    Failed { reason: String, lines: Vec<String> },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scopes {
    Standard,
    Every,
}

enum Order {
    TryAgain,
    Pair,
    Removed(String),
    EveryScope(String),
    GoesBy(String, Extent, bool),
    Ended(String),
    Publish(Option<u16>, std::sync::mpsc::Sender<io::Result<()>>),
    Stop,
}

/// Looks after the server on this computer until it is dropped. A server that it started ends
/// with it.
pub struct Supervisor {
    orders: mpsc::UnboundedSender<Order>,
    thread: Option<JoinHandle<()>>,
    ends_with_it: Arc<AtomicBool>,
    /// The session that another is being made for ([`Supervisor::every_scope`]).
    widens: watch::Sender<Option<String>>,
}

impl Supervisor {
    /// `tell` is called from another thread.
    ///
    /// # Errors
    /// When the system gives no thread.
    pub fn start(
        local: Local,
        store: Store,
        tell: impl Fn(Status) + Send + 'static,
    ) -> io::Result<Self> {
        let (orders, received) = mpsc::unbounded_channel();
        let ends_with_it = Arc::new(AtomicBool::new(false));
        let widens = watch::Sender::new(None);
        let tell = Box::new(tell);
        let watch = Watch::new(local, store, tell, ends_with_it.clone(), widens.clone());
        let thread = std::thread::Builder::new()
            .name("local-server".to_owned())
            .spawn(move || run(watch, received))?;
        Ok(Self {
            orders,
            thread: Some(thread),
            ends_with_it,
            widens,
        })
    }

    /// After a failure: starts it, or signs in, once more.
    pub fn try_again(&self) {
        let _ = self.orders.send(Order::TryAgain);
    }

    /// Signs in once more: its sign-in was removed or is not accepted.
    pub fn pair_again(&self) {
        let _ = self.orders.send(Order::Pair);
    }

    /// The person removed a server: if it is this computer's, it stays removed.
    pub fn removed(&self, environment_id: &str) {
        let _ = self.orders.send(Order::Removed(environment_id.to_owned()));
    }

    /// The app's sign-in, whose session this is, is of a time before it asked for every scope:
    /// makes another beside it, where the server's program can. Said again for the same one, as
    /// after a lost connection, it does not begin again.
    pub fn every_scope(&self, session_id: &str) {
        let new = self.widens.send_if_modified(|widens| {
            let new = widens.as_deref() != Some(session_id);
            if new {
                *widens = Some(session_id.to_owned());
            }
            new
        });
        if new {
            let _ = self.orders.send(Order::EveryScope(session_id.to_owned()));
        }
    }

    /// Waits until what [`Supervisor::every_scope`] asked for was made or given up.
    pub async fn have_asked(&self) {
        let mut widens = self.widens.subscribe();
        // It is there for as long as the supervisor.
        let _ = widens.wait_for(Option::is_none).await;
    }

    /// See [`Marker::went_by`].
    pub fn goes_by(&self, session_id: &str, extent: Extent, by_key: bool) {
        let _ = self
            .orders
            .send(Order::GoesBy(session_id.to_owned(), extent, by_key));
    }

    /// The session, of [`Marker::left_over`] or [`Marker::made_here`], is over.
    pub fn ended(&self, session_id: &str) {
        let _ = self.orders.send(Order::Ended(session_id.to_owned()));
    }

    /// Has the server of this app published on the tailnet at this https port, or not any more, from
    /// now on: it is ended, and started again with that. The answer comes when it has ended; an
    /// error when the choice could not be kept, and then nothing has changed.
    pub fn publish(&self, port: Option<u16>) -> std::sync::mpsc::Receiver<io::Result<()>> {
        let (tell, told) = std::sync::mpsc::channel();
        let _ = self.orders.send(Order::Publish(port, tell));
        told
    }

    /// Whether the server on this computer is one that ends with the app.
    #[must_use]
    pub fn ends_with_it(&self) -> bool {
        self.ends_with_it.load(Ordering::Relaxed)
    }

    /// Ends the server this app started, and waits a moment for it.
    pub fn stop(&mut self) {
        let _ = self.orders.send(Order::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run(mut watch: Watch, mut orders: mpsc::UnboundedReceiver<Order>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let runtime = match runtime {
        Ok(runtime) => runtime,
        Err(error) => {
            watch.failure(format!("talia's server cannot be looked after: {error}"));
            return;
        }
    };
    runtime.block_on(async {
        loop {
            // An order ends the wait; the step begins again.
            let order = tokio::select! {
                order = orders.recv() => order,
                () = watch.step() => {
                    let ours = watch.ours().is_some();
                    watch.ends_with_it.store(ours, Ordering::Relaxed);
                    continue;
                }
            };
            match order {
                Some(Order::TryAgain) => watch.begin_again(),
                Some(Order::Pair) => {
                    watch.begin_again();
                    watch.pair_again = true;
                }
                Some(Order::Removed(id)) => {
                    if Marker::read(&watch.store).environment_id.as_deref() == Some(id.as_str()) {
                        watch.had(&id);
                        // Nothing is to take the place of what is gone.
                        watch.have_asked();
                    }
                }
                Some(Order::EveryScope(session)) => {
                    watch.widens.send_replace(Some(session.clone()));
                    watch.lacks = Some(Lacks { session, failed: 0 });
                    watch.pause = Duration::ZERO;
                }
                // Without a note the next start asks once more.
                Some(Order::GoesBy(session, extent, by_key)) => {
                    watch.change_marker(|marker| marker.went_by(&session, extent, by_key));
                }
                Some(Order::Ended(session)) => watch.change_marker(|marker| {
                    marker.replaces.retain(|one| *one != session);
                    marker.made.retain(|made| made.session != session);
                }),
                Some(Order::Publish(port, tell)) => {
                    let done = watch.publish(port).await;
                    let _ = tell.send(done);
                }
                Some(Order::Stop) | None => return watch.end().await,
            }
        }
    });
    // A name lookup under way would be waited for.
    runtime.shutdown_background();
}

/// A sign-in that is to have every scope.
struct Lacks {
    /// The id of its session.
    session: String,
    /// How often that failed.
    failed: u32,
}

/// The sign-in that is saved for the server.
#[derive(Default)]
struct Saved {
    session: Option<String>,
    /// Somebody made it for less than the standard scopes, or it is not known that nobody did.
    less: bool,
}

struct Paired {
    session: Session,
    /// None: the server did not say.
    extent: Option<Extent>,
}

enum NotPaired {
    /// The program is from before `talia pair --administrative`, as it says itself.
    UnknownFlag,
    /// The program hung.
    TimedOut,
    Failed(Vec<String>),
}

struct Watch {
    ends_with_it: Arc<AtomicBool>,
    local: Local,
    store: Store,
    tell: Box<dyn Fn(Status) + Send>,
    told: Option<Status>,
    /// The server this app started, while it runs.
    child: Option<Child>,
    /// Looks since the wait for an answer began.
    looks: u32,
    /// Starts in a row that did not come up.
    failed: u32,
    /// How long the server's log was when the last one was started.
    log_from: u64,
    /// The record of the server that answers.
    up: Option<Record>,
    /// Signed in to already, so that it is not done twice while the app saves it.
    paired: Option<(String, String)>,
    pair_again: bool,
    lacks: Option<Lacks>,
    widens: watch::Sender<Option<String>>,
    /// One was made for that while the app runs.
    widened: bool,
    /// Signing in failed; not tried again until asked or until the server is another.
    refused: bool,
    taken: Taken,
    /// A record that may be left over from a server that is gone.
    stale: Option<Record>,
    /// One was doubted already: the next failure to sign in is said.
    doubted: bool,
    given_up: bool,
    pause: Duration,
}

/// The starts in a row that found another server with the data folder.
#[derive(Default)]
struct Taken {
    starts: u32,
    /// When the first of them ended.
    since: Option<Instant>,
    is_said: bool,
}

impl Taken {
    /// One more. True when that is to be said now.
    fn once_more(&mut self, now: Instant) -> bool {
        self.starts = self.starts.saturating_add(1);
        let since = *self.since.get_or_insert(now);
        let is_long = now.saturating_duration_since(since) >= TAKEN_PATIENCE;
        is_long && !std::mem::replace(&mut self.is_said, is_long)
    }

    /// The other one may still be ending: the folder is tried again, soon and then slower.
    fn pause(&self) -> Duration {
        (LOOK * (1 << self.starts.min(4))).min(WATCH)
    }
}

impl Watch {
    fn new(
        local: Local,
        store: Store,
        tell: Box<dyn Fn(Status) + Send>,
        ends_with_it: Arc<AtomicBool>,
        widens: watch::Sender<Option<String>>,
    ) -> Self {
        Self {
            ends_with_it,
            local,
            store,
            tell,
            told: None,
            child: None,
            looks: 0,
            failed: 0,
            log_from: 0,
            up: None,
            paired: None,
            pair_again: false,
            lacks: None,
            widens,
            widened: false,
            refused: false,
            taken: Taken::default(),
            stale: None,
            doubted: false,
            given_up: false,
            pause: Duration::ZERO,
        }
    }

    fn say(&mut self, status: Status) {
        if self.told.as_ref() != Some(&status) {
            self.told = Some(status.clone());
            (self.tell)(status);
        }
    }

    fn failure(&mut self, reason: String) {
        let lines = self.lines();
        self.say(Status::Failed { reason, lines });
    }

    fn begin_again(&mut self) {
        self.told = None;
        self.given_up = false;
        self.refused = false;
        self.taken = Taken::default();
        self.stale = None;
        self.doubted = false;
        self.failed = 0;
        self.looks = 0;
        self.pause = Duration::ZERO;
    }

    fn change_marker(&self, change: impl FnOnce(&mut Marker)) {
        let marker = Marker::read(&self.store);
        let mut next = marker.clone();
        change(&mut next);
        if next != marker {
            let _ = next.write(&self.store);
        }
    }

    async fn step(&mut self) {
        tokio::time::sleep(self.pause).await;
        self.pause = LOOK;
        if self.ended().await {
            return;
        }
        // A record whose process is gone is stale: whatever has its port now is not the server.
        let record = record(&self.local.base_dir)
            .filter(|record| self.stale.as_ref() != Some(record))
            .filter(|record| self.up.as_ref() == Some(record) || alive(record.pid));
        if let Some(record) = record
            && let Ok(environment) = http::environment(&record.origin).await
        {
            self.present(record, environment).await;
        } else {
            self.absent();
        }
    }

    /// Takes note of a server that ended. `true` when a wait was set.
    async fn ended(&mut self) -> bool {
        let Some(status) =
            { self.child.as_mut() }.and_then(|child| child.try_wait().ok().flatten())
        else {
            return false;
        };
        self.child = None;
        self.looks = 0;
        if status.code() == Some(TAKEN) {
            // What was doubted is the server that has the folder after all.
            self.stale = None;
            let is_to_be_said = self.taken.once_more(Instant::now());
            self.pause = self.taken.pause();
            if is_to_be_said {
                self.failure(
                    "Another talia server has this computer's data folder but does not answer."
                        .to_owned(),
                );
            }
            return true;
        }
        self.taken = Taken::default();
        if self.up.take().is_some() {
            self.say(Status::Starting);
            self.pause = self.local.first_delay;
            return true;
        }
        self.start_failed(format!(
            "talia's server did not start: it ended with {status}."
        ));
        true
    }

    fn start_failed(&mut self, reason: String) {
        self.failed += 1;
        match restart_after(self.failed, self.local.first_delay) {
            Some(delay) => self.pause = delay,
            None => {
                self.given_up = true;
                self.pause = WATCH;
                self.failure(reason);
            }
        }
    }

    /// Nothing answers for the data folder.
    fn absent(&mut self) {
        if self.up.take().is_some() {
            self.looks = 0;
            self.refused = false;
            self.say(Status::Starting);
        }
        if self.given_up {
            self.pause = WATCH;
            return;
        }
        if self.child.is_some() {
            self.looks = self.looks.saturating_add(1);
            // It is not ended: a long first start is preparing its data.
            if self.looks == READY_LOOKS {
                self.failure(
                    "talia's server has not answered for three minutes. It may still be \
                     preparing its data; the app goes on waiting."
                        .to_owned(),
                );
            }
            return;
        }
        let local = &self.local;
        if service_installed(&local.home, local.config_home.as_deref(), &local.base_dir) {
            self.say_starting_unless_failed();
            self.looks = self.looks.saturating_add(1);
            if self.looks >= SERVICE_LOOKS {
                self.pause = WATCH;
                self.failure(
                    "talia's service on this computer is not running. Start it with \
                     `talia service restart`."
                        .to_owned(),
                );
            }
            return;
        }
        self.spawn();
    }

    fn say_starting_unless_failed(&mut self) {
        if !matches!(self.told, Some(Status::Failed { .. })) {
            self.say(Status::Starting);
        }
    }

    fn spawn(&mut self) {
        let Some(program) = self.local.program.clone() else {
            self.given_up = true;
            self.failure("The program of talia's server was not found beside the app.".to_owned());
            return;
        };
        self.say_starting_unless_failed();
        match self.start_server(&program) {
            Ok(child) => {
                // Noted at once: an app that is gone before it answers leaves a server that the
                // next one still knows for its own.
                let mut marker = Marker::read(&self.store);
                marker.pid = child.id();
                marker.started_at = None;
                marker.by = Some(std::process::id());
                let _ = marker.write(&self.store);
                self.child = Some(child);
                self.looks = 0;
            }
            Err(error) => {
                self.start_failed(format!("talia's server could not be started: {error}"));
            }
        }
    }

    fn start_server(&mut self, program: &Path) -> io::Result<Child> {
        let marker = Marker::read(&self.store);
        let port = marker.port.filter(|port| free(*port));
        let port = port.or(self.local.first_port);
        self.store.make_folder()?;
        let output = self.store.folder().join(OUTPUT);
        let _ = std::fs::remove_file(&output);
        let output = private(&output)?;
        self.log_from = std::fs::metadata(self.log()).map_or(0, |log| log.len());
        let mut command = self.local.command(program);
        // As a service it prints no pairing link, so its output can be kept.
        command.args(["serve", "--service", "--base-dir"]);
        command.arg(&self.local.base_dir);
        if let Some(port) = port {
            command.arg("--port").arg(port.to_string());
        }
        if let Some(port) = marker.serve_port {
            command.args(["--tailscale-serve", "--tailscale-serve-port"]);
            command.arg(port.to_string());
        }
        command.stdout(output.try_clone()?).stderr(output);
        command.spawn()
    }

    async fn present(&mut self, record: Record, environment: Environment) {
        self.failed = 0;
        self.looks = 0;
        self.taken = Taken::default();
        self.given_up = false;
        self.pause = WATCH;
        let id = environment.environment_id;
        let before = Marker::read(&self.store);
        if self.up.as_ref() != Some(&record) {
            self.refused = false;
            self.remember(&record, &id);
            self.up = Some(record.clone());
        }
        if self.refused {
            return;
        }
        let origin = record.origin.clone();
        let signed_in = (id.clone(), origin.clone());
        let mut machines = self.store.machines().into_iter();
        let machine = machines.find(|machine| machine.environment_id == id);
        let saved = machine.is_some();
        let unsaved = match machine {
            // The one that is gone was removed, and stays so.
            None => Marker::read(&self.store).signed_in.as_ref() != Some(&id),
            Some(machine) => {
                self.had(&id);
                // The port changed. An address of another kind was paired with by hand.
                machine.origin != origin && loopback(&machine.origin)
            }
        };
        if !self.pair_again && (!unsaved || self.paired.as_ref() == Some(&signed_in)) {
            self.say(Status::Ready {
                origin: origin.clone(),
                environment_id: id.clone(),
                session: None,
            });
            if !saved {
                // Removed, or not kept: what is made for it would bring it back.
                self.have_asked();
            } else if let Some(session) = self.pair_for_every_scope(&origin, &id).await {
                self.say(Status::Ready {
                    origin,
                    environment_id: id,
                    session: Some(session),
                });
            }
            return;
        }
        match self.pair_new(&origin, &id, saved).await {
            Ok(session) => {
                self.pair_again = false;
                self.have_asked();
                self.paired = Some(signed_in);
                self.say(Status::Ready {
                    origin,
                    environment_id: id,
                    session: Some(session),
                });
            }
            // Not the server this app knows, and it gives no sign-in: its record may be left
            // over, with the process id and the port another's by now.
            Err(_) if !self.doubted && before.environment_id.as_ref() != Some(&id) => {
                self.doubted = true;
                self.stale = Some(record);
                self.up = None;
                let _ = before.write(&self.store);
                self.pause = LOOK;
            }
            Err(lines) => {
                self.pair_again = false;
                self.refused = true;
                self.say(Status::Failed {
                    reason: "The app could not sign in to the server on this computer.".to_owned(),
                    lines,
                });
            }
        }
    }

    /// Whether this app started it, or an app that is gone did.
    fn owns(&self, marker: &Marker, record: &Record) -> bool {
        if self.child.as_ref().and_then(Child::id) == Some(record.pid) {
            return true;
        }
        marker.pid == Some(record.pid)
            // None: it was started and the app has not seen it answer.
            && { marker.started_at.as_ref() }.is_none_or(|at| *at == record.started_at)
            && marker
                .by
                .is_none_or(|by| by == std::process::id() || !alive(by))
    }

    fn remember(&self, record: &Record, environment_id: &str) {
        let marker = Marker::read(&self.store);
        let mut next = marker.clone();
        next.environment_id = Some(environment_id.to_owned());
        if self.owns(&marker, record) {
            next.port = Some(record.port);
            next.pid = Some(record.pid);
            next.started_at = Some(record.started_at.clone());
            next.by = Some(std::process::id());
        }
        if next != marker {
            // Without it the next start uses another port and leaves this server running.
            let _ = next.write(&self.store);
        }
    }

    /// Notes that the app has a sign-in for this server.
    fn had(&self, environment_id: &str) {
        let mut marker = Marker::read(&self.store);
        if marker.signed_in.as_deref() != Some(environment_id) {
            marker.signed_in = Some(environment_id.to_owned());
            let _ = marker.write(&self.store);
        }
    }

    /// Signs in with every scope, as upstream's desktop app has them at its own server
    /// (`AuthAdministrativeClientScopes`), or with the standard ones where that cannot be had. One
    /// that takes the place of a `saved` one that somebody made for less gets the standard ones.
    async fn pair_new(
        &self,
        origin: &str,
        environment_id: &str,
        saved: bool,
    ) -> Result<Session, Vec<String>> {
        let before = if saved {
            self.saved_one(origin, environment_id).await
        } else {
            // The app went by one that it could not keep, or that was removed since: nobody has
            // its token.
            Saved {
                session: Marker::read(&self.store).goes_by,
                less: false,
            }
        };
        let mut marker = Marker::read(&self.store);
        marker.less = Some(before.less);
        // Without it the app takes a note of its own once it is signed in.
        let _ = marker.write(&self.store);
        let replaces = before.session.as_deref();
        if !before.less && !self.cannot_give_every_scope() {
            let paired = self.pair(origin, environment_id, Scopes::Every, replaces);
            match paired.await {
                Ok(paired) => return Ok(paired.session),
                Err(NotPaired::UnknownFlag) => self.note_no_every_scope(),
                // It would hang once more, for as long.
                Err(NotPaired::TimedOut) => return Err(vec![HUNG.to_owned()]),
                // It may pass. The app needs a sign-in now, and asks for the rest of the scopes
                // once it has one.
                Err(NotPaired::Failed(_)) => {}
            }
        }
        let paired = self.pair(origin, environment_id, Scopes::Standard, replaces);
        match paired.await {
            Ok(paired) => Ok(paired.session),
            Err(NotPaired::Failed(lines)) => Err(lines),
            Err(NotPaired::TimedOut) => Err(vec![HUNG.to_owned()]),
            Err(NotPaired::UnknownFlag) => Err(Vec::new()),
        }
    }

    /// What is known of the saved sign-in whose place another is to take: from the app's last
    /// connection, or else, where an older app saved it, from the server itself.
    async fn saved_one(&self, origin: &str, environment_id: &str) -> Saved {
        let marker = Marker::read(&self.store);
        if let Some(less) = marker.less {
            let session = marker.goes_by;
            return Saved { session, less };
        }
        let unknown = Saved {
            session: None,
            less: true,
        };
        let Some(Ok(session)) = self.store.open(environment_id) else {
            return unknown;
        };
        if !this_computer(origin).await {
            return unknown;
        }
        let there = Session {
            origin: origin.to_owned(),
            ..session
        };
        match http::own_session(&there).await {
            Ok((session, scopes)) => Saved {
                session: Some(session),
                less: extent(&scopes) == Extent::Less,
            },
            // It is over, so it allows nothing that would have to stay as it is.
            Err(HttpError::SignInRefused) => Saved::default(),
            Err(_) => unknown,
        }
    }

    fn cannot_give_every_scope(&self) -> bool {
        let now = { self.local.program.as_deref() }.and_then(program_now);
        now.is_some() && Marker::read(&self.store).no_every_scope == now
    }

    fn note_no_every_scope(&self) {
        let mut marker = Marker::read(&self.store);
        marker.no_every_scope = { self.local.program.as_deref() }.and_then(program_now);
        // Without it the program is asked once more.
        let _ = marker.write(&self.store);
    }

    /// Another sign-in with every scope for the one that lacks some. None where there is nothing to
    /// ask for, and where it cannot be had: the app keeps what it has. A failure that may pass is
    /// tried a few times, and again when the app asks again.
    async fn pair_for_every_scope(
        &mut self,
        origin: &str,
        environment_id: &str,
    ) -> Option<Session> {
        let session = self.lacks.as_ref()?.session.clone();
        let marker = Marker::read(&self.store);
        // One that another running copy of the app has made is on its way there.
        let made = { marker.made.iter() }.any(Made::runs);
        let not_now = made || self.widened || marker.less == Some(true);
        if not_now || self.cannot_give_every_scope() {
            self.have_asked();
            return None;
        }
        let paired = self.pair(origin, environment_id, Scopes::Every, Some(&session));
        match paired.await {
            Ok(paired) => {
                // Once while the app runs, so that nothing can make one after the other.
                self.widened = true;
                self.have_asked();
                if paired.extent.is_some_and(|extent| extent != Extent::Every) {
                    // The server does not know them. What was made is ended at the next start.
                    self.note_no_every_scope();
                    return None;
                }
                return Some(paired.session);
            }
            Err(NotPaired::UnknownFlag) => {
                self.note_no_every_scope();
                self.have_asked();
            }
            Err(NotPaired::Failed(_) | NotPaired::TimedOut) => {
                let Some(lacks) = &mut self.lacks else {
                    return None;
                };
                lacks.failed += 1;
                match restart_after(lacks.failed, self.local.first_delay) {
                    Some(delay) => self.pause = delay,
                    None => self.have_asked(),
                }
            }
        }
        None
    }

    fn have_asked(&mut self) {
        self.lacks = None;
        self.widens.send_replace(None);
    }

    /// Has the server make a pairing link and exchanges it. The link is never written anywhere. The
    /// session is written down by its id, and so is the one whose place it is to take.
    async fn pair(
        &self,
        origin: &str,
        environment_id: &str,
        scopes: Scopes,
        replaces: Option<&str>,
    ) -> Result<Paired, NotPaired> {
        let said = |what: &str| NotPaired::Failed(vec![what.to_owned()]);
        let Some(program) = &self.local.program else {
            return Err(said(
                "The program of talia's server was not found beside the app.",
            ));
        };
        let mut command = self.local.command(program);
        command
            .args(["pair", "--base-dir"])
            .arg(&self.local.base_dir);
        // Which they are is the server's to say: a list here would leave out a newer one's.
        if scopes == Scopes::Every {
            command.arg(EVERY_SCOPE);
        }
        command.kill_on_drop(true);
        let printed = tokio::time::timeout(PAIR_PATIENCE, command.output()).await;
        let printed = printed
            .map_err(|_| NotPaired::TimedOut)?
            .map_err(|error| said(&format!("`talia pair` could not be run: {error}")))?;
        let out = String::from_utf8_lossy(&printed.stdout);
        let Some(link) = pairing_url(&out) else {
            let why = String::from_utf8_lossy(&printed.stderr);
            if scopes == Scopes::Every && why.contains(UNKNOWN_FLAG) {
                return Err(NotPaired::UnknownFlag);
            }
            return Err(NotPaired::Failed(shown_lines(why.lines())));
        };
        let code = Pairing::parse(link)
            .map_err(|error| said(&error.to_string()))?
            .code;
        // The code goes to the server's own address, and only where that is this computer's.
        if !this_computer(origin).await {
            return Err(said("The server's address is not one of this computer."));
        }
        let pairing = Pairing {
            origin: origin.to_owned(),
            code,
        };
        let session = http::pair(&pairing)
            .await
            .map_err(|error| said(&error.to_string()))?;
        if session.environment_id != environment_id {
            return Err(said("Another server answered."));
        }
        // Without an answer it is used all the same: it is the only one that has its token.
        let own = http::own_session(&session).await.ok();
        self.change_marker(|marker| {
            if let Some(replaces) = replaces {
                marker.is_replaced(replaces);
            }
            if let Some((made, _)) = &own {
                marker.made.push(Made::here(made));
            }
        });
        Ok(Paired {
            session,
            extent: own.map(|(_, scopes)| extent(&scopes)),
        })
    }

    fn log(&self) -> PathBuf {
        self.local.base_dir.join("userdata/logs/talia.log")
    }

    /// What the last start said of its failure.
    fn lines(&self) -> Vec<String> {
        let log = std::fs::read(self.log()).unwrap_or_default();
        let from = usize::try_from(self.log_from).unwrap_or(0);
        // A log that was rotated is shorter than it was.
        let new = log.get(from..).unwrap_or(&log);
        let errors = log_errors(&String::from_utf8_lossy(new));
        if !errors.is_empty() {
            return errors;
        }
        let output = std::fs::read(self.store.folder().join(OUTPUT)).unwrap_or_default();
        shown_lines(String::from_utf8_lossy(&output).lines())
    }

    /// The process of the server that ends with the app.
    fn ours(&self) -> Option<u32> {
        // Only one that answered at the last look: the number of one that is gone may be another
        // process's by now.
        self.child.as_ref().and_then(Child::id).or_else(|| {
            let record = self.up.as_ref()?;
            let marker = Marker::read(&self.store);
            self.owns(&marker, record).then_some(record.pid)
        })
    }

    /// See [`Supervisor::publish`].
    async fn publish(&mut self, port: Option<u16>) -> io::Result<()> {
        let mut marker = Marker::read(&self.store);
        marker.serve_port = port;
        marker.write(&self.store)?;
        if self.ours().is_some() {
            self.end().await;
            self.up = None;
            self.begin_again();
            self.say(Status::Starting);
        }
        Ok(())
    }

    /// Ends the server that is this app's, and no other, and waits until it is gone.
    async fn end(&mut self) {
        let ours = self.ours();
        if let Some(pid) = ours {
            signal("-TERM", pid);
        }
        if let Some(mut child) = self.child.take() {
            let ended = tokio::time::timeout(END_PATIENCE, child.wait()).await;
            if ended.is_err() {
                let _ = child.kill().await;
            }
        } else if let Some(pid) = ours {
            // Left by an app before this one, so its end is not told to this process.
            let gone = async {
                while alive(pid) {
                    tokio::time::sleep(LOOK / 4).await;
                }
            };
            if tokio::time::timeout(END_PATIENCE, gone).await.is_err() {
                signal("-KILL", pid);
            }
        }
    }
}

fn free(port: u16) -> bool {
    std::net::TcpListener::bind(("127.0.0.1", port)).is_ok()
}

/// Whether an address can be listened on here, which no other computer's can.
async fn this_computer(origin: &str) -> bool {
    if loopback(origin) {
        return true;
    }
    let Some(address) = origin.split_once("://").map(|(_, rest)| rest) else {
        return false;
    };
    let Ok(found) = tokio::net::lookup_host(address).await else {
        return false;
    };
    let mut found = found.peekable();
    found.peek().is_some() && found.all(|one| std::net::TcpListener::bind((one.ip(), 0)).is_ok())
}

/// Whether the variable is a server's own, which one the app starts does not get.
/// But for the switch of the agents' scopes: what turned them off holds here too. And for the
/// account service of Talia Connect: the app signs in at the one that these name, and the server
/// takes a link with no other.
fn for_a_server(name: &OsStr) -> bool {
    name.to_str().is_some_and(|name| {
        let holds = name == "TALIA_AGENT_SCOPES" || name.starts_with("TALIA_CONNECT_");
        name.starts_with("T3CODE_") || (name.starts_with("TALIA_") && !holds)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_gets_the_account_service_of_the_app_and_nothing_else_of_a_servers() {
        for (name, own) in [
            ("TALIA_CONNECT_URL", false),
            ("TALIA_CONNECT_PAGE_URL", false),
            ("TALIA_CONNECT_CLERK_KEY", false),
            ("TALIA_CONNECT_CLI_CLIENT_ID", false),
            ("TALIA_AGENT_SCOPES", false),
            ("PATH", false),
            ("TALIA_CONNECTED", true),
            ("TALIA_TEST_SESSION", true),
            ("TALIA_HOME", true),
            ("T3CODE_HOME", true),
        ] {
            assert_eq!(for_a_server(OsStr::new(name)), own, "{name}");
        }
    }

    /// A start waits for the folder itself, so a count of them says nothing of the time.
    #[tokio::test(start_paused = true)]
    async fn a_folder_that_stays_taken_is_told_after_three_minutes() {
        let home = tempfile::tempdir().unwrap();
        let local = Local {
            program: None,
            base_dir: home.path().join("base"),
            home: home.path().to_owned(),
            config_home: None,
            env: None,
            first_port: None,
            first_delay: Duration::from_millis(500),
        };
        let (tell, told) = std::sync::mpsc::channel();
        let mut watch = Watch::new(
            local,
            Store::new(home.path().join("store")),
            Box::new(move |status| tell.send(status).unwrap()),
            Arc::default(),
            watch::Sender::new(None),
        );
        // How often a failure was told after so many starts that ended with that, 12 seconds apart.
        let mut ends = async |code: i32, times: u32| {
            for _ in 0..times {
                tokio::time::advance(Duration::from_secs(12)).await;
                let mut sh = Command::new("sh");
                let mut child = sh.args(["-c", &format!("exit {code}")]).spawn().unwrap();
                child.wait().await.unwrap();
                watch.child = Some(child);
                assert!(watch.ended().await);
            }
            told.try_iter()
                .filter(|status| matches!(status, Status::Failed { .. }))
                .count()
        };
        assert_eq!(ends(TAKEN, 15).await, 0);
        // One that ended for another reason had the folder: the time begins anew with the next.
        assert_eq!(ends(1, 1).await, 0);
        assert_eq!(ends(TAKEN, 15).await, 0);
        assert_eq!(ends(TAKEN, 1).await, 1);
        assert_eq!(ends(TAKEN, 30).await, 0, "once");
    }
}
