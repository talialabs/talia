//! The server's own Antigravity runtime: finding the newest release, fetching
//! and checking it, putting it into use and removing it
//! (`AntigravityInstallation.ts`). The order of the steps is here; what is
//! fetched is in [`crate::download`], what is run in [`crate::run`] and what is
//! moved or removed in [`crate::tree`].

use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Serialize;
use sha2::{Digest as _, Sha512};
use talia_antigravity::managed::{self, Broken, Release, Runtimes, is_symlink};
use talia_antigravity::version;
use talia_prims::{Clock, UuidSource, clock};
use tokio_util::sync::CancellationToken;

use crate::Error;
use crate::download::{Failed, Http};
use crate::release::{self, Asset, Format, Source};
use crate::run;
use crate::state::{Cell, InstallState, Phase};
use crate::tree::{self, Lock, Scratch};

const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(45 * 60);
const VALIDATION_TIMEOUT: Duration = Duration::from_secs(90);
const MANIFEST_TIMEOUT: Duration = Duration::from_secs(10);
const UPDATE_CHECK_INTERVAL: Duration = Duration::from_secs(60 * 60);
const MANIFEST_BYTES: usize = 64 * 1024;

const PUBLISH: &str =
    "Could not publish the Antigravity runtime. The previous release is unchanged. Try again.";
const ACTIVATE: &str = "Could not activate Antigravity. The previous runtime is unchanged. Check for locked files and try again.";
const INSTALL: &str =
    "Could not install Antigravity. Check free disk space and directory access, then try again.";
const IN_USE: &str =
    "Stop Antigravity sessions and sign-in flows before removing its managed runtime.";
const UNFINISHED: &str =
    "Could not finish the Antigravity installation. Check disk space and directory access.";

/// How large things may be.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub download: u64,
    pub executable: u64,
    /// Space that has to be free before anything is fetched.
    pub free: u64,
}

impl Default for Limits {
    fn default() -> Self {
        const MIB: u64 = 1024 * 1024;
        Self {
            download: 512 * MIB,
            executable: 512 * MIB,
            free: (512 + 512 + 256) * MIB,
        }
    }
}

/// What an [`Installer`] works with.
pub struct Setup {
    /// The folder of the runtime, `<base>/tools/antigravity-acp/<system>`.
    pub managed: PathBuf,
    pub runtimes: Arc<Runtimes>,
    pub source: Source,
    pub limits: Limits,
    pub clock: Arc<dyn Clock>,
    pub uuids: Arc<dyn UuidSource>,
    /// Whether newer releases are looked for when nobody asks to install.
    pub update_checks: Box<dyn Fn() -> bool + Send + Sync>,
}

struct Running {
    operation: String,
    cancel: CancellationToken,
    done: CancellationToken,
}

#[derive(Default)]
struct Known {
    /// The newest release a manifest has named.
    asset: Option<Asset>,
    checked: Option<Duration>,
}

