//! The vendors' own install scripts for the agents' programs
//! (`VendorCliInstallation.ts`, `vendorCliInstall.ts`). This is what runs a
//! script from the network, as the user who runs the server.
//!
//! A script gets no input, so that one that asks a question stops, and what it
//! writes is read and dropped: the state reaches every client and must not
//! carry the script's text. Cancelling ends everything the script started.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use talia_antigravity::spawner::Marked;
use talia_antigravity::{on_path, version};
use talia_claude_cli::executable::find_on_path;
use talia_claude_cli::transport::{Connection, ProcessControl};
use talia_claude_cli::{Command, Env, Spawner as _};
use talia_prims::{Clock, UuidSource, clock};
use tokio::io::{AsyncRead, AsyncReadExt as _};
use tokio::sync::broadcast::{self, error::RecvError};
use tokio_util::sync::CancellationToken;

use crate::Error;
use crate::state::{Cell, InstallState, Phase};

const SCRIPT_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const VERSION_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a script has to end after it was asked to.
const KILL_AFTER: Duration = Duration::from_secs(5);
const OUTPUT_BYTES: u64 = 4 * 1024;

/// An agent that has a script of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cli {
    Claude,
    Codex,
    Antigravity,
}

impl Cli {
    pub const ALL: [Self; 3] = [Self::Claude, Self::Codex, Self::Antigravity];

    #[must_use]
    pub fn driver(self) -> &'static str {
        match self {
            Self::Claude => "claudeAgent",
            Self::Codex => "codex",
            Self::Antigravity => "antigravity",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity",
        }
    }

    /// The program the script puts on the machine.
    #[must_use]
    pub fn binary(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Antigravity => "agy",
        }
    }

    /// The vendor's command, as the vendor documents it.
    fn command(self) -> &'static str {
        match self {
            Self::Claude => "curl -fsSL https://claude.ai/install.sh | bash",
            Self::Codex => {
                "curl -fsSL https://chatgpt.com/codex/install.sh | CODEX_NON_INTERACTIVE=1 sh"
            }
            Self::Antigravity => "curl -fsSL https://antigravity.google/cli/install.sh | bash",
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Claude => 0,
            Self::Codex => 1,
            Self::Antigravity => 2,
        }
    }
}

/// What makes a program on this machine usable.
#[derive(Debug, Clone)]
pub enum Check {
    /// It is on PATH and says its version.
    Answers,
    /// An `agy` on PATH, outside the server's own runtime in `managed`, that
    /// serves this server.
    ServingAgy { managed: PathBuf },
}

/// The program an installation left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub executable: PathBuf,
    pub version: Option<String>,
}

/// Another installer that takes over when the script brings nothing that works.
#[async_trait]
pub trait Fallback: Send + Sync {
    async fn start(&self) -> Result<InstallState, Error>;
    fn watch(&self) -> (InstallState, broadcast::Receiver<InstallState>);
    async fn cancel(&self, operation: &str) -> Result<(), Error>;
}

/// One installation that a user asked for.
pub struct Job {
    pub cli: Cli,
    /// What the script and the program get to see.
    pub env: Env,
    pub check: Check,
    pub fallback: Option<Arc<dyn Fallback>>,
}

struct Running {
    operation: String,
    env: Env,
    cancel: CancellationToken,
    done: CancellationToken,
}

struct Slot {
    cell: Cell,
    running: Mutex<Option<Running>>,
    /// Ends the watch of a fallback that the last operation left behind.
    follower: Mutex<CancellationToken>,
}

pub struct Vendors {
    slots: [Slot; 3],
    gate: tokio::sync::Mutex<()>,
    home: PathBuf,
    clock: Arc<dyn Clock>,
    uuids: Arc<dyn UuidSource>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn is_over(state: &InstallState) -> bool {
    matches!(
        state.phase,
        Phase::Succeeded | Phase::Failed | Phase::Cancelled
    )
}

/// The first `x.y.z`, with what follows it after a `-`.
fn version_in(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let digits = |from: usize| {
        let count = bytes[from..].iter().take_while(|it| it.is_ascii_digit());
        Some(from + count.count()).filter(|end| *end > from)
    };
    let dot = |at: usize| (bytes.get(at) == Some(&b'.')).then_some(at + 1);
    (0..bytes.len()).find_map(|start| {
        let mut end = digits(start)?;
        for _ in 0..2 {
            end = digits(dot(end)?)?;
        }
        if bytes.get(end) == Some(&b'-') {
            let rest = bytes[end + 1..]
                .iter()
                .take_while(|it| it.is_ascii_alphanumeric() || matches!(it, b'.' | b'-'));
            let count = rest.count();
            if count > 0 {
                end += 1 + count;
            }
        }
        Some(text[start..end].to_owned())
    })
}

async fn read_some(from: impl AsyncRead + Unpin) -> String {
    let mut out = Vec::new();
    let mut from = from.take(OUTPUT_BYTES);
    let _ = from.read_to_end(&mut out).await;
    // The rest is read and dropped, so that the program is not held up.
    let _ = tokio::io::copy(&mut from.into_inner(), &mut tokio::io::sink()).await;
    String::from_utf8_lossy(&out).into_owned()
}

struct Said {
    printed: String,
    errors: String,
}

/// Runs the programs of one [`Vendors`].
struct Runner<'a> {
    env: &'a Env,
    home: &'a Path,
    clock: &'a dyn Clock,
    uuids: &'a Arc<dyn UuidSource>,
}

