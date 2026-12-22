//! The Codex that the server has for ChatGPT accounts whose login it keeps
//! (`CodexInstallation.ts`): one that the user installed, or a release that the
//! server downloads into `<base>/tools/codex`. The order of the steps is here;
//! what is fetched is in [`crate::download`], what is run in [`crate::run`] and
//! what is moved or removed in [`crate::tree`].

pub mod layout;
mod local;
pub mod release;

use std::collections::HashMap;
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde::Serialize;
use sha2::{Digest as _, Sha256};
use talia_antigravity::managed::{ARCH, PLATFORM};
use talia_claude_cli::{Command, Env};
use talia_codex::managed::{Program, Programs, is_supported_version};
use talia_prims::{Clock, UuidSource, clock, js};
use tokio_util::sync::CancellationToken;

use self::release::{Asset, Source, is_version};
use crate::Error;
use crate::download::{Failed, Http};
use crate::run::{self, Unrun};
use crate::state::{Cell, InstallState, Phase};
use crate::tree::{self, Scratch};

const STAGING_STALE: Duration = Duration::from_secs(24 * 60 * 60);
const UPDATE_CHECK_INTERVAL: Duration = Duration::from_secs(60 * 60);
const UPDATE_CHECK_TIMEOUT: Duration = Duration::from_secs(20);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(45 * 60);
const VALIDATION_TIMEOUT: Duration = Duration::from_secs(90);
/// A release found after the pin has no size; current packages are about 160 MB.
const MAX_ARCHIVE_BYTES: u64 = 1024 * 1024 * 1024;
/// What npm says of the newest release, and the list of checksums.
const DOCUMENT_BYTES: usize = 1024 * 1024;
const MAX_ENTRIES: usize = 10_000;

const INSTALL: &str =
    "Could not install Codex. Check disk space and directory access, then try again.";
const UNPACK: &str = "Could not unpack or start the downloaded Codex package.";
const INTERRUPTED: &str =
    "The Codex download was interrupted. Check your internet connection, then retry installation.";
const WITHDRAWN: &str = "This Codex release was withdrawn. Check for updates and try again.";
const BROKEN: &str = "The managed Codex runtime is incomplete. Remove it and reinstall.";
const REVERIFY: &str = "The installed Codex runtime could not start. Remove it and reinstall.";
const IN_USE: &str = "Stop Codex sessions and sign-in flows before removing its managed runtime.";
const PROTECTED: &str = "A provider instance uses a custom path inside managed Codex. Clear that path before removing it.";
const NOT_REMOVED: &str =
    "Could not remove the managed Codex runtime. Check for open processes and try again.";
const UNFINISHED: &str =
    "Could not finish the Codex installation. Check disk space and directory access.";

/// What a [`Codex`] works with.
pub struct Setup {
    /// `<base>/tools/codex`.
    pub managed: PathBuf,
    pub source: Source,
    /// The server's environment: where a Codex of the user's own is looked
    /// for, and what programs get.
    pub env: Env,
    pub clock: Arc<dyn Clock>,
    pub uuids: Arc<dyn UuidSource>,
    /// Whether newer releases are looked for when nobody asks to install.
    pub update_checks: Box<dyn Fn() -> bool + Send + Sync>,
}

/// `<base>/tools/codex`
#[must_use]
pub fn directory(base: &Path) -> PathBuf {
    base.join("tools/codex")
}

struct Running {
    operation: String,
    cancel: CancellationToken,
    done: CancellationToken,
}

#[derive(Default)]
struct Known {
    /// The release after the pin that was found last.
    upstream: Option<Asset>,
    checked: Option<Duration>,
}

/// The releases and programs that somebody runs from, and how many do.
#[derive(Default)]
struct Leases(Mutex<HashMap<PathBuf, usize>>);

/// Keeps what it leases from being removed until it is dropped.
struct Lease {
    leases: Arc<Leases>,
    key: PathBuf,
}

impl Leases {
    fn take(self: &Arc<Self>, key: PathBuf) -> Lease {
        *locked(&self.0).entry(key.clone()).or_insert(0) += 1;
        Lease {
            leases: Arc::clone(self),
            key,
        }
    }

    fn holds(&self, key: &Path) -> bool {
        locked(&self.0).contains_key(key)
    }

