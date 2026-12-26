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
use tokio::sync::mpsc;

use super::keep::private;
use super::{
    Marker, Record, log_errors, loopback, pairing_url, record, restart_after, service_installed,
    shown_lines,
};
use crate::http;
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
/// After this many starts in a row that found the folder taken, the app says so. It goes on.
const TAKEN_STARTS: u32 = 90;
const PAIR_PATIENCE: Duration = Duration::from_secs(30);
/// How long a server is given to end while the app quits, as upstream gives its own; then it is
/// killed.
const END_PATIENCE: Duration = Duration::from_secs(5);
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
    /// would tell a server.
    pub env: Option<Vec<(OsString, OsString)>>,
    /// The port asked for until one is kept. None: the server's own choice.
    pub first_port: Option<u16>,
    /// The wait before the second start of one that did not come up.
    pub first_delay: Duration,
}

impl Local {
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
    Ended(String),
    Stop,
}

/// Looks after the server on this computer until it is dropped. A server that it started ends
/// with it.
pub struct Supervisor {
    orders: mpsc::UnboundedSender<Order>,
    thread: Option<JoinHandle<()>>,
    ends_with_it: Arc<AtomicBool>,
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
        let watch = Watch {
            ends_with_it: ends_with_it.clone(),
            local,
            store,
            tell: Box::new(tell),
            told: None,
            child: None,
            looks: 0,
            failed: 0,
            log_from: 0,
            up: None,
            paired: None,
            pair_again: false,
            lacks: None,
            refused: false,
            taken: 0,
            stale: None,
            doubted: false,
            given_up: false,
            pause: Duration::ZERO,
        };
        let thread = std::thread::Builder::new()
            .name("local-server".to_owned())
            .spawn(move || run(watch, received))?;
        Ok(Self {
            orders,
            thread: Some(thread),
            ends_with_it,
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
    /// makes another beside it. Once for each version of the server.
    pub fn every_scope(&self, session_id: &str) {
        let _ = self.orders.send(Order::EveryScope(session_id.to_owned()));
    }

    /// The session that another took the place of ([`Marker::replaces`]) is over.
    pub fn ended(&self, session_id: &str) {
        let _ = self.orders.send(Order::Ended(session_id.to_owned()));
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
                    }
                }
                Some(Order::EveryScope(session)) => {
                    watch.lacks = Some(Lacks {
                        session,
                        begun: false,
                    });
                    watch.pause = Duration::ZERO;
                }
                Some(Order::Ended(session)) => {
                    let mut marker = Marker::read(&watch.store);
                    if marker.replaces.as_ref() == Some(&session) {
                        marker.replaces = None;
                        // Without it the next start asks to end it once more.
                        let _ = marker.write(&watch.store);
                    }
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
    /// It is written down that the server is asked. An order cut the asking off.
    begun: bool,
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
    /// Signing in failed; not tried again until asked or until the server is another.
    refused: bool,
    /// Starts in a row that found another server with the data folder.
    taken: u32,
    /// A record that may be left over from a server that is gone.
    stale: Option<Record>,
    /// One was doubted already: the next failure to sign in is said.
    doubted: bool,
    given_up: bool,
    pause: Duration,
}

impl Watch {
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
        self.taken = 0;
        self.stale = None;
        self.doubted = false;
        self.failed = 0;
        self.looks = 0;
        self.pause = Duration::ZERO;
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
        // The other one may still be ending: the folder is tried again, soon and then slower.
        if status.code() == Some(TAKEN) {
            self.taken = self.taken.saturating_add(1);
            // What was doubted is the server that has the folder after all.
            self.stale = None;
            self.pause = (LOOK * (1 << self.taken.min(4))).min(WATCH);
            if self.taken == TAKEN_STARTS {
                self.failure(
                    "Another talia server has this computer's data folder but does not answer."
                        .to_owned(),
                );
            }
            return true;
        }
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
        let port = Marker::read(&self.store).port.filter(|port| free(*port));
        let port = port.or(self.local.first_port);
        self.store.make_folder()?;
        let output = self.store.folder().join(OUTPUT);
        let _ = std::fs::remove_file(&output);
        let output = private(&output)?;
        self.log_from = std::fs::metadata(self.log()).map_or(0, |log| log.len());
        let mut command = self.command(program);
        // As a service it prints no pairing link, so its output can be kept.
        command.args(["serve", "--service", "--base-dir"]);
        command.arg(&self.local.base_dir);
        if let Some(port) = port {
            command.arg("--port").arg(port.to_string());
        }
        command.stdout(output.try_clone()?).stderr(output);
        command.spawn()
    }

    fn command(&self, program: &Path) -> Command {
        let mut command = Command::new(program);
        if let Some(env) = &self.local.env {
            command.env_clear().envs(env.iter().cloned());
        } else {
            for (name, _) in std::env::vars_os().filter(|(name, _)| for_a_server(name)) {
                command.env_remove(name);
            }
        }
        command.current_dir(&self.local.home).stdin(Stdio::null());
        command
    }

    async fn present(&mut self, record: Record, environment: Environment) {
        self.failed = 0;
        self.looks = 0;
        self.taken = 0;
        self.given_up = false;
        self.pause = WATCH;
        let id = environment.environment_id;
        let version = environment.server_version.unwrap_or_default();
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
        let unsaved = match machines.find(|machine| machine.environment_id == id) {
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
            if let Some(session) = self.pair_for_every_scope(&origin, &id, version).await {
                self.say(Status::Ready {
                    origin,
                    environment_id: id,
                    session: Some(session),
                });
            }
            return;
        }
        match self.pair_new(&origin, &id, version).await {
            Ok(session) => {
                self.pair_again = false;
                self.lacks = None;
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
    /// (`AuthAdministrativeClientScopes`), or with the standard ones where that cannot be had: the
    /// program may be older.
    async fn pair_new(
        &self,
        origin: &str,
        environment_id: &str,
        version: String,
    ) -> Result<Session, Vec<String>> {
        if let Ok(session) = self.pair(origin, environment_id, Scopes::Every).await {
            return Ok(session);
        }
        let session = self.pair(origin, environment_id, Scopes::Standard).await?;
        let mut marker = Marker::read(&self.store);
        marker.asked_every_scope = Some(version);
        // Without it the server is asked once more.
        let _ = marker.write(&self.store);
        Ok(session)
    }

    /// Another sign-in with every scope for the one that lacks some. None where there is nothing to
    /// ask for, and where the server was asked before: the app keeps what it has.
    async fn pair_for_every_scope(
        &mut self,
        origin: &str,
        environment_id: &str,
        version: String,
    ) -> Option<Session> {
        let lacks = self.lacks.as_mut()?;
        if !lacks.begun {
            let mut marker = Marker::read(&self.store);
            let asked = marker.asked_every_scope.replace(version.clone());
            marker.replaces = Some(lacks.session.clone());
            // Before a session is made: one that nothing knows of would be left at each start.
            if asked == Some(version) || marker.write(&self.store).is_err() {
                self.lacks = None;
                return None;
            }
            lacks.begun = true;
        }
        let paired = self.pair(origin, environment_id, Scopes::Every).await;
        self.lacks = None;
        paired.ok()
    }

    /// Has the server make a pairing link and exchanges it. The link is never written anywhere.
    async fn pair(
        &self,
        origin: &str,
        environment_id: &str,
        scopes: Scopes,
    ) -> Result<Session, Vec<String>> {
        let said = |what: &str| vec![what.to_owned()];
        let Some(program) = &self.local.program else {
            return Err(said(
                "The program of talia's server was not found beside the app.",
            ));
        };
        let mut command = self.command(program);
        command
            .args(["pair", "--base-dir"])
            .arg(&self.local.base_dir);
        // Which they are is the server's to say: a list here would leave out a newer one's.
        if scopes == Scopes::Every {
            command.arg("--administrative");
        }
        command.kill_on_drop(true);
        let printed = tokio::time::timeout(PAIR_PATIENCE, command.output()).await;
        let printed = printed
            .map_err(|_| said("`talia pair` did not finish."))?
            .map_err(|error| said(&format!("`talia pair` could not be run: {error}")))?;
        let out = String::from_utf8_lossy(&printed.stdout);
        let Some(link) = pairing_url(&out) else {
            return Err(shown_lines(
                String::from_utf8_lossy(&printed.stderr).lines(),
            ));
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
        Ok(session)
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

/// There is no safe call for it in the standard library.
fn signal(signal: &str, pid: u32) -> bool {
    std::process::Command::new("kill")
        .arg(signal)
        .arg(pid.to_string())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn alive(pid: u32) -> bool {
    signal("-0", pid)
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
/// But for the switch of the agents' scopes: what turned them off holds here too.
fn for_a_server(name: &OsStr) -> bool {
    name.to_str().is_some_and(|name| {
        name.starts_with("T3CODE_") || (name.starts_with("TALIA_") && name != "TALIA_AGENT_SCOPES")
    })
}