impl Runner<'_> {
    fn spawn(&self, program: &str, args: &[&str]) -> Option<Connection> {
        let command = Command {
            program: program.to_owned(),
            args: args.iter().map(|it| (*it).to_owned()).collect(),
            env: self.env.clone(),
            cwd: Some(self.home.to_owned()),
        };
        // Marked, so that what moved to a process group of its own ends too.
        match Marked(Arc::clone(self.uuids)).spawn(&command, None) {
            Ok(connection) => Some(connection),
            Err(error) => {
                tracing::warn!(%error, program, "could not start a program");
                None
            }
        }
    }

    /// What `program args` prints and what it says of errors, if it ends well
    /// in `time`.
    async fn says(&self, program: &Path, args: &[&str], time: Duration) -> Option<Said> {
        let connection = self.spawn(program.to_str()?, args)?;
        let Connection {
            stdin,
            stdout,
            control,
        } = connection;
        drop(stdin);
        // Ends a program that is still running when nobody waits for it.
        let _kills = Kills(Arc::clone(&control));
        let work = async {
            let (said, status) = tokio::join!(read_some(stdout), control.wait());
            let errors = control.stderr_tail().await;
            status.success().then_some(Said {
                printed: said,
                errors,
            })
        };
        clock::timeout(self.clock, time, work).await.flatten()
    }

    async fn find(&self, cli: Cli, check: &Check) -> Result<Found, Error> {
        let name = cli.name();
        let failed = |detail: String| Error::new("verify", detail);
        match check {
            Check::Answers => {
                let executable = find_on_path(cli.binary(), self.env).ok_or_else(|| {
                    failed(format!(
                        "The {name} installer finished, but T3 Code cannot find the CLI."
                    ))
                })?;
                let said = self
                    .says(&executable, &["--version"], VERSION_TIMEOUT)
                    .await;
                let said = said.ok_or_else(|| {
                    failed(format!("The {name} CLI was installed but does not start."))
                })?;
                Ok(Found {
                    version: version_in(&format!("{}{}", said.printed, said.errors)),
                    executable,
                })
            }
            Check::ServingAgy { managed } => self
                .serving_agy(managed)
                .await
                .ok_or_else(|| failed("No compatible Antigravity CLI is on PATH.".to_owned())),
        }
    }

    /// The first `agy` on PATH that serves this server.
    async fn serving_agy(&self, managed: &Path) -> Option<Found> {
        let managed = managed
            .canonicalize()
            .unwrap_or_else(|_| managed.to_owned());
        let path = self.env.get(std::ffi::OsStr::new("PATH"))?.clone();
        for folder in std::env::split_paths(&path) {
            let candidate = folder.join(Cli::Antigravity.binary());
            let Some(candidate) = candidate.to_str().and_then(|it| find_on_path(it, self.env))
            else {
                continue;
            };
            let real = candidate.canonicalize();
            if real.map_or(true, |real| real.starts_with(&managed)) {
                continue;
            }
            let Some(said) = self.says(&candidate, &["--version"], on_path::PROBE).await else {
                continue;
            };
            let Some(found) = on_path::cli_version(&said.printed) else {
                continue;
            };
            let serves = version::is_at_least(version::parse(found), version::OPEN_MODEL_ACCESS);
            if serves
                && self
                    .says(&candidate, &["acp", "--help"], on_path::PROBE)
                    .await
                    .is_some()
            {
                return Some(Found {
                    version: Some(found.to_owned()),
                    executable: candidate,
                });
            }
        }
        None
    }

    /// Runs the vendor's script to its end. One that is cancelled or takes too
    /// long is asked to stop, then made to, before this returns.
    async fn script(&self, cli: Cli, cancel: &CancellationToken) -> Result<(), Ended> {
        let name = cli.name();
        let failed = |detail: String| Ended::Failed(Error::new("install", detail));
        let connection = self
            .spawn("/bin/sh", &["-c", cli.command()])
            .ok_or_else(|| failed(format!("Could not run the {name} installer.")))?;
        let Connection {
            stdin,
            stdout,
            control,
        } = connection;
        drop(stdin);
        let _kills = Kills(Arc::clone(&control));
        let drained = tokio::spawn(async move {
            let mut stdout = stdout;
            let _ = tokio::io::copy(&mut stdout, &mut tokio::io::sink()).await;
        });
        let ended = tokio::select! {
            biased;
            () = cancel.cancelled() => Err(Ended::Cancelled),
            status = clock::timeout(self.clock, SCRIPT_TIMEOUT, control.wait()) => {
                status.ok_or_else(|| {
                    failed(format!("The {name} installer took too long and was stopped."))
                })
            }
        };
        let status = match ended {
            Ok(status) => status,
            Err(ended) => {
                control.terminate();
                let stopped = clock::timeout(self.clock, KILL_AFTER, control.wait()).await;
                if stopped.is_none() {
                    control.kill();
                    control.wait().await;
                }
                drained.abort();
                return Err(ended);
            }
        };
        drained.abort();
        match status.code {
            Some(0) => Ok(()),
            code => {
                let code = code.unwrap_or_else(|| 128 + status.signal.unwrap_or_default());
                Err(failed(format!(
                    "The {name} installer failed (exit code {code})."
                )))
            }
        }
    }
}