    fn any(&self) -> bool {
        !locked(&self.0).is_empty()
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut leases = locked(&self.leases.0);
        match leases.get_mut(&self.key) {
            Some(held) if *held > 1 => *held -= 1,
            _ => {
                leases.remove(&self.key);
            }
        }
    }
}

/// The Codex that runs now.
struct Executable {
    program: PathBuf,
    version: String,
    /// The folder of the release, for one of the server's own.
    release: Option<PathBuf>,
}

pub struct Codex {
    setup: Setup,
    http: Option<Http>,
    local: local::Finder,
    cell: Cell,
    /// Held while the runtime is chosen, started on or removed.
    gate: tokio::sync::Mutex<()>,
    running: Mutex<Option<Running>>,
    leases: Arc<Leases>,
    known: Mutex<Known>,
    checking: tokio::sync::Mutex<()>,
    /// Set once what is on the disk has been read.
    loaded: tokio::sync::OnceCell<()>,
}

/// How the work of an operation ended, when it did not end well.
enum Ended {
    Cancelled,
    Failed(Error),
}

impl From<Error> for Ended {
    fn from(error: Error) -> Self {
        Self::Failed(error)
    }
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A failure of the file system, with what the user is told of it.
fn disk(operation: &'static str, detail: &'static str) -> impl Fn(io::Error) -> Error {
    move |error| {
        tracing::warn!(%error, operation, "a Codex installation failed");
        Error::new(operation, detail)
    }
}

/// Upstream's `wrapFailure`: an error that has words keeps them.
fn wrap(operation: &'static str, detail: &'static str) -> impl Fn(Option<Error>) -> Error {
    move |error| error.unwrap_or_else(|| Error::new(operation, detail))
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| Error::new("install", UNFINISHED))?
}

/// `work`, unless the operation is cancelled first.
async fn unless_cancelled<T>(
    cancel: &CancellationToken,
    work: impl Future<Output = Result<T, Error>>,
) -> Result<T, Ended> {
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(Ended::Cancelled),
        done = work => Ok(done?),
    }
}

/// Writes a new file that only its owner may read.
fn write_new(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let text = talia_json::to_vec(value).map_err(io::Error::other)?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(&text)
}

