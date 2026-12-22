//! Which `cloudflared` runs, and its installation
//! (`packages/shared/src/relayClient.ts`): the one the user names, talia's own
//! copy of the release upstream pins, an older copy, or one on `PATH`.
//!
//! This downloads a program and runs it: only from the address below, only when
//! its SHA-256 is the one below, and only into talia's data directory.

use std::collections::HashMap;
use std::io::{self, Read as _};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use sha2::{Digest as _, Sha256};
use talia_install::download::Http;
use talia_prims::{Clock, timeout};
use tokio::process::Command;

/// `CLOUDFLARED_VERSION`, the release that is installed.
pub const VERSION: &str = "2026.12.2";
/// `CLOUDFLARED_MIN_VERSION`, the oldest that is used.
pub const MIN_VERSION: &str = "2026.10.3";
/// Upstream's variable for a program of one's own.
pub const OVERRIDE: &str = "T3CODE_CLOUDFLARED_PATH";

const PROGRAM: &str = "cloudflared";
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(20 * 60);
/// The largest release so far has 60 MB.
const DOWNLOAD_LIMIT: u64 = 256 * 1024 * 1024;
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
/// A scanner can hold the first start of a new program for half a minute.
const VALIDATION_TIMEOUT: Duration = Duration::from_secs(120);
const LOCK_TRIES: u32 = 100;
const LOCK_RETRY: Duration = Duration::from_millis(100);

/// One release for one platform.
#[derive(Clone, Debug)]
pub struct Asset {
    pub url: String,
    pub sha256: String,
    /// Packed with `tar` and `gzip`, as for macOS.
    pub packed: bool,
}

/// Node's names for this machine.
#[must_use]
pub fn platform() -> (&'static str, &'static str) {
    let platform = match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    (platform, arch)
}

impl Asset {
    /// `CLOUDFLARED_RELEASE_ASSETS` for this machine.
    #[must_use]
    pub fn pinned() -> Option<Self> {
        let (file, sha256) = match platform() {
            ("darwin", "arm64") => (
                "cloudflared-darwin-arm64.tgz",
                "9a01239dc2fbdb1af4b7ea7230db612069ae2e6a2ca4466ee70e18b04b7156e3",
            ),
            ("darwin", "x64") => (
                "cloudflared-darwin-amd64.tgz",
                "f64432dc7b116f78f70853900cc2bb2fd8bc2d9b38acd704b23dcdce2cacfa97",
            ),
            ("linux", "arm64") => (
                "cloudflared-linux-arm64",
                "4dcab96c353485a9b7f3919c2762f2875560553469460c821a696b6f16e2d947",
            ),
            ("linux", "x64") => (
                "cloudflared-linux-amd64",
                "758796d8fdea3c095a6899865e50a7a80b99d12d63a6e0e881ac14dcb1da51c2",
            ),
            _ => return None,
        };
        let releases = "https://github.com/cloudflare/cloudflared/releases/download";
        Some(Self {
            url: format!("{releases}/{VERSION}/{file}"),
            sha256: sha256.to_owned(),
            packed: file.ends_with(".tgz"),
        })
    }
}

/// A program that can run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub path: PathBuf,
    /// `override`, `managed` or `path`.
    pub source: &'static str,
    pub version: String,
}

impl Found {
    /// The very release talia installs, which needs no update.
    #[must_use]
    pub fn is_pinned(&self) -> bool {
        self.source == "managed" && self.version == VERSION
    }
}

/// `RelayClientStatus`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Available(Found),
    Missing,
    /// There is no release for this machine.
    Unsupported,
}

/// How far an installation is (`RelayClientInstallProgressStage`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Checking,
    WaitingForLock,
    Downloading,
    Verifying,
    Installing,
    Validating,
    Activating,
}

impl Stage {
    /// Its name on the wire.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Checking => "checking",
            Self::WaitingForLock => "waiting_for_lock",
            Self::Downloading => "downloading",
            Self::Verifying => "verifying",
            Self::Installing => "installing",
            Self::Validating => "validating",
            Self::Activating => "activating",
        }
    }
}

/// `RelayClientInstallError`: the message is upstream's, the cause is for the log.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct InstallError {
    pub reason: &'static str,
    pub message: String,
    pub cause: Option<String>,
}

impl InstallError {
    fn new(reason: &'static str, message: impl Into<String>) -> Self {
        Self {
            reason,
            message: message.into(),
            cause: None,
        }
    }