/// Kills a program and what it started when it goes out of sight.
struct Kills(Arc<dyn ProcessControl>);

impl Drop for Kills {
    fn drop(&mut self) {
        self.0.kill();
    }
}

/// What a fallback showed last; a change to any of it makes the result of the
/// operation that used it old news.
fn shown(state: &InstallState) -> impl PartialEq + use<> {
    (
        state.operation_id.clone(),
        state.phase,
        state.version.clone(),
        state.installed_version.clone(),
        state.can_remove,
    )
}

impl Vendors {
    #[must_use]
    pub fn new(home: PathBuf, clock: Arc<dyn Clock>, uuids: Arc<dyn UuidSource>) -> Arc<Self> {
        Arc::new(Self {
            slots: Cli::ALL.map(|cli| Slot {
                cell: Cell::new(InstallState::idle(cli.driver())),
                running: Mutex::default(),
                follower: Mutex::default(),
            }),
            gate: tokio::sync::Mutex::new(()),
            home,
            clock,
            uuids,
        })
    }

    fn slot(&self, cli: Cli) -> &Slot {
        &self.slots[cli.index()]
    }

    #[must_use]
    pub fn state(&self, cli: Cli) -> InstallState {
        self.slot(cli).cell.get()
    }

    /// The state now and every one after it.
    #[must_use]
    pub fn watch(&self, cli: Cli) -> (InstallState, broadcast::Receiver<InstallState>) {
        self.slot(cli).cell.watch()
    }

    /// The `agy` on PATH that serves this server, if there is one.
    pub async fn serving_agy(&self, env: &Env, managed: &Path) -> Option<Found> {
        self.runner(env).serving_agy(managed).await
    }

    fn runner<'a>(&'a self, env: &'a Env) -> Runner<'a> {
        Runner {
            env,
            home: &self.home,
            clock: &*self.clock,
            uuids: &self.uuids,
        }
    }

    /// Starts an installation, or says how the running one stands.
    ///
    /// # Errors
    /// When another environment's installation of the same program runs.
    pub async fn start(self: &Arc<Self>, job: Job) -> Result<InstallState, Error> {
        let cli = job.cli;
        let name = cli.name();
        let _gate = self.gate.lock().await;
        let slot = self.slot(cli);
        let current = slot.cell.get();
        if let Some(active) = locked(&slot.running).as_ref()
            && !is_over(&current)
        {
            // Each environment is checked on its own PATH.
            if active.env != job.env {
                return Err(Error::new(
                    "install",
                    format!(
                        "Another {name} install is running on this computer. Try again when it finishes."
                    ),
                ));
            }
            return Ok(current);
        }
        let operation = self.uuids.v4();
        let cancel = CancellationToken::new();
        let done = CancellationToken::new();
        locked(&slot.follower).cancel();
        let mut next = InstallState::idle(cli.driver());
        next.operation_id = Some(operation.clone());
        next.phase = Phase::Verifying;
        next.message = Some(format!("Checking for {name}."));
        let started = slot.cell.update_and_get(|state| *state = next);
        *locked(&slot.running) = Some(Running {
            operation: operation.clone(),
            env: job.env.clone(),
            cancel: cancel.clone(),
            done: done.clone(),
        });
        let vendors = Arc::clone(self);
        tokio::spawn(async move {
            let _done = done.drop_guard();
            vendors.operate(job, operation, cancel).await;
        });
        Ok(started)
    }