fn sha256(path: &Path) -> io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut chunk = vec![0; 64 * 1024];
    loop {
        match io::Read::read(&mut file, &mut chunk) {
            Ok(0) => break,
            Ok(read) => hash.update(&chunk[..read]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(hash
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// What `tar` lists, refused when an entry is not a plain file or folder, or
/// would not stay where it is unpacked.
fn safe_entries(names: &str, kinds: &str) -> bool {
    let lines = |text: &str| -> Vec<String> {
        let text = js::trim(text);
        let lines = text.split('\n');
        let lines = lines.map(|line| line.strip_suffix('\r').unwrap_or(line));
        lines.map(str::to_owned).collect()
    };
    let (names, kinds) = (lines(names), lines(kinds));
    let plain = |line: &String| matches!(line.as_bytes().first(), Some(b'-' | b'd'));
    let stays = |name: &String| {
        let part = |it: &str| !matches!(it, "" | "." | "..") && !it.contains(':');
        !name.is_empty()
            && !name.contains('\\')
            && !name.starts_with('/')
            && name.strip_suffix('/').unwrap_or(name).split('/').all(part)
    };
    names.len() <= MAX_ENTRIES
        && names.len() == kinds.len()
        && kinds.iter().all(plain)
        && names.iter().all(stays)
}

/// `path.resolve`: absolute, without `.` and `..`.
fn resolved(path: &Path) -> PathBuf {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

impl Codex {
    #[must_use]
    pub fn new(setup: Setup) -> Arc<Self> {
        let http = Http::new(setup.source.is_local()).map(Http::giving_up_unbegun);
        let local = local::Finder::new(
            setup.env.clone(),
            setup.managed.clone(),
            Arc::clone(&setup.clock),
            Arc::clone(&setup.uuids),
        );
        let mut initial = InstallState::idle("codex");
        initial.executable_path = Some(None);
        let codex = Self {
            setup,
            http,
            local,
            cell: Cell::new(initial),
            gate: tokio::sync::Mutex::new(()),
            running: Mutex::default(),
            leases: Arc::default(),
            known: Mutex::default(),
            checking: tokio::sync::Mutex::new(()),
            loaded: tokio::sync::OnceCell::new(),
        };
        codex.cell.update(|state| codex.offer(state, None));
        Arc::new(codex)
    }

    #[must_use]
    pub fn state(&self) -> InstallState {
        self.cell.get()
    }

    /// The state now and every one after it.
    #[must_use]
    pub fn watch(&self) -> (InstallState, tokio::sync::broadcast::Receiver<InstallState>) {
        self.cell.watch()
    }

    /// The folder of the server's own releases.
    #[must_use]
    pub fn managed(&self) -> &Path {
        &self.setup.managed
    }

    /// Whether the user lets the server ask for updates on its own.
    #[must_use]
    pub fn checks_for_updates(&self) -> bool {
        (self.setup.update_checks)()
    }

    /// `offer`: what `start` would install next, which clients compare with the
    /// installed version.
    fn offer(&self, state: &mut InstallState, installed: Option<&str>) {
        let known = locked(&self.known);
        let pin = self.setup.source.pin();
        let release = release::select(installed, pin, known.upstream.as_ref());
        state.version = release
            .map(|it| it.version.clone())
            .or_else(|| installed.map(str::to_owned));
        state.total_bytes = release.and_then(|it| it.bytes);
    }

    /// `keptInstall`: the installed version, unless it has been withdrawn.
    fn kept_install(&self, installed: Option<&str>) -> Option<String> {
        let mut known = locked(&self.known);
        if known
            .upstream
            .as_ref()
            .is_some_and(|it| !is_supported_version(&it.version))
        {
            known.upstream = None;
        }
        installed
            .filter(|it| is_supported_version(it))
            .map(str::to_owned)
    }

    fn report(&self, phase: Phase, message: &str) {
        self.cell.update(|state| {
            state.phase = phase;
            state.message = Some(message.to_owned());
        });
    }

    /// The release that `active.json` names, whatever its rating.
    async fn current(&self) -> layout::Read<layout::Release> {
        let managed = self.setup.managed.clone();
        let read = tokio::task::spawn_blocking(move || layout::current(&managed));
        read.await.map_err(|_| None)?
    }

    /// `resolve`: the user's own Codex where one serves, or else the server's.
    async fn resolve(&self) -> Option<Executable> {
        if let Some(local) = self.local.find().await
            && is_supported_version(&local.version)
        {
            return Some(Executable {
                program: local.program,
                version: local.version,
                release: None,
            });
        }
        let release = self.current().await.ok()?;
        is_supported_version(&release.version).then_some(Executable {
            program: release.program,
            version: release.version,
            release: Some(release.directory),
        })
    }

    /// `reuseLocal`: says so where the user's own Codex serves.
    async fn reuse_local(&self) -> bool {
        let Some(local) = self.local.find().await else {
            return false;
        };
        if !is_supported_version(&local.version) {
            return false;
        }
        self.cell.update(|state| {
            state.phase = Phase::Succeeded;
            state.source = Some(Some("local"));
            state.operation_id = None;
            state.installed_version = Some(local.version.clone());
            state.executable_path = Some(Some(local.program.display().to_string()));
            state.downloaded_bytes = 0;
            state.total_bytes = None;
            state.message = None;
        });
        true
    }

    /// What is known of the disk when the server starts. An installed release
    /// that is older than the pin is updated at once. It is read once, and
    /// whatever changes the folder waits for that: upstream has read it before
    /// it serves.
    pub async fn load(self: &Arc<Self>) {
        self.loaded
            .get_or_init(|| async {
                if self.read_installed().await.is_err() {
                    self.report(Phase::Failed, BROKEN);
                }
                // One that installs prunes when it is done, and now could
                // delete what it is checking.
                if !self.state().is_running() {
                    self.prune().await;
                }
            })
            .await;
    }

    async fn read_installed(self: &Arc<Self>) -> Result<(), Option<Error>> {
        let (managed, uuids) = (self.setup.managed.clone(), Arc::clone(&self.setup.uuids));
        let now = self.setup.clock.now_millis();
        let can_remove = blocking(move || {
            // What a crash left of a removal of the whole folder.
            if let (Some(tools), Some(name)) = (managed.parent(), managed.file_name()) {
                let ours = format!(".remove-{}-", name.to_string_lossy());
                tree::remove_entries(tools, |name, _| name.contains(&ours), &*uuids);
            }
            if !managed.exists() {
                return Ok(false);
            }
            // Only what is far older than a download may take: a server that
            // shares the folder can be at work in it.
            tree::remove_entries(
                &managed,
                |name, path| {
                    [".install-", ".active-", ".remove-"]
                        .iter()
                        .any(|prefix| name.starts_with(prefix))
                        && tree::is_older(path, now, STAGING_STALE)
                },
                &*uuids,
            );
            // The empty folder stays. One that cannot be read can be removed.
            Ok(std::fs::read_dir(&managed).map_or(true, |mut it| it.next().is_some()))
        })
        .await?;
        self.cell.update(|state| state.can_remove = can_remove);
        if self.reuse_local().await || !self.setup.managed.join(layout::ACTIVE).exists() {
            return Ok(());
        }
        let installed = self.current().await?;
        let kept = self.kept_install(Some(&installed.version));
        self.cell.update(|state| {
            self.offer(state, kept.as_deref());
            state.installed_version = Some(installed.version.clone());
            state.executable_path = Some(Some(installed.program.display().to_string()));
            state.source = Some(Some("managed"));
        });
        // A supported older one still resolves, so a raised pin needs its own
        // update.
        let pin = self.setup.source.pin();
        if pin.is_some_and(|pin| release::compare(&installed.version, &pin.version).is_lt()) {
            let _ = self.begin().await;
        }
        Ok(())
    }

    /// Removes the releases that are not in use: each update lands in a folder
    /// of its own. Left for later while somebody chooses one.
    async fn prune(&self) {
        let Ok(_gate) = self.gate.try_lock() else {
            return;
        };
        let (managed, uuids) = (self.setup.managed.clone(), Arc::clone(&self.setup.uuids));
        let leases = Arc::clone(&self.leases);
        let _ = tokio::task::spawn_blocking(move || {
            let Ok(active) = layout::active(&managed) else {
                return;
            };
            tree::remove_entries(
                &managed,
                |name, path| name != active && is_version(name) && !leases.holds(path),
                &*uuids,
            );
        })
        .await;
    }

    /// Looks up OpenAI's newest release, at most hourly, and offers it when it
    /// is newer than the installed one. A lookup that runs covers others.
    pub async fn check_for_update(&self) {
        let Ok(_checking) = self.checking.try_lock() else {
            return;
        };
        let now = self.setup.clock.monotonic();
        let due = {
            let mut known = locked(&self.known);
            let due = known
                .checked
                .is_none_or(|at| now.saturating_sub(at) >= UPDATE_CHECK_INTERVAL);
            if due {
                // A failed lookup counts too, and keeps what was offered.
                known.checked = Some(now);
            }
            due
        };
        if due {
            let lookup = clock::timeout(&*self.setup.clock, UPDATE_CHECK_TIMEOUT, self.lookup());
            if let Some(Ok(found)) = lookup.await {
                locked(&self.known).upstream = found;
            }
        }
        let current = self.state();
        if current.is_running() {
            return;
        }
        let kept = self.kept_install(managed_version(&current));
        self.cell.update(|state| {
            // One may have started meanwhile; it says what it installs.
            if !state.is_running() {
                self.offer(state, kept.as_deref());
            }
        });
    }

    /// npm names the latest stable release; its GitHub release lists the
    /// checksums of the packages, so an update stays verified.
    async fn lookup(&self) -> Result<Option<Asset>, Failed> {
        let source = &self.setup.source;
        if source.pin().is_none() {
            return Ok(None);
        }
        let http = self
            .http
            .as_ref()
            .ok_or_else(|| Failed::Refused("without TLS roots".to_owned()))?;
        let latest = http.json(source.latest_url(), DOCUMENT_BYTES).await?;
        let version = latest["version"]
            .as_str()
            .filter(|it| is_version(it))
            .ok_or_else(|| Failed::Refused("without a version".to_owned()))?;
        if !is_supported_version(version) {
            return Ok(None);
        }
        let checksums = http
            .bytes(&source.checksums_url(version), DOCUMENT_BYTES)
            .await?;
        Ok(source.found(version, &String::from_utf8_lossy(&checksums)))
    }

    /// `acquire`: the Codex to run now. Its release stays while the answer
    /// lives.
    pub async fn lease(&self) -> Option<Program> {
        let _gate = self.gate.lock().await;
        let found = self.resolve().await?;
        let key = found.release.unwrap_or_else(|| found.program.clone());
        Some(Program {
            held: Arc::new(self.leases.take(key)),
            path: found.program,
            version: found.version,
        })
    }

    /// Starts installing the newest release, or checks the installed one when
    /// there is none newer.
    ///
    /// # Errors
    /// When there is nothing to install.
    pub async fn start(self: &Arc<Self>) -> Result<InstallState, Error> {
        // What is installed decides what to install.
        self.load().await;
        self.begin().await
    }

    /// `start`, once the disk has been read.
    async fn begin(self: &Arc<Self>) -> Result<InstallState, Error> {
        let _gate = self.gate.lock().await;
        let current = self.state();
        if current.is_running() {
            return Ok(current);
        }
        if self.reuse_local().await {
            return Ok(self.state());
        }
        let installed = self.kept_install(managed_version(&current));
        let release = {
            let known = locked(&self.known);
            let pin = self.setup.source.pin();
            release::select(installed.as_deref(), pin, known.upstream.as_ref()).cloned()
        };
        if release.is_none() && installed.is_none() {
            return Err(Error::new(
                "start",
                format!(
                    "OpenAI does not publish a Codex runtime for {PLATFORM}-{ARCH}. Use a supported remote environment or a custom executable."
                ),
            ));
        }
        let operation = self.setup.uuids.v4();
        let next = self.cell.update_and_get(|state| {
            state.operation_id = Some(operation.clone());
            state.phase = if release.is_some() {
                Phase::Downloading
            } else {
                Phase::Verifying
            };
            state.downloaded_bytes = 0;
            self.offer(state, installed.as_deref());
            state.message = Some(
                if release.is_some() {
                    "Downloading Codex."
                } else {
                    "Checking Codex."
                }
                .to_owned(),
            );
        });
        let (cancel, done) = (CancellationToken::new(), CancellationToken::new());
        *locked(&self.running) = Some(Running {
            operation: operation.clone(),
            cancel: cancel.clone(),
            done: done.clone(),
        });
        let this = Arc::clone(self);
        tokio::spawn(async move {
            let _done = done.drop_guard();
            let works = Arc::clone(&this);
            let work = tokio::spawn(async move {
                match release {
                    Some(release) => works.install(release, &cancel).await,
                    None => works.reverify(&cancel).await,
                }
            });
            // A panic in the work ends the operation too.
            let ended = work
                .await
                .unwrap_or_else(|_| Err(Error::new("install", UNFINISHED).into()));
            this.ended(&operation, ended);
        });
        Ok(next)
    }

    fn ended(&self, operation: &str, ended: Result<(), Ended>) {
        {
            let mut running = locked(&self.running);
            if running.as_ref().is_some_and(|it| it.operation == operation) {
                *running = None;
            }
        }
        let Err(ended) = ended else {
            return;
        };
        self.cell.update(|state| {
            if state.operation_id.as_deref() != Some(operation) || state.phase == Phase::Succeeded {
                return;
            }
            let (phase, message) = match ended {
                Ended::Cancelled => (
                    Phase::Cancelled,
                    "Installation cancelled. The previous runtime is unchanged.".to_owned(),
                ),
                Ended::Failed(error) => (Phase::Failed, error.detail),
            };
            state.phase = phase;
            state.message = Some(message);
        });
    }

    /// The program has to say that it is `version`.
    async fn validate(&self, program: &Path, version: &str) -> Result<(), Error> {
        let failed = |detail: &str| Error::new("verify", detail);
        let command = Command {
            program: program.display().to_string(),
            args: vec!["--version".to_owned()],
            env: self.setup.env.clone(),
            cwd: None,
        };
        let said = run::says(
            &command,
            64 * 1024,
            VALIDATION_TIMEOUT,
            &*self.setup.clock,
            &self.setup.uuids,
        )
        .await
        .map_err(|unrun| {
            failed(match unrun {
                Unrun::NotStarted => "The downloaded Codex runtime could not start.",
                Unrun::Failed => UNPACK,
                Unrun::TimedOut => {
                    "Codex runtime verification timed out after 90 seconds. Check this environment's server logs for startup errors, then retry installation."
                }
            })
        })?;
        if !said.whole || js::trim(&said.printed) != format!("codex-cli {version}") {
            return Err(failed(
                "The downloaded Codex executable has the wrong version.",
            ));
        }
        Ok(())
    }

    /// Nothing newer is known, so the installed release is checked again rather
    /// than replaced with an older one.
    async fn reverify(&self, cancel: &CancellationToken) -> Result<(), Ended> {
        let failed = wrap("verify", REVERIFY);
        let release = self.current().await.map_err(&failed)?;
        unless_cancelled(cancel, self.validate(&release.program, &release.version)).await?;
        let kept = self.kept_install(Some(&release.version));
        if kept.is_none() {
            self.cell.update(|state| self.offer(state, None));
            return Err(Error::new("verify", WITHDRAWN).into());
        }
        self.cell.update(|state| {
            self.offer(state, kept.as_deref());
            state.phase = Phase::Succeeded;
            state.source = Some(Some("managed"));
            state.installed_version = Some(release.version.clone());
            state.executable_path = Some(Some(release.program.display().to_string()));
            state.message = None;
        });
        Ok(())
    }

    /// `ensureEligible`: a release that was found after the pin may have been
    /// withdrawn since.
    fn eligible(&self, release: &Asset) -> Result<(), Error> {
        let pinned = self.setup.source.pin().map(|it| &it.version);
        if pinned != Some(&release.version) && !is_supported_version(&release.version) {
            return Err(Error::new("verify", WITHDRAWN));
        }
        Ok(())
    }

    async fn install(&self, release: Asset, cancel: &CancellationToken) -> Result<(), Ended> {
        let generic = || Error::new("install", INSTALL);
        self.eligible(&release)?;
        if !is_version(&release.version) {
            return Err(generic().into());
        }
        let managed = self.setup.managed.clone();
        {
            let managed = managed.clone();
            blocking(move || std::fs::create_dir_all(&managed).map_err(disk("install", INSTALL)))
                .await?;
        }
        self.cell.update(|state| state.can_remove = true);
        if managed.join(&release.version).exists() {
            return self.install_existing(&release, cancel).await;
        }
        let staging = {
            let (managed, uuids) = (managed.clone(), Arc::clone(&self.setup.uuids));
            blocking(move || {
                Scratch::new(&managed, &managed, ".install-", &*uuids)
                    .map_err(disk("install", INSTALL))
            })
            .await?
        };
        let ended = self.install_from(&staging.path, &release, cancel).await;
        // It holds the download; removing that is not for the async threads.
        let _ = tokio::task::spawn_blocking(move || drop(staging)).await;
        ended
    }

    /// Downloads, checks and unpacks `release` in `staging` and puts it into
    /// its place.
    async fn install_from(
        &self,
        staging: &Path,
        release: &Asset,
        cancel: &CancellationToken,
    ) -> Result<(), Ended> {
        let archive = staging.join("download.tar.gz");
        let runtime = staging.join("runtime");
        {
            let runtime = runtime.clone();
            blocking(move || std::fs::create_dir(&runtime).map_err(disk("install", INSTALL)))
                .await?;
        }
        unless_cancelled(cancel, self.fetch(release, &archive)).await?;
        self.verify_archive(release, &archive).await?;
        self.report(Phase::Extracting, "Extracting Codex.");
        self.unpack(&archive, &runtime, cancel).await?;
        self.report(Phase::Verifying, "Checking Codex.");
        let program = {
            let (runtime, release) = (runtime.clone(), release.clone());
            blocking(move || {
                layout::package(&runtime, &release.version, &release.target)
                    .map_err(wrap("install", INSTALL))
            })
            .await?
        };
        self.eligible(release)?;
        unless_cancelled(cancel, self.validate(&program, &release.version)).await?;
        {
            let record = layout::Installed {
                version: release.version.clone(),
                target: release.target.clone(),
                sha256: release.sha256.clone(),
            };
            let destination = self.setup.managed.join(&release.version);
            // From here on a cancel waits: a half published release helps
            // nobody.
            blocking(move || {
                write_new(&runtime.join(layout::RECORD), &record)
                    .map_err(disk("install", INSTALL))?;
                std::fs::rename(&runtime, &destination).map_err(disk("install", INSTALL))
            })
            .await?;
        }
        self.activate(release).await?;
        Ok(())
    }

    /// A release of this version is there already: it is put into use if it is
    /// the official one.
    async fn install_existing(
        &self,
        release: &Asset,
        cancel: &CancellationToken,
    ) -> Result<(), Ended> {
        let (managed, version) = (self.setup.managed.clone(), release.version.clone());
        let (existing, record) = blocking(move || {
            let failed = wrap("install", INSTALL);
            let existing = layout::completed(&managed, &version).map_err(&failed)?;
            let record = layout::installed(&existing.directory).map_err(&failed)?;
            Ok((existing, record))
        })
        .await?;
        if record.sha256 != release.sha256 || record.target != release.target {
            return Err(Error::new(
                "verify",
                "The existing managed Codex release differs from the official package. Remove it and reinstall.",
            )
            .into());
        }
        self.eligible(release)?;
        unless_cancelled(cancel, self.validate(&existing.program, &release.version)).await?;
        self.activate(release).await?;
        Ok(())
    }

    async fn fetch(&self, release: &Asset, archive: &Path) -> Result<(), Error> {
        let failed = |detail: &str| Error::new("download", detail);
        let http = self.http.as_ref().ok_or_else(|| failed(INTERRUPTED))?;
        let progress = |downloaded: u64, _: Option<u64>| {
            self.cell
                .update(|state| state.downloaded_bytes = downloaded);
        };
        let limit = release.bytes.unwrap_or(MAX_ARCHIVE_BYTES);
        let download = http.to_file(&release.url, archive, limit, &*self.setup.clock, &progress);
        match clock::timeout(&*self.setup.clock, DOWNLOAD_TIMEOUT, download).await {
            Some(Ok(())) => Ok(()),
            Some(Err(Failed::TooLarge)) => Err(failed(
                "The Codex download exceeded the expected release size.",
            )),
            Some(Err(Failed::Status(status))) => Err(failed(&format!(
                "The Codex download server returned HTTP {status}. Try again later."
            ))),
            Some(Err(Failed::Disk(error))) => Err(disk("install", INSTALL)(error)),
            Some(Err(error)) => {
                tracing::warn!(%error, "could not download Codex");
                Err(failed(INTERRUPTED))
            }
            None => Err(failed("The Codex download timed out. Retry installation.")),
        }
    }

    /// The size and SHA-256 of what was downloaded are the release's.
    async fn verify_archive(&self, release: &Asset, archive: &Path) -> Result<(), Error> {
        let archive = archive.to_owned();
        let (size, found) = blocking(move || {
            let failed = disk("install", INSTALL);
            let size = archive.metadata().map_err(&failed)?.len();
            Ok((size, sha256(&archive).map_err(&failed)?))
        })
        .await?;
        // As upstream, the size is told once all of it is there.
        if release.bytes == Some(size) {
            self.cell.update(|state| state.downloaded_bytes = size);
        }
        if release.bytes.is_some_and(|bytes| bytes != size) || found != release.sha256 {
            return Err(Error::new(
                "download",
                "The Codex download failed its size or SHA-256 check. Nothing was installed.",
            ));
        }
        Ok(())
    }

    /// Unpacks an archive whose entries all stay inside `runtime`.
    async fn unpack(
        &self,
        archive: &Path,
        runtime: &Path,
        cancel: &CancellationToken,
    ) -> Result<(), Ended> {
        let failed = disk("install", INSTALL);
        let unpack = || Error::new("verify", UNPACK);
        let mut listings = Vec::new();
        for flags in ["-tzf", "-tvzf"] {
            let listing = unless_cancelled(cancel, async {
                run::list(flags, archive).await.map_err(&failed)
            })
            .await?;
            listings.push(listing.ok_or_else(unpack)?);
        }
        if !safe_entries(&listings[0], &listings[1]) {
            return Err(Error::new("extract", "The Codex archive contains unsafe entries.").into());
        }
        match run::extract(archive, runtime, cancel)
            .await
            .map_err(&failed)?
        {
            None => Err(Ended::Cancelled),
            Some(false) => Err(unpack().into()),
            Some(true) => Ok(()),
        }
    }

    /// Puts an installed release into use.
    async fn activate(&self, release: &Asset) -> Result<(), Error> {
        let (managed, version) = (self.setup.managed.clone(), release.version.clone());
        let (existing, staging) = {
            let uuids = Arc::clone(&self.setup.uuids);
            blocking(move || {
                let existing =
                    layout::completed(&managed, &version).map_err(wrap("install", INSTALL))?;
                let staging = Scratch::new(&managed, &managed, ".active-", &*uuids)
                    .map_err(disk("install", INSTALL))?;
                let pointer = staging.path.join(layout::ACTIVE);
                write_new(&pointer, &layout::Active { version })
                    .map_err(disk("install", INSTALL))?;
                Ok((existing, staging))
            })
            .await?
        };
        self.eligible(release)?;
        let managed = self.setup.managed.clone();
        blocking(move || {
            let pointer = staging.path.join(layout::ACTIVE);
            std::fs::rename(&pointer, managed.join(layout::ACTIVE))
                .map_err(disk("install", INSTALL))
        })
        .await?;
        self.prune().await;
        self.cell.update(|state| {
            self.offer(state, Some(&release.version));
            state.phase = Phase::Succeeded;
            state.source = Some(Some("managed"));
            state.installed_version = Some(release.version.clone());
            state.executable_path = Some(Some(existing.program.display().to_string()));
            state.message = None;
        });
        Ok(())
    }

    /// Stops the operation `operation` and says how things stand after it.
    ///
    /// # Errors
    /// When that is not the current operation.
    pub async fn cancel(self: &Arc<Self>, operation: &str) -> Result<InstallState, Error> {
        self.load().await;
        let _gate = self.gate.lock().await;
        if self.state().operation_id.as_deref() != Some(operation) {
            return Err(Error::new(
                "cancel",
                "This installation is no longer current. Refresh its status before cancelling.",
            ));
        }
        let waits = locked(&self.running)
            .as_ref()
            .filter(|it| it.operation == operation)
            .map(|it| {
                it.cancel.cancel();
                it.done.clone()
            });
        if let Some(done) = waits {
            done.cancelled().await;
        }
        Ok(self.state())
    }

    /// Ends an operation that still runs, as the server stops.
    pub async fn close(&self) {
        let waits = locked(&self.running).as_ref().map(|it| {
            it.cancel.cancel();
            it.done.clone()
        });
        if let Some(done) = waits {
            done.cancelled().await;
        }
    }

    /// Removes the server's own releases. `protected` are programs that
    /// instances name in their settings; one inside keeps them.
    ///
    /// # Errors
    /// When something runs from one, or they cannot be removed.
    pub async fn remove(self: &Arc<Self>, protected: Vec<PathBuf>) -> Result<InstallState, Error> {
        self.load().await;
        let _gate = self.gate.lock().await;
        if self.state().is_running() || self.leases.any() {
            return Err(Error::new("remove", IN_USE));
        }
        let (managed, uuids) = (self.setup.managed.clone(), Arc::clone(&self.setup.uuids));
        blocking(move || {
            if let Ok(real) = managed.canonicalize() {
                let inside = |program: &PathBuf| {
                    let found = program.canonicalize().unwrap_or_else(|_| resolved(program));
                    found != real && found.starts_with(&real)
                };
                if protected.iter().any(inside) {
                    return Err(Error::new("remove", PROTECTED));
                }
            }
            tree::remove(&managed, &*uuids).map_err(disk("remove", NOT_REMOVED))
        })
        .await?;
        self.cell.update(|state| {
            self.offer(state, None);
            state.operation_id = None;
            state.phase = Phase::Idle;
            state.downloaded_bytes = 0;
            state.installed_version = None;
            state.executable_path = Some(None);
            state.source = Some(None);
            state.can_remove = false;
            state.message = None;
        });
        self.reuse_local().await;
        Ok(self.state())
    }

    /// The release that is offered for the server's own install of `program`,
    /// after it has asked for a newer one. `None` for another program, or when
    /// updates are not looked for.
    pub fn offered_for(self: &Arc<Self>, program: &Program) -> Option<String> {
        if !program.path.starts_with(&self.setup.managed) || !self.checks_for_updates() {
            return None;
        }
        let this = Arc::clone(self);
        tokio::spawn(async move { this.check_for_update().await });
        let state = self.state();
        (state.installed_version.as_deref() == Some(&program.version))
            .then_some(state.version)
            .flatten()
    }
}

/// The version that a managed install has; a local Codex is used as it is.
fn managed_version(state: &InstallState) -> Option<&str> {
    if state.source == Some(Some("managed")) {
        state.installed_version.as_deref()
    } else {
        None
    }
}

/// [`Codex`] as those who run it know it.
pub struct Kept(pub Arc<dyn Fn() -> Arc<Codex> + Send + Sync>);

#[async_trait]
impl Programs for Kept {
    async fn acquire(&self) -> Option<Program> {
        (self.0)().lease().await
    }

    fn offered(&self, program: &Program) -> Option<String> {
        (self.0)().offered_for(program)
    }
}