    fn because(mut self, cause: impl ToString) -> Self {
        self.cause = Some(cause.to_string());
        self
    }
}

fn not_written<E: ToString>(message: &'static str) -> impl FnOnce(E) -> InstallError {
    move |cause| InstallError::new("write_failed", message).because(cause)
}

type Number = (u32, u32, u32);

/// The first `2026.12.2` in a text (`VERSION_PATTERN`).
fn number(text: &str) -> Option<Number> {
    text.split(|ch: char| !ch.is_ascii_digit() && ch != '.')
        .find_map(|word| {
            let mut parts = word.split('.');
            let part = |digits: std::ops::RangeInclusive<usize>, text: Option<&str>| {
                let text = text.filter(|text| digits.contains(&text.len()))?;
                text.parse::<u32>().ok()
            };
            Some((
                part(4..=4, parts.next())?,
                part(1..=2, parts.next())?,
                part(1..=9, parts.next())?,
            ))
        })
}

fn written(number: Number) -> String {
    format!("{}.{}.{}", number.0, number.1, number.2)
}

fn is_program(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|about| about.is_file() && about.mode() & 0o111 != 0)
}

/// A file as it was when it said its version: path, size and time.
type Revision = (PathBuf, u64, i64, i64);

pub struct RelayClient {
    /// `<base_dir>/tools/cloudflared`.
    root: PathBuf,
    variables: Arc<dyn Fn(&str) -> Option<String> + Send + Sync>,
    asset: Option<Asset>,
    /// Whether a release may come from this machine, for tests.
    local: bool,
    clock: Arc<dyn Clock>,
    /// What programs answered. A failed probe is not kept.
    versions: Mutex<HashMap<Revision, Number>>,
    installing: tokio::sync::Mutex<()>,
}