    fn update(&self, cli: Cli, operation: &str, change: impl FnOnce(&mut InstallState)) {
        self.slot(cli).cell.update(|state| {
            if state.operation_id.as_deref() == Some(operation) {
                change(state);
            }
        });
    }

    /// The whole of one operation, and its bookkeeping.
    async fn operate(self: &Arc<Self>, job: Job, operation: String, cancel: CancellationToken) {
        let cli = job.cli;
        let mut mirrored = None;
        let ended = self.run(&job, &operation, &cancel, &mut mirrored).await;
        // What the result covers of the fallback, read before the result is told.
        let seen = job
            .fallback
            .as_ref()
            .map(|fallback| mirrored.unwrap_or_else(|| fallback.watch().0));
        match ended {
            Ok(Some(found)) => self.update(cli, &operation, |state| {
                state.phase = Phase::Succeeded;
                state.source = Some(Some("local"));
                state.executable_path = Some(Some(found.executable.display().to_string()));
                state.installed_version.clone_from(&found.version);
                state.version = found.version;
                state.message = None;
            }),
            // The fallback's own last state is already mirrored.
            Ok(None) => {}
            Err(Ended::Cancelled) => self.update(cli, &operation, |state| {
                state.phase = Phase::Cancelled;
                state.message = Some("Installation cancelled.".to_owned());
            }),
            Err(Ended::Failed(error)) => self.update(cli, &operation, |state| {
                state.phase = Phase::Failed;
                state.message = Some(error.detail);
            }),
        }
        let slot = self.slot(cli);
        if let (Some(fallback), Some(seen)) = (&job.fallback, seen) {
            self.follow(cli, operation.clone(), Arc::clone(fallback), &seen);
        }
        let mut running = locked(&slot.running);
        if running.as_ref().is_some_and(|it| it.operation == operation) {
            *running = None;
        }
    }

    /// Shows the script's success, or what the fallback makes of it.
    async fn run(
        &self,
        job: &Job,
        operation: &str,
        cancel: &CancellationToken,
        mirrored: &mut Option<InstallState>,
    ) -> Result<Option<Found>, Ended> {
        let cli = job.cli;
        let name = cli.name();
        let runner = self.runner(&job.env);
        let find = || unless_cancelled(cancel, runner.find(cli, &job.check));
        // A program that works is never installed over.
        if let Ok(found) = find().await? {
            return Ok(Some(found));
        }
        self.update(cli, operation, |state| {
            state.phase = Phase::Downloading;
            state.message = Some(format!("Running the {name} installer."));
        });
        let failure = match runner.script(cli, cancel).await {
            Ok(()) => {
                self.update(cli, operation, |state| {
                    state.phase = Phase::Verifying;
                    state.message = Some(format!("Checking the new {name} CLI."));
                });
                match find().await? {
                    Ok(found) => return Ok(Some(found)),
                    Err(error) => error,
                }
            }
            Err(Ended::Cancelled) => return Err(Ended::Cancelled),
            Err(Ended::Failed(error)) => error,
        };
        let Some(fallback) = &job.fallback else {
            return Err(Ended::Failed(failure));
        };
        tracing::info!(
            cli = cli.driver(),
            %failure,
            "the vendor's installer brought nothing usable; using the fallback"
        );
        self.mirror(cli, operation, &**fallback, cancel, mirrored)
            .await?;
        Ok(None)
    }

