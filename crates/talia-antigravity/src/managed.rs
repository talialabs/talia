//! The runtime that the server downloads for itself, as it lies on disk
//! (`AntigravityInstallation.ts`). Only reading is here: `talia-install` writes
//! and removes.
//!
//! `<base>/tools/antigravity-acp/<platform>-<arch>/` holds `active.json`, which
//! names one folder of `versions/`; that folder holds the program and a record
//! of it.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use serde::Deserialize;

/// The record beside the program of a release.
pub const RECORD: &str = ".install-complete.json";
/// Records larger than this are not read.
pub const RECORD_MAX_BYTES: u64 = 8 * 1024;
/// The pointer to the release in use.
pub const ACTIVE: &str = "active.json";
pub const VERSIONS: &str = "versions";

/// The program's name in a release.
pub const EXECUTABLE: &str = if cfg!(windows) {
    "agy.exe"
} else {
    "antigravity"
};

/// The operating system as Node names it.
pub const PLATFORM: &str = if cfg!(target_os = "macos") {
    "darwin"
} else if cfg!(windows) {
    "win32"
} else {
    "linux"
};

/// The processor as Node names it; nothing Google builds for is left as it is.
pub const ARCH: &str = if cfg!(target_arch = "x86_64") {
    "x64"
} else if cfg!(target_arch = "aarch64") {
    "arm64"
} else {
    std::env::consts::ARCH
};

/// Whether Google publishes the CLI for this machine.
#[must_use]
pub fn is_supported() -> bool {
    matches!(ARCH, "x64" | "arm64")
}

/// The folder of the runtime of this machine below the server's base folder.
#[must_use]
pub fn directory(base: &Path) -> PathBuf {
    base.join("tools")
        .join("antigravity-acp")
        .join(format!("{PLATFORM}-{ARCH}"))
}

/// Whether the name is that of a release: the first half of its SHA-512.
#[must_use]
pub fn is_release_id(name: &str) -> bool {
    name.len() == 64
        && name
            .bytes()
            .all(|it| matches!(it, b'0'..=b'9' | b'a'..=b'f'))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub id: String,
    pub version: String,
    pub directory: PathBuf,
    pub executable: PathBuf,
}

/// Why a release cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Broken {
    #[error("The managed Antigravity runtime is incomplete. Reinstall it.")]
    Incomplete,
    #[error("The managed runtime record is invalid. Reinstall Antigravity.")]
    InvalidRecord,
    /// A runtime of the server that came before the `agy` CLI.
    #[error(
        "Antigravity {0} predates the Antigravity CLI and no longer works with this T3 Code release. Update it in Antigravity setup."
    )]
    Legacy(String),
    #[error("The managed Antigravity runtime changed on disk. Reinstall it in Antigravity setup.")]
    Changed,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Active {
    release_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    release_id: String,
    version: String,
    executable: Program,
}

#[derive(Deserialize)]
struct Program {
    name: String,
    bytes: f64,
}

#[must_use]
pub fn is_symlink(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|info| info.file_type().is_symlink())
}

/// Whether the folder of the runtime or of its releases is a link to elsewhere.
#[must_use]
pub fn has_linked_root(managed: &Path) -> bool {
    is_symlink(managed) || is_symlink(&managed.join(VERSIONS))
}

#[cfg(unix)]
fn may_execute(info: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    info.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn may_execute(_info: &std::fs::Metadata) -> bool {
    true
}

/// What the folder of one release holds (`inspectRelease`).
///
/// # Errors
/// Why it cannot be used.
pub fn inspect(managed: &Path, id: &str) -> Result<Release, Broken> {
    if has_linked_root(managed) {
        return Err(Broken::Incomplete);
    }
    let directory = managed.join(VERSIONS).join(id);
    if is_symlink(&directory) || !directory.metadata().is_ok_and(|info| info.is_dir()) {
        return Err(Broken::Incomplete);
    }
    let record = directory.join(RECORD);
    if is_symlink(&record) {
        return Err(Broken::Incomplete);
    }
    let info = record.metadata().map_err(|_| Broken::Incomplete)?;
    if !info.is_file() || info.len() > RECORD_MAX_BYTES {
        return Err(Broken::InvalidRecord);
    }
    let text = std::fs::read(&record).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => Broken::Incomplete,
        _ => Broken::InvalidRecord,
    })?;
    let record: Record = serde_json::from_slice(&text).map_err(|_| Broken::InvalidRecord)?;
    if record.release_id == id && record.executable.name != EXECUTABLE {
        return Err(Broken::Legacy(record.version));
    }
    let bytes = record.executable.bytes;
    if record.release_id != id
        || bytes.fract() != 0.0
        || bytes <= 0.0
        || talia_prims::js::trim(&record.version).is_empty()
    {
        return Err(Broken::InvalidRecord);
    }
    let executable = directory.join(&record.executable.name);
    if is_symlink(&executable) {
        return Err(Broken::Incomplete);
    }
    let info = executable.metadata().map_err(|_| Broken::Incomplete)?;
    if !info.is_file() || !may_execute(&info) {
        return Err(Broken::Incomplete);
    }
    if info.len() as f64 != bytes {
        return Err(Broken::Changed);
    }
    Ok(Release {
        id: id.to_owned(),
        version: record.version,
        directory,
        executable,
    })
}