pub struct Installer {
    setup: Setup,
    http: Option<Http>,
    cell: Cell,
    /// Held while the runtime is changed or an operation is started.
    gate: tokio::sync::Mutex<()>,
    running: Mutex<Option<Running>>,
    known: Mutex<Known>,
    refreshing: tokio::sync::Mutex<()>,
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

/// What publishing did.
enum Published {
    /// The release is in use; this is its program.
    Done(PathBuf),
    /// The same release was there already, good.
    Existing(Release),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Pointer<'a> {
    release_id: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Record<'a> {
    release_id: &'a str,
    version: &'a str,
    executable: Program<'a>,
}

#[derive(Serialize)]
struct Program<'a> {
    name: &'a str,
    bytes: u64,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A failure of the file system, with what the user is told of it.
fn disk(operation: &'static str, detail: &'static str) -> impl Fn(io::Error) -> Error {
    move |error| {
        tracing::warn!(%error, operation, "an Antigravity installation failed");
        Error::new(operation, detail)
    }
}

fn newer(a: &str, b: &str) -> bool {
    version::parse(a) > version::parse(b)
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

fn sha512(path: &Path) -> io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha512::new();
    let mut chunk = vec![0; 1 << 20];
    loop {
        let read = file.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        hash.update(&chunk[..read]);
    }
    Ok(hash
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn has_room(folder: &Path, needed: u64) -> bool {
    // An unknown amount of space stops nothing.
    rustix::fs::statvfs(folder)
        .map(|it| it.f_bavail.saturating_mul(it.f_frsize) >= needed)
        .unwrap_or(true)
}

fn musl() -> bool {
    let name = if managed::ARCH == "arm64" {
        "/lib/libc.musl-aarch64.so.1"
    } else {
        "/lib/libc.musl-x86_64.so.1"
    };
    cfg!(target_os = "linux") && Path::new(name).exists()
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| Error::new("install", UNFINISHED))?
}

/// Stops the activation when the lock is another server's by now.
fn held(lock: &Lock) -> Result<(), Error> {
    lock.held()
        .map_err(|error| Error::new("activate", error.to_string()))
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

impl Installer {
    #[must_use]
    pub fn new(setup: Setup) -> Arc<Self> {
        let http = Http::new(setup.source.is_local());
        Arc::new(Self {
            setup,
            http,
            cell: Cell::new(InstallState::idle("antigravity")),
            gate: tokio::sync::Mutex::new(()),
            running: Mutex::default(),
            known: Mutex::default(),
            refreshing: tokio::sync::Mutex::new(()),
        })
    }

    #[must_use]
    pub fn state(&self) -> InstallState {
        self.cell.get()
    }

    /// The folder of the runtime.
    #[must_use]
    pub fn managed(&self) -> &Path {
        &self.setup.managed
    }

    /// The state now and every one after it.
    #[must_use]
    pub fn watch(&self) -> (InstallState, tokio::sync::broadcast::Receiver<InstallState>) {
        self.cell.watch()
    }

    fn versions(&self) -> PathBuf {
        self.setup.managed.join(managed::VERSIONS)
    }

    fn report(&self, phase: Phase, message: &str) {
        self.cell.update(|state| {
            state.phase = phase;
            state.message = Some(message.to_owned());
        });
    }

    /// `holdsManagedRuntime`: whether there is something to remove.
    fn holds_runtime(&self) -> bool {
        let managed = &self.setup.managed;
        if managed::has_linked_root(managed) {
            return true;
        }
        if !managed.exists() {
            return false;
        }
        let names = |folder: &Path| {
            std::fs::read_dir(folder).map(|entries| {
                entries
                    .flatten()
                    .map(|entry| entry.file_name())
                    .collect::<Vec<_>>()
            })
        };
        let Ok(entries) = names(managed) else {
            return true;
        };
        if entries.iter().any(|name| name != managed::VERSIONS) {
            return true;
        }
        let versions = self.versions();
        versions.exists() && names(&versions).map_or(true, |it| !it.is_empty())
    }

    /// Brings the state in line with what lies on disk, which another server or
    /// a person may have changed.
    fn follow_disk(&self) -> Option<Release> {
        let installed = managed::active(&self.setup.managed);
        let eligible = locked(&self.known)
            .asset
            .as_ref()
            .map(|it| it.version.clone());
        let holds = self.holds_runtime();
        self.cell.update(|state| {
            if state.is_running() {
                return;
            }
            match &installed {
                Ok(Some(release)) => {
                    let keep = eligible
                        .as_ref()
                        .is_none_or(|it| newer(&release.version, it));
                    state.version = if keep {
                        Some(release.version.clone())
                    } else {
                        eligible.clone()
                    };
                    state.source = Some(Some("managed"));
                    state.installed_version = Some(release.version.clone());
                    state.executable_path = Some(Some(release.executable.display().to_string()));
                    state.can_remove = true;
                }
                Ok(None) => {
                    state.source = Some(None);
                    state.installed_version = None;
                    state.executable_path = Some(None);
                    state.can_remove = holds;
                    state.version = eligible.clone();
                }
                Err(_) => state.can_remove = holds,
            }
        });
        installed.ok().flatten()
    }

    /// What is known of the disk when the server starts.
    pub async fn load(self: &Arc<Self>) {
        let this = Arc::clone(self);
        let loaded = tokio::task::spawn_blocking(move || this.load_blocking()).await;
        if loaded.is_err() {
            tracing::warn!("reading Antigravity's managed runtime failed");
        }
        self.prune().await;
    }

    /// Removes releases that an earlier run left behind: each update lands in
    /// a folder of its own. Left for later when the folder is busy.
    async fn prune(self: &Arc<Self>) {
        let managed = self.setup.managed.clone();
        if self.state().is_running() || !managed.join(managed::VERSIONS).is_dir() {
            return;
        }
        let Ok(_gate) = self.gate.try_lock() else {
            return;
        };
        let Ok(lock) = tree::lock(&managed, Arc::clone(&self.setup.clock)).await else {
            return;
        };
        let (runtimes, uuids) = (
            Arc::clone(&self.setup.runtimes),
            Arc::clone(&self.setup.uuids),
        );
        let _ = tokio::task::spawn_blocking(move || {
            tree::prune(&lock, &managed, &runtimes, &*uuids);
        })
        .await;
    }

    fn load_blocking(&self) {
        let managed = &self.setup.managed;
        let holds = self.holds_runtime();
        self.cell.update(|state| state.can_remove = holds);
        match managed::active(managed) {
            Ok(None) => {}
            Ok(Some(release)) => {
                if let Err(error) = tree::protect(managed, &release.directory, &release.executable)
                {
                    tracing::warn!(%error, "could not make the Antigravity runtime read-only");
                }
                self.cell.update(|state| {
                    state.source = Some(Some("managed"));
                    state.installed_version = Some(release.version.clone());
                    state.executable_path = Some(Some(release.executable.display().to_string()));
                });
            }
            Err(broken) => self.cell.update(|state| {
                // An older runtime's version lets the update be offered.
                if let Broken::Legacy(version) = &broken {
                    state.installed_version = Some(version.clone());
                }
                state.phase = Phase::Failed;
                state.message = Some(broken.to_string());
            }),
        }
    }

    /// Whether the user lets the server ask for updates on its own.
    #[must_use]
    pub fn checks_for_updates(&self) -> bool {
        (self.setup.update_checks)()
    }

    /// Asks which release is the newest, at most hourly unless `explicit`.
    pub async fn refresh(self: &Arc<Self>, explicit: bool) {
        let _refreshing = self.refreshing.lock().await;
        let this = Arc::clone(self);
        let _ = tokio::task::spawn_blocking(move || this.follow_disk()).await;
        if !managed::is_supported() || (!explicit && !self.checks_for_updates()) {
            return;
        }
        let now = self.setup.clock.monotonic();
        {
            let mut known = locked(&self.known);
            if !explicit
                && known
                    .checked
                    .is_some_and(|at| now.saturating_sub(at) < UPDATE_CHECK_INTERVAL)
            {
                return;
            }
            known.checked = Some(now);
        }
        let Some(latest) = self.latest().await else {
            return;
        };
        let version = latest.version.clone();
        locked(&self.known).asset = Some(latest);
        self.cell.update(|state| {
            if state.is_running() {
                return;
            }
            let keep = state
                .installed_version
                .as_ref()
                .is_some_and(|installed| newer(installed, &version));
            state.version = if keep {
                state.installed_version.clone()
            } else {
                Some(version.clone())
            };
            state.total_bytes = None;
        });
    }

    /// The newest release the channel names, asked now.
    pub async fn channel_release(&self) -> Option<String> {
        self.latest().await.map(|asset| asset.version)
    }

    async fn latest(&self) -> Option<Asset> {
        let musl = musl();
        let target = release::target(managed::PLATFORM, managed::ARCH, musl)?;
        let url = self.setup.source.manifest(&target);
        let fetch = self.http.as_ref()?.json(&url, MANIFEST_BYTES);
        let manifest = match clock::timeout(&*self.setup.clock, MANIFEST_TIMEOUT, fetch).await {
            Some(Ok(manifest)) => manifest,
            Some(Err(error)) => {
                tracing::warn!(%error, "could not ask for the newest Antigravity release");
                return None;
            }
            None => return None,
        };
        release::parse(
            &manifest,
            &self.setup.source,
            managed::PLATFORM,
            managed::ARCH,
            musl,
        )
    }

    /// Starts installing the newest release, or checks the installed one when
    /// there is none newer.
    ///
    /// # Errors
    /// When there is nothing to install.
    pub async fn start(self: &Arc<Self>) -> Result<InstallState, Error> {
        let current = self.state();
        if current.is_running() {
            return Ok(current);
        }
        self.refresh(true).await;
        let _gate = self.gate.lock().await;
        let current = self.state();
        if current.is_running() {
            return Ok(current);
        }
        if !managed::is_supported() {
            return Err(Error::new(
                "start",
                format!(
                    "Google does not publish an Antigravity runtime for {}-{}. Use a supported remote environment or a custom executable.",
                    managed::PLATFORM,
                    managed::ARCH
                ),
            ));
        }
        let asset = locked(&self.known).asset.clone();
        let this = Arc::clone(self);
        let installed = blocking(move || Ok(this.follow_disk())).await?;
        let reuse = installed.filter(|release| {
            asset
                .as_ref()
                .is_none_or(|asset| newer(&release.version, &asset.version))
        });
        if asset.is_none() && reuse.is_none() {
            return Err(Error::new(
                "start",
                "Could not find a native Antigravity CLI release. Check the network connection and try again.",
            ));
        }
        let operation = self.setup.uuids.v4();
        let next = self.cell.update_and_get(|state| {
            state.operation_id = Some(operation.clone());
            state.phase = if reuse.is_none() {
                Phase::Downloading
            } else {
                Phase::Verifying
            };
            state.downloaded_bytes = 0;
            state.total_bytes = None;
            state.version = reuse
                .as_ref()
                .map(|it| it.version.clone())
                .or_else(|| asset.as_ref().map(|it| it.version.clone()));
            state.source.get_or_insert(None);
            state.executable_path.get_or_insert(None);
            state.message = Some(
                if reuse.is_none() {
                    "Downloading Google's official Antigravity runtime."
                } else {
                    "Checking the installed runtime."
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
                match (reuse, asset) {
                    (Some(release), _) => works.reverify(release, &cancel).await,
                    (None, Some(asset)) => works.install(asset, &cancel).await,
                    (None, None) => Ok(()),
                }
            });
            // A panic in the work ends the operation too.
            let ended = work
                .await
                .unwrap_or_else(|_| Err(Error::new("install", INSTALL).into()));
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

    async fn validate(&self, program: &Path, version: &str) -> Result<(), Error> {
        let uuids = Arc::clone(&self.setup.uuids);
        let profile =
            blocking(move || Scratch::temporary(&*uuids).map_err(disk("verify", INSTALL))).await?;
        let identify = run::identify(
            program,
            version,
            &profile.path,
            Arc::clone(&self.setup.clock),
            Arc::clone(&self.setup.uuids),
        );
        clock::timeout(&*self.setup.clock, VALIDATION_TIMEOUT, identify)
            .await
            .ok_or_else(|| {
                Error::new(
                    "verify",
                    "Antigravity runtime verification timed out after 90 seconds. Check this environment's server logs for startup errors, then retry installation.",
                )
            })?
    }

    fn succeeded(&self, version: &str, program: &Path) {
        self.cell.update(|state| {
            state.phase = Phase::Succeeded;
            state.source = Some(Some("managed"));
            state.installed_version = Some(version.to_owned());
            state.executable_path = Some(Some(program.display().to_string()));
            state.message = None;
        });
    }

    async fn reverify(
        self: &Arc<Self>,
        release: Release,
        cancel: &CancellationToken,
    ) -> Result<(), Ended> {
        unless_cancelled(cancel, self.validate(&release.executable, &release.version)).await?;
        self.succeeded(&release.version, &release.executable);
        Ok(())
    }

    async fn install(
        self: &Arc<Self>,
        asset: Asset,
        cancel: &CancellationToken,
    ) -> Result<(), Ended> {
        // A release is named by the first half of its SHA-512.
        let id = asset.sha512.get(..64).unwrap_or_default().to_owned();
        let managed = self.setup.managed.clone();
        let versions = self.versions();
        let destination = versions.join(&id);
        {
            let (managed, versions) = (managed.clone(), versions.clone());
            blocking(move || {
                ensure_real_root(&managed)?;
                std::fs::create_dir_all(&versions).map_err(disk("install", INSTALL))?;
                ensure_real_root(&managed)
            })
            .await?;
        }
        self.cell.update(|state| state.can_remove = true);
        if destination.exists() || is_symlink(&destination) {
            let (managed, id) = (managed.clone(), id.clone());
            let existing = blocking(move || Ok(managed::inspect(&managed, &id).ok())).await?;
            if let Some(release) = existing {
                if release.version != asset.version {
                    return Err(Error::new(
                        "verify",
                        "The existing managed release has the wrong version. Remove it before reinstalling.",
                    )
                    .into());
                }
                self.report(Phase::Verifying, "Checking the installed runtime.");
                unless_cancelled(cancel, self.validate(&release.executable, &asset.version))
                    .await?;
                let program = self.activate(release.id.clone(), asset.clone()).await?;
                self.succeeded(&asset.version, &program);
                return Ok(());
            }
        }
        if !has_room(&versions, self.setup.limits.free) {
            return Err(Error::new(
                "download",
                format!(
                    "Antigravity needs at least {} MiB of free space to install.",
                    self.setup.limits.free.div_ceil(1024 * 1024)
                ),
            )
            .into());
        }
        let staging = {
            let (managed, versions) = (managed.clone(), versions.clone());
            let uuids = Arc::clone(&self.setup.uuids);
            blocking(move || {
                let staging = Scratch::new(&managed, &versions, ".install-", &*uuids)
                    .map_err(disk("install", INSTALL))?;
                std::fs::create_dir(staging.path.join("runtime"))
                    .map_err(disk("install", INSTALL))?;
                Ok(staging)
            })
            .await?
        };
        let archive = staging.path.join("download");
        let pair = staging.path.join("runtime");
        let program = pair.join(&asset.executable);
        unless_cancelled(cancel, self.fetch(&asset, &archive)).await?;
        {
            let (archive, expected) = (archive.clone(), asset.sha512.clone());
            let found = unless_cancelled(cancel, async {
                blocking(move || sha512(&archive).map_err(disk("download", INSTALL))).await
            })
            .await?;
            if found != expected {
                return Err(Error::new(
                    "download",
                    "The Antigravity download failed its size or checksum check. Nothing was installed.",
                )
                .into());
            }
        }
        self.report(Phase::Extracting, "Extracting the verified runtime.");
        match asset.format {
            Format::Executable => {
                std::fs::copy(&archive, &program).map_err(disk("extract", INSTALL))?;
            }
            Format::TarGz => {
                unless_cancelled(
                    cancel,
                    run::unpack(
                        &archive,
                        &asset.executable,
                        &program,
                        self.setup.limits.executable,
                    ),
                )
                .await?;
            }
        }
        {
            let (archive, program) = (archive.clone(), program.clone());
            blocking(move || {
                use std::os::unix::fs::PermissionsExt as _;
                tree::remove_file(&archive).map_err(disk("extract", INSTALL))?;
                std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
                    .map_err(disk("extract", INSTALL))
            })
            .await?;
        }
        self.report(Phase::Verifying, "Checking the downloaded runtime.");
        unless_cancelled(cancel, self.validate(&program, &asset.version)).await?;
        {
            let (program, record) = (program.clone(), pair.join(managed::RECORD));
            let (id, asset) = (id.clone(), asset.clone());
            blocking(move || {
                let bytes = program.metadata().map_err(disk("install", INSTALL))?.len();
                let written = Record {
                    release_id: &id,
                    version: &asset.version,
                    executable: Program {
                        name: &asset.executable,
                        bytes,
                    },
                };
                write_new(&record, &written).map_err(disk("install", INSTALL))?;
                tree::seal(&program, &record).map_err(disk("install", INSTALL))
            })
            .await?;
        }
        // From here on a cancel waits: a half published release helps nobody.
        let program = match self.publish(id.clone(), asset.clone(), staging).await? {
            Published::Done(program) => program,
            Published::Existing(release) => {
                unless_cancelled(cancel, self.validate(&release.executable, &asset.version))
                    .await?;
                self.activate(id, asset.clone()).await?
            }
        };
        self.succeeded(&asset.version, &program);
        Ok(())
    }

    async fn fetch(&self, asset: &Asset, archive: &Path) -> Result<(), Error> {
        let failed = || {
            Error::new(
                "download",
                "Could not download Antigravity from Google. Check the network connection and any proxy settings, then try again.",
            )
        };
        let http = self.http.as_ref().ok_or_else(failed)?;
        let progress = |downloaded: u64, total: Option<u64>| {
            self.cell.update(|state| {
                state.downloaded_bytes = downloaded;
                if total.is_some() {
                    state.total_bytes = total;
                }
            });
        };
        let download = http.to_file(
            &asset.url,
            archive,
            self.setup.limits.download,
            &*self.setup.clock,
            &progress,
        );
        match clock::timeout(&*self.setup.clock, DOWNLOAD_TIMEOUT, download).await {
            Some(Ok(())) => Ok(()),
            Some(Err(Failed::TooLarge)) => Err(Error::new(
                "download",
                "The Antigravity download exceeded its allowed size.",
            )),
            Some(Err(Failed::Disk(error))) => Err(disk("download", INSTALL)(error)),
            Some(Err(error)) => {
                tracing::warn!(%error, "could not download Antigravity");
                Err(failed())
            }
            None => Err(failed()),
        }
    }

    /// Moves the checked release into its place and puts it into use.
    async fn publish(
        self: &Arc<Self>,
        id: String,
        asset: Asset,
        staging: Scratch,
    ) -> Result<Published, Error> {
        let _gate = self.gate.lock().await;
        let lock = tree::lock(&self.setup.managed, Arc::clone(&self.setup.clock))
            .await
            .map_err(|error| Error::new("activate", error.to_string()))?;
        let this = Arc::clone(self);
        blocking(move || {
            let published = this.publish_locked(&lock, &id, &asset, &staging);
            // Gone before anyone hears of the end.
            drop(staging);
            published
        })
        .await
    }

    fn publish_locked(
        &self,
        lock: &Lock,
        id: &str,
        asset: &Asset,
        staging: &Scratch,
    ) -> Result<Published, Error> {
        let managed = &self.setup.managed;
        let uuids = &*self.setup.uuids;
        ensure_real_root(managed)?;
        let destination = self.versions().join(id);
        let pair = staging.path.join("runtime");
        let existed = destination.exists() || is_symlink(&destination);
        if !existed {
            held(lock)?;
            match std::fs::rename(&pair, &destination) {
                Ok(()) => {
                    return match self.write_and_activate(lock, id, asset) {
                        Ok(program) => Ok(Published::Done(program)),
                        Err(error) => {
                            let _ = tree::remove_release(managed, &destination, uuids);
                            Err(error)
                        }
                    };
                }
                Err(error) => {
                    if !destination.exists() && !is_symlink(&destination) {
                        return Err(disk("activate", PUBLISH)(error));
                    }
                }
            }
        }
        if let Ok(release) = managed::inspect(managed, id) {
            if release.version != asset.version {
                return Err(Error::new(
                    "activate",
                    "Another installation published a different Antigravity release.",
                ));
            }
            return Ok(Published::Existing(release));
        }
        // A broken release cannot be leased, but a session may hold it still.
        let gate = self.setup.runtimes.gate();
        if self.setup.runtimes.is_leased(&destination) {
            return Err(Error::new(
                "activate",
                "Stop Antigravity sessions and sign-in flows before reinstalling its managed runtime.",
            ));
        }
        // The damaged one is moved aside, so that a failure can bring it back.
        let displaced = staging.path.join("displaced");
        held(lock)?;
        tree::unlock(managed, &destination);
        std::fs::rename(&destination, &displaced).map_err(disk(
            "activate",
            "Could not replace the damaged Antigravity runtime. Check for open processes and try again.",
        ))?;
        if let Err(error) = std::fs::rename(&pair, &destination) {
            tracing::warn!(%error, "could not replace the damaged runtime");
            let restored = std::fs::rename(&displaced, &destination).is_ok();
            return Err(Error::new(
                "activate",
                if restored {
                    "Could not replace the damaged Antigravity runtime. The previous files were restored. Try again."
                } else {
                    "Could not replace the damaged Antigravity runtime, and the damaged files could not be restored. Reinstall Antigravity."
                },
            ));
        }
        drop(gate);
        self.write_and_activate(lock, id, asset)
            .map(Published::Done)
            .map_err(|error| {
                tracing::warn!(%error, "could not activate the repaired runtime");
                let rolled_back = tree::remove_release(managed, &destination, uuids)
                    .and_then(|()| std::fs::rename(&displaced, &destination))
                    .is_ok();
                Error::new(
                    "activate",
                    if rolled_back {
                        "Could not activate the repaired Antigravity runtime. The previous files were restored. Try again."
                    } else {
                        "Could not activate the repaired Antigravity runtime, and the damaged files could not be restored. Reinstall Antigravity."
                    },
                )
            })
    }

    /// Puts an installed release into use and returns its program.
    async fn activate(self: &Arc<Self>, id: String, asset: Asset) -> Result<PathBuf, Error> {
        let _gate = self.gate.lock().await;
        let lock = tree::lock(&self.setup.managed, Arc::clone(&self.setup.clock))
            .await
            .map_err(|error| Error::new("activate", error.to_string()))?;
        let this = Arc::clone(self);
        blocking(move || this.write_and_activate(&lock, &id, &asset)).await
    }

    /// Under the lock.
    fn write_and_activate(&self, lock: &Lock, id: &str, asset: &Asset) -> Result<PathBuf, Error> {
        let managed = &self.setup.managed;
        let uuids = &*self.setup.uuids;
        ensure_real_root(managed)?;
        let release = managed::inspect(managed, id)
            .ok()
            .filter(|release| release.version == asset.version)
            .ok_or_else(|| Error::new("activate", ACTIVATE))?;
        held(lock)?;
        tree::protect(managed, &release.directory, &release.executable)
            .map_err(disk("activate", ACTIVATE))?;
        let scratch = Scratch::new(managed, managed, "active.json.", uuids)
            .map_err(disk("activate", ACTIVATE))?;
        let pointer = scratch.path.join("contents.tmp");
        write_new(&pointer, &Pointer { release_id: id }).map_err(disk("activate", ACTIVATE))?;
        held(lock)?;
        std::fs::rename(&pointer, managed.join(managed::ACTIVE))
            .map_err(disk("activate", ACTIVATE))?;
        self.setup.runtimes.activated();
        tree::prune(lock, managed, &self.setup.runtimes, uuids);
        Ok(release.executable)
    }

    /// Stops the operation `operation` and says how things stand after it.
    ///
    /// # Errors
    /// When that is not the current operation.
    pub async fn cancel(&self, operation: &str) -> Result<InstallState, Error> {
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

    /// Removes the managed runtime. `protected` are programs that instances
    /// name in their settings; one inside the runtime keeps it.
    ///
    /// # Errors
    /// When it is in use or cannot be removed.
    pub async fn remove(self: &Arc<Self>, protected: Vec<PathBuf>) -> Result<InstallState, Error> {
        const FAILED: &str = "Could not remove the managed Antigravity runtime. Check for open processes and try again.";
        let _gate = self.gate.lock().await;
        if self.state().is_running() || self.setup.runtimes.any_leased() {
            return Err(Error::new("remove", IN_USE));
        }
        let managed = self.setup.managed.clone();
        if managed.exists() || is_symlink(&managed) {
            let lock = tree::lock(&managed, Arc::clone(&self.setup.clock))
                .await
                .map_err(|error| Error::new("remove", error.to_string()))?;
            let uuids = Arc::clone(&self.setup.uuids);
            let runtimes = Arc::clone(&self.setup.runtimes);
            blocking(move || {
                // A session may have chosen a release since the first look.
                let _gate = runtimes.gate();
                if runtimes.any_leased() {
                    return Err(Error::new("remove", IN_USE));
                }
                lock.held()
                    .map_err(|error| Error::new("remove", error.to_string()))?;
                if !is_symlink(&managed) {
                    if let Ok(real) = managed.canonicalize() {
                        let inside = |program: &PathBuf| {
                            let found = program.canonicalize();
                            found.as_deref().unwrap_or(program).starts_with(&real)
                        };
                        if protected.iter().any(inside) {
                            return Err(Error::new(
                                "remove",
                                "A provider instance has a custom path inside this managed runtime. Clear that path before removing it.",
                            ));
                        }
                    }
                    let versions = managed.join(managed::VERSIONS);
                    if !is_symlink(&versions) {
                        tree::unlock(&managed, &versions);
                    }
                }
                tree::remove(&managed, &*uuids).map_err(disk("remove", FAILED))
            })
            .await?;
        }
        Ok(self.cell.update_and_get(|state| {
            state.operation_id = None;
            state.phase = Phase::Idle;
            state.downloaded_bytes = 0;
            state.total_bytes = None;
            state.source = Some(None);
            state.installed_version = None;
            state.executable_path = Some(None);
            state.can_remove = false;
            state.message = None;
        }))
    }
}

fn ensure_real_root(managed: &Path) -> Result<(), Error> {
    if managed::has_linked_root(managed) {
        return Err(Error::new(
            "install",
            "The managed Antigravity directory is a symbolic link. Remove it and reinstall.",
        ));
    }
    Ok(())
}