    /// Runs the fallback and tells its states as this operation's.
    async fn mirror(
        &self,
        cli: Cli,
        operation: &str,
        fallback: &dyn Fallback,
        cancel: &CancellationToken,
        mirrored: &mut Option<InstallState>,
    ) -> Result<(), Ended> {
        let show = |theirs: &InstallState, mirrored: &mut Option<InstallState>| {
            *mirrored = Some(theirs.clone());
            self.update(cli, operation, |state| {
                state.phase = theirs.phase;
                state.downloaded_bytes = theirs.downloaded_bytes;
                state.total_bytes = theirs.total_bytes;
                state.version.clone_from(&theirs.version);
                state
                    .installed_version
                    .clone_from(&theirs.installed_version);
                state.executable_path = Some(theirs.executable_path.clone().flatten());
                state.source = Some(theirs.source.flatten());
                state.can_remove = theirs.can_remove;
                state.message.clone_from(&theirs.message);
            });
        };
        // Watched from before the start, so that no state of its is missed.
        let (_, mut changes) = fallback.watch();
        // Not cancelled half way: the id that a cancel needs comes with the answer.
        let started = fallback
            .start()
            .await
            .map_err(|error| Ended::Failed(Error::new("install", error.detail)))?;
        show(&started, mirrored);
        let Some(theirs) = started.operation_id.clone() else {
            return Ok(());
        };
        let mut last = started;
        while !is_over(&last) {
            let changed = tokio::select! {
                biased;
                () = cancel.cancelled() => {
                    let _ = fallback.cancel(&theirs).await;
                    return Err(Ended::Cancelled);
                }
                changed = changes.recv() => changed,
            };
            let next = match changed {
                Ok(next) => next,
                Err(RecvError::Lagged(_)) => fallback.watch().0,
                Err(RecvError::Closed) => break,
            };
            if next.operation_id.as_deref() == Some(&theirs) {
                show(&next, mirrored);
                last = next;
            }
        }
        Ok(())
    }

    /// Once the fallback's state changes, after a removal for one, the result
    /// shown here is old: going idle shows the fallback's own state again.
    fn follow(
        self: &Arc<Self>,
        cli: Cli,
        operation: String,
        fallback: Arc<dyn Fallback>,
        seen: &InstallState,
    ) {
        let stop = CancellationToken::new();
        *locked(&self.slot(cli).follower) = stop.clone();
        let seen = shown(seen);
        let vendors = Arc::clone(self);
        let (current, mut changes) = fallback.watch();
        tokio::spawn(async move {
            let mut next = current;
            while shown(&next) == seen {
                let changed = tokio::select! {
                    () = stop.cancelled() => return,
                    changed = changes.recv() => changed,
                };
                next = match changed {
                    Ok(next) => next,
                    Err(RecvError::Lagged(_)) => fallback.watch().0,
                    Err(RecvError::Closed) => return,
                };
            }
            vendors.update(cli, &operation, |state| {
                *state = InstallState::idle(cli.driver());
            });
        });
    }

    /// Stops the operation `operation` and says how things stand after it.
    ///
    /// # Errors
    /// When that is not this program's current operation.
    pub async fn cancel(&self, cli: Cli, operation: &str) -> Result<InstallState, Error> {
        let slot = self.slot(cli);
        let waits = locked(&slot.running)
            .as_ref()
            .filter(|it| it.operation == operation)
            .map(|it| {
                it.cancel.cancel();
                it.done.clone()
            });
        match waits {
            Some(done) => done.cancelled().await,
            None if slot.cell.get().operation_id.as_deref() == Some(operation) => {}
            None => {
                return Err(Error::new(
                    "cancel",
                    "This installation is no longer current. Refresh its status before cancelling.",
                ));
            }
        }
        Ok(slot.cell.get())
    }

    /// Ends what still runs, as the server stops.
    pub async fn close(&self) {
        for slot in &self.slots {
            locked(&slot.follower).cancel();
            let waits = locked(&slot.running).as_ref().map(|it| {
                it.cancel.cancel();
                it.done.clone()
            });
            if let Some(done) = waits {
                done.cancelled().await;
            }
        }
    }
}

/// `work`, unless the operation is cancelled first.
async fn unless_cancelled<T>(
    cancel: &CancellationToken,
    work: impl Future<Output = T>,
) -> Result<T, Ended> {
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(Ended::Cancelled),
        done = work => Ok(done),
    }
}

/// Why an operation ended without a program.
enum Ended {
    Cancelled,
    Failed(Error),
}

#[cfg(test)]
mod tests {
    use super::version_in;

    #[test]
    fn a_version_is_read_out_of_what_a_program_says() {
        assert_eq!(
            version_in("2.1.300 (Claude Code)").as_deref(),
            Some("2.1.300")
        );
        assert_eq!(
            version_in("codex-cli 0.160.0-alpha.1\n").as_deref(),
            Some("0.160.0-alpha.1")
        );
        assert_eq!(version_in("v1.2 then 3.4.5-").as_deref(), Some("3.4.5"));
        assert_eq!(version_in("none 1.2"), None);
    }
}