/// The release that `active.json` names, if there is one.
///
/// # Errors
/// Why it cannot be used.
pub fn active(managed: &Path) -> Result<Option<Release>, Broken> {
    let pointer = managed.join(ACTIVE);
    if !pointer.exists() {
        return Ok(None);
    }
    if has_linked_root(managed) {
        return Err(Broken::Incomplete);
    }
    let info = pointer.metadata().map_err(|_| Broken::InvalidRecord)?;
    if !info.is_file() || info.len() > RECORD_MAX_BYTES {
        return Err(Broken::InvalidRecord);
    }
    let text = std::fs::read(&pointer).map_err(|_| Broken::InvalidRecord)?;
    let active: Active = serde_json::from_slice(&text).map_err(|_| Broken::InvalidRecord)?;
    if !is_release_id(&active.release_id) {
        return Err(Broken::InvalidRecord);
    }
    inspect(managed, &active.release_id).map(Some)
}

/// What a probe told of an `agy` on PATH.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probed {
    /// A release that serves this server.
    Serves,
    /// One that does not.
    TooOld,
    /// It did not say.
    Unknown,
}

/// What the parts of the server that run `agy` and the part that installs it
/// know of one another.
#[derive(Debug, Default)]
pub struct Runtimes {
    /// Running programs, by the folder of their release.
    leases: Mutex<HashMap<PathBuf, usize>>,
    /// What a probe told of each `agy` on PATH, by its path and time of change.
    checked: Mutex<HashMap<(PathBuf, Option<SystemTime>), Probed>>,
    /// Held while a release is chosen and while releases are removed.
    gate: Mutex<()>,
    /// How many times a release has been put into use since the server started.
    activations: AtomicU64,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn changed(program: &Path) -> Option<SystemTime> {
    program.metadata().and_then(|info| info.modified()).ok()
}

/// The file or folder itself, when the path goes through links.
fn real(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_owned())
}

/// A program of a release that runs. Its release is not removed while this is.
#[derive(Debug)]
pub struct Lease {
    runtimes: Arc<Runtimes>,
    directory: PathBuf,
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut leases = locked(&self.runtimes.leases);
        if let Some(count) = leases.get_mut(&self.directory) {
            *count -= 1;
            if *count == 0 {
                leases.remove(&self.directory);
            }
        }
    }
}

impl Runtimes {
    /// Keeps the choice of a release and the removal of one apart: whoever
    /// chooses takes the lease of the choice before letting go of this.
    pub fn gate(&self) -> MutexGuard<'_, ()> {
        locked(&self.gate)
    }

    /// Says that another release is in use now.
    pub fn activated(&self) {
        self.activations.fetch_add(1, Ordering::Relaxed);
    }

    #[must_use]
    pub fn activations(&self) -> u64 {
        self.activations.load(Ordering::Relaxed)
    }

    /// The lease of a program to be run, if it is one of a managed release:
    /// `.../versions/<release>/<program>`, however the path leads there.
    #[must_use]
    pub fn lease(self: &Arc<Self>, program: &Path) -> Option<Lease> {
        let program = real(program);
        let directory = program.parent()?;
        let versions = directory.parent()?;
        if versions.file_name()? != VERSIONS || !is_release_id(directory.file_name()?.to_str()?) {
            return None;
        }
        *locked(&self.leases)
            .entry(directory.to_owned())
            .or_default() += 1;
        Some(Lease {
            runtimes: Arc::clone(self),
            directory: directory.to_owned(),
        })
    }

    #[must_use]
    pub fn any_leased(&self) -> bool {
        !locked(&self.leases).is_empty()
    }

    #[must_use]
    pub fn is_leased(&self, directory: &Path) -> bool {
        locked(&self.leases).contains_key(&real(directory))
    }

    /// Notes what a probe told of an `agy` on PATH.
    pub fn note(&self, program: &Path, probed: Probed) {
        locked(&self.checked).insert((program.to_owned(), changed(program)), probed);
    }

    /// What was noted of it, unless it has changed since.
    #[must_use]
    pub fn noted(&self, program: &Path) -> Option<Probed> {
        locked(&self.checked)
            .get(&(program.to_owned(), changed(program)))
            .copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_is_leased_while_it_runs() {
        let runtimes = Arc::new(Runtimes::default());
        let release =
            Path::new("/base/tools/antigravity-acp/linux-x64/versions").join("a".repeat(64));
        assert!(runtimes.lease(Path::new("/usr/bin/agy")).is_none());
        let first = runtimes.lease(&release.join(EXECUTABLE)).unwrap();
        let second = runtimes.lease(&release.join(EXECUTABLE)).unwrap();
        drop(first);
        assert!(runtimes.is_leased(&release));
        drop(second);
        assert!(!runtimes.any_leased());
    }

    #[test]
    fn a_release_run_through_a_link_is_leased() {
        let temporary = tempfile::tempdir().unwrap();
        let release = temporary.path().join(VERSIONS).join("a".repeat(64));
        std::fs::create_dir_all(&release).unwrap();
        std::fs::write(release.join(EXECUTABLE), "").unwrap();
        let link = temporary.path().join("agy");
        std::os::unix::fs::symlink(release.join(EXECUTABLE), &link).unwrap();
        let runtimes = Arc::new(Runtimes::default());
        let lease = runtimes.lease(&link);
        assert!(lease.is_some());
        assert!(runtimes.is_leased(&release));
    }
}
