//! The thread that has a server on this computer: it uses the one that runs, or starts one, signs
//! the app in to it, and starts it again when it ends.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::thread::JoinHandle;
use std::time::Duration;

use tokio::process::{Child, Command};
use tokio::sync::mpsc;

use super::keep::private;
use super::{
    Marker, Record, log_errors, pairing_url, record, restart_after, service_installed, shown_lines,
};
use crate::http;
use crate::pairing::Pairing;
use crate::store::{Session, Store};
use crate::wire::Environment;

/// Between two looks for a server that is awaited, and for one that is there.
const LOOK: Duration = Duration::from_millis(200);
const WATCH: Duration = Duration::from_secs(2);
/// Upstream waits three minutes for its server to answer.
const READY_LOOKS: u32 = 3 * 60 * 5;
/// How long a service is awaited before the app says that it does not run.
const SERVICE_LOOKS: u32 = 10 * 5;
/// The server's exit when another has its data folder.
const TAKEN: i32 = 78;
const PAIR_PATIENCE: Duration = Duration::from_secs(30);
/// How long a server is given to end while the app quits.
const END_PATIENCE: Duration = Duration::from_secs(1);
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

/// What there is to say of the server on this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Looking for one, or waiting for the one just started.
    Starting,
    Ready {
        origin: String,
        environment_id: String,
        /// The sign-in that was just made, when the app had none for it.
        session: Option<Session>,
    },
    /// Nothing more is tried until [`Supervisor::try_again`]; one that comes up is still used.
    Failed { reason: String, lines: Vec<String> },
}

#[derive(Clone, Copy)]
enum Order {
    TryAgain,
    Pair,
    Stop,
}

/// Looks after the server on this computer until it is dropped. A server that it started ends
/// with it.
pub struct Supervisor {
    orders: mpsc::UnboundedSender<Order>,
    thread: Option<JoinHandle<()>>,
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
        let watch = Watch {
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
            refused: false,
            taken: false,
            given_up: false,
            pause: Duration::ZERO,
        };
        let thread = std::thread::Builder::new()
            .name("local-server".to_owned())
            .spawn(move || run(watch, received))?;
        Ok(Self {
            orders,
            thread: Some(thread),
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
                () = watch.step() => continue,
            };
            match order {
                Some(Order::TryAgain) => watch.begin_again(),
                Some(Order::Pair) => {
                    watch.begin_again();
                    watch.pair_again = true;
                }
                Some(Order::Stop) | None => return watch.end().await,
            }
        }
    });
    // A name lookup under way would be waited for.
    runtime.shutdown_background();
}

struct Watch {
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
    /// Signing in failed; not tried again until asked or until the server is another.
    refused: bool,
    /// Another server has the data folder.
    taken: bool,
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
        self.taken = false;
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
            self.taken = true;
            return false;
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
            self.looks += 1;
            if self.looks >= READY_LOOKS {
                // Dropped with `kill_on_drop` unset: it has to be told.
                if let Some(mut child) = self.child.take() {
                    let _ = child.start_kill();
                }
                self.looks = 0;
                self.start_failed("talia's server did not answer within three minutes.".to_owned());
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
        if self.taken {
            self.looks += 1;
            if self.looks >= READY_LOOKS {
                self.given_up = true;
                self.failure(
                    "Another talia server has this computer's data folder but does not answer."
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
        self.say(Status::Starting);
        match self.start_server(&program) {
            Ok(child) => {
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
        self.taken = false;
        self.given_up = false;
        self.pause = WATCH;
        let id = environment.environment_id;
        if self.up.as_ref() != Some(&record) {
            self.refused = false;
            self.remember(&record, &id);
            self.up = Some(record.clone());
        }
        if self.refused {
            return;
        }
        let origin = record.origin;
        let signed_in = (id.clone(), origin.clone());
        let unsaved = { self.store.machines().into_iter() }
            .find(|machine| machine.environment_id == id)
            // The port changed. An address of another kind was paired with by hand.
            .is_none_or(|machine| machine.origin != origin && loopback(&machine.origin));
        if !self.pair_again && (!unsaved || self.paired.as_ref() == Some(&signed_in)) {
            self.say(Status::Ready {
                origin,
                environment_id: id,
                session: None,
            });
            return;
        }
        match self.pair(&origin, &id).await {
            Ok(session) => {
                self.pair_again = false;
                self.paired = Some(signed_in);
                self.say(Status::Ready {
                    origin,
                    environment_id: id,
                    session: Some(session),
                });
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
            && marker.started_at.as_ref() == Some(&record.started_at)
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

    /// Has the server make a pairing link and exchanges it. The link is never written anywhere.
    async fn pair(&self, origin: &str, environment_id: &str) -> Result<Session, Vec<String>> {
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
        // Over loopback, whatever address the link is for.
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

    /// Ends the server that is this app's, and no other.
    async fn end(&mut self) {
        // Only one that answered at the last look: the number of one that is gone may be another
        // process's by now.
        let ours = self.child.as_ref().and_then(Child::id).or_else(|| {
            let record = self.up.as_ref()?;
            let marker = Marker::read(&self.store);
            self.owns(&marker, record).then_some(record.pid)
        });
        if let Some(pid) = ours {
            signal("-TERM", pid);
        }
        if let Some(mut child) = self.child.take() {
            let _ = tokio::time::timeout(END_PATIENCE, child.wait()).await;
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

fn loopback(origin: &str) -> bool {
    ["http://127.0.0.1:", "http://localhost:", "http://[::1]:"]
        .iter()
        .any(|start| origin.starts_with(start))
}

fn for_a_server(name: &OsStr) -> bool {
    name.to_str()
        .is_some_and(|name| name.starts_with("T3CODE_") || name.starts_with("TALIA_"))
}