impl RelayClient {
    /// `variables` reads the server's environment: `PATH` and [`OVERRIDE`].
    #[must_use]
    pub fn new(
        base_dir: &Path,
        variables: Arc<dyn Fn(&str) -> Option<String> + Send + Sync>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            root: base_dir.join("tools").join(PROGRAM),
            variables,
            asset: Asset::pinned(),
            local: false,
            clock,
            versions: Mutex::default(),
            installing: tokio::sync::Mutex::default(),
        }
    }

    /// Installs `asset`, also from this machine. For tests.
    #[must_use]
    pub fn installing(mut self, asset: Option<Asset>) -> Self {
        self.asset = asset;
        self.local = true;
        self
    }

    fn managed(&self, version: &str) -> PathBuf {
        let (platform, arch) = platform();
        self.root
            .join(version)
            .join(format!("{platform}-{arch}"))
            .join(PROGRAM)
    }

    async fn ask_version(&self, program: &Path, within: Duration) -> Option<Number> {
        let asked = Command::new(program)
            .arg("version")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .output();
        let output = timeout(&*self.clock, within, asked).await?.ok()?;
        number(&String::from_utf8_lossy(&output.stdout))
    }

    async fn version_of(&self, program: &Path) -> Option<Number> {
        if !is_program(program) {
            return None;
        }
        let about = program.metadata().ok()?;
        let revision = (
            program.to_owned(),
            about.len(),
            about.mtime(),
            about.mtime_nsec(),
        );
        let known = {
            let versions = self.versions.lock();
            let versions = versions.unwrap_or_else(PoisonError::into_inner);
            versions.get(&revision).copied()
        };
        if known.is_some() {
            return known;
        }
        let found = self.ask_version(program, PROBE_TIMEOUT).await?;
        let mut versions = self.versions.lock().unwrap_or_else(PoisonError::into_inner);
        versions.insert(revision, found);
        Some(found)
    }

    /// `compatibleCandidate`.
    async fn candidate(&self, path: &Path, source: &'static str) -> Option<Found> {
        let version = self.version_of(path).await?;
        (Some(version) >= number(MIN_VERSION)).then(|| Found {
            path: path.to_owned(),
            source,
            version: written(version),
        })
    }

    async fn pinned(&self) -> Option<Found> {
        let found = self.candidate(&self.managed(VERSION), "managed").await?;
        if found.version != VERSION {
            tracing::warn!(
                path = %found.path.display(), version = found.version,
                "Ignoring a managed relay client that reports another version"
            );
            return None;
        }
        Some(found)
    }

    /// The other releases talia has installed, newest first.
    fn older(&self) -> Vec<Number> {
        let folders = std::fs::read_dir(&self.root)
            .into_iter()
            .flatten()
            .flatten();
        let mut older: Vec<Number> = folders
            .filter(|folder| folder.path().is_dir())
            .filter_map(|folder| {
                let name = folder.file_name().into_string().ok()?;
                number(&name).filter(|number| written(*number) == name)
            })
            .filter(|version| Some(*version) < number(VERSION))
            .collect();
        older.sort_unstable_by(|a, b| b.cmp(a));
        older
    }

    async fn on_path(&self) -> Option<Found> {
        let path = (self.variables)("PATH").filter(|path| !path.is_empty())?;
        for folder in path.split(':') {
            // An empty entry is the working directory.
            let folder = if folder.is_empty() { "." } else { folder };
            let Ok(candidate) = std::path::absolute(Path::new(folder).join(PROGRAM)) else {
                continue;
            };
            if !is_program(&candidate) {
                continue;
            }
            if let Some(found) = self.candidate(&candidate, "path").await {
                return Some(found);
            }
            tracing::warn!(
                path = %candidate.display(), minimum = MIN_VERSION,
                "Skipping an incompatible relay client on PATH"
            );
        }
        None
    }

    fn named(&self) -> Option<PathBuf> {
        let named = (self.variables)(OVERRIDE)?.trim().to_owned();
        (!named.is_empty()).then(|| named.into())
    }

    pub async fn resolve(&self) -> Status {
        if let Some(named) = self.named() {
            if let Some(found) = self.candidate(&named, "override").await {
                return Status::Available(found);
            }
            tracing::warn!(
                path = %named.display(),
                "{OVERRIDE} must point to cloudflared {MIN_VERSION} or newer"
            );
            return Status::Missing;
        }
        if let Some(found) = self.pinned().await {
            return Status::Available(found);
        }
        for version in self.older() {
            let path = self.managed(&written(version));
            if let Some(found) = self.candidate(&path, "managed").await {
                return Status::Available(found);
            }
        }
        if let Some(found) = self.on_path().await {
            return Status::Available(found);
        }
        match self.asset {
            Some(_) => Status::Missing,
            None => Status::Unsupported,
        }
    }

    /// Installs the pinned release unless it is there. `report` hears each step.
    pub async fn install(
        &self,
        report: &(dyn Fn(Stage) + Send + Sync),
    ) -> Result<Found, InstallError> {
        let _one = self.installing.lock().await;
        report(Stage::Checking);
        if let Some(named) = self.named() {
            let found = self.candidate(&named, "override").await;
            return found.ok_or_else(|| {
                let message =
                    format!("{OVERRIDE} must point to cloudflared {MIN_VERSION} or newer.");
                InstallError::new("override_missing", message)
            });
        }
        if let Some(found) = self.pinned().await {
            return Ok(found);
        }
        let Some(asset) = &self.asset else {
            let (platform, arch) = platform();
            return Err(InstallError::new(
                "unsupported_platform",
                format!(
                    "T3 Code does not provide a managed relay client binary for {platform}-{arch}."
                ),
            ));
        };
        let target = self.managed(VERSION);
        let folder = target.parent().unwrap_or(&self.root);
        tokio::fs::create_dir_all(folder)
            .await
            .map_err(not_written(
                "Could not create the relay client tool directory.",
            ))?;
        report(Stage::WaitingForLock);
        let _lock = self.lock(&target.with_extension("lock")).await?;
        if let Some(found) = self.pinned().await {
            return Ok(found);
        }
        self.fetch(asset, folder, &target, report).await?;
        Ok(Found {
            path: target,
            source: "managed",
            version: VERSION.to_owned(),
        })
    }

    /// Against another talia of this data directory, such as `talia tunnel
    /// setup`. The lock ends with the file, also when its holder is killed.
    async fn lock(&self, path: &Path) -> Result<std::fs::File, InstallError> {
        let failed = "Could not acquire the relay client installation lock.";
        let file = std::fs::File::create(path).map_err(not_written(failed))?;
        for _ in 0..LOCK_TRIES {
            match file.try_lock() {
                Ok(()) => return Ok(file),
                Err(std::fs::TryLockError::WouldBlock) => self.clock.sleep(LOCK_RETRY).await,
                Err(std::fs::TryLockError::Error(error)) => return Err(not_written(failed)(error)),
            }
        }
        Err(InstallError::new(
            "install_locked",
            "Another relay client installation is still in progress.",
        ))
    }

    async fn fetch(
        &self,
        asset: &Asset,
        folder: &Path,
        target: &Path,
        report: &(dyn Fn(Stage) + Send + Sync),
    ) -> Result<(), InstallError> {
        let other = "Could not install the relay client.";
        let temporary = tempfile::Builder::new()
            .prefix(".install-")
            .tempdir_in(folder)
            .map_err(not_written(other))?;
        let download = temporary.path().join("download");
        let program = temporary.path().join(PROGRAM);

        report(Stage::Downloading);
        let failed =
            || InstallError::new("download_failed", "Could not download the relay client.");
        let http = Http::new(self.local)
            .ok_or_else(|| failed().because("this machine has no TLS certificates"))?;
        let silent = |_, _| {};
        let work = http.to_file(&asset.url, &download, DOWNLOAD_LIMIT, &*self.clock, &silent);
        timeout(&*self.clock, DOWNLOAD_TIMEOUT, work)
            .await
            .ok_or_else(|| failed().because("it took too long"))?
            .map_err(|error| failed().because(error))?;

        report(Stage::Verifying);
        let checked = download.clone();
        let sum = tokio::task::spawn_blocking(move || -> io::Result<String> {
            let mut file = std::fs::File::open(checked)?;
            let mut sum = Sha256::new();
            let mut chunk = vec![0; 64 * 1024];
            loop {
                match file.read(&mut chunk)? {
                    0 => break,
                    read => sum.update(&chunk[..read]),
                }
            }
            Ok(sum.finalize().iter().map(|b| format!("{b:02x}")).collect())
        });
        let sum = sum
            .await
            .map_err(io::Error::other)
            .flatten()
            .map_err(|cause| {
                let message = "Could not verify the downloaded relay client checksum.";
                InstallError::new("validation_failed", message).because(cause)
            })?;
        if sum != asset.sha256 {
            return Err(InstallError::new(
                "invalid_checksum",
                "Downloaded relay client checksum did not match the pinned release.",
            ));
        }

        report(Stage::Installing);
        if asset.packed {
            let failed = "Could not extract the relay client.";
            let unpacked = Command::new("tar")
                .arg("-xzf")
                .arg(&download)
                .arg("-C")
                .arg(temporary.path())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .status()
                .await
                .map_err(not_written(failed))?;
            if !unpacked.success() {
                return Err(not_written(failed)(unpacked));
            }
        } else {
            tokio::fs::rename(&download, &program)
                .await
                .map_err(not_written(other))?;
        }
        tokio::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
            .await
            .map_err(not_written("Could not make the relay client executable."))?;

        report(Stage::Validating);
        let version = self.ask_version(&program, VALIDATION_TIMEOUT).await;
        if version != number(VERSION) {
            let message = match version {
                None => "The downloaded relay client binary did not run.".to_owned(),
                Some(version) => format!(
                    "The downloaded relay client reports version {}, not {VERSION}.",
                    written(version)
                ),
            };
            return Err(InstallError::new("validation_failed", message));
        }

        report(Stage::Activating);
        tokio::fs::rename(&program, target)
            .await
            .map_err(not_written("Could not activate the relay client."))
    }

    /// Removes the releases before the pinned one but the newest of them. Call
    /// it once the pinned one has connected.
    pub fn prune(&self) {
        for version in self.older().into_iter().skip(1) {
            let folder = self.root.join(written(version));
            match std::fs::remove_dir_all(&folder) {
                Ok(()) => tracing::info!("Removed {}", folder.display()),
                Err(error) => tracing::debug!(%error, "Could not remove {}", folder.display()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_read_as_upstream_reads_them() {
        let said = "cloudflared version 2026.10.1 (built 2026-10-15-17:08 UTC)";
        assert_eq!(number(said), Some((2026, 10, 1)));
        for nothing in ["", "2026.10", "26.10.1", "2026.123.1", "version dev"] {
            assert_eq!(number(nothing), None, "{nothing}");
        }
        assert!(number("2026.10.3") > number("2026.9.30"));
    }

    #[test]
    fn this_machine_has_a_release() {
        let asset = Asset::pinned().unwrap();
        assert!(asset.url.starts_with("https://github.com/cloudflare/"));
        assert_eq!(asset.sha256.len(), 64);
    }
}
