//! An agent that ships as a binary: its archive is downloaded, checked against
//! the index's SHA-256, unpacked below `<base>/tools/<id>/<version>/<platform>`
//! and taken away again (`installBinary`, `uninstallManagedBinary`).
//!
//! **Everything this crate downloads, unpacks and deletes is here** (and runs
//! `tar` and `unzip` through [`Run`]).
//!
//! What keeps it in bounds: the agent's id and version are single folder names
//! (the index's patterns), the program's path in an archive must be relative
//! without `.` or `..`, so must every name the archive lists, and the program,
//! with links resolved, must lie inside the folder it was unpacked into.

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use sha2::{Digest as _, Sha256};
use talia_claude_cli::Env;
use talia_claude_cli::executable::find_on_path;
use talia_contracts_rpc::AcpRegistryOperationErrorReason as Reason;
use talia_prims::{Clock, js, timeout};
use tokio::io::AsyncWriteExt as _;

use crate::command::Run;
use crate::fetch::Fetch;
use crate::index::{Agent, Binary};
use crate::packages::version_folder;
use crate::refusal::Refusal;

const MOST_ARCHIVE: u64 = 1024 * 1024 * 1024;
const MOST_LISTING: usize = 64 * 1024 * 1024;
const DOWNLOAD: Duration = Duration::from_secs(20 * 60);
/// `tar` and `unzip`: upstream sets no limit; this only ends a hung one.
const UNPACK: Duration = Duration::from_secs(20 * 60);
const LOCK_TRIES: u32 = 300;
const LOCK_WAIT: Duration = Duration::from_millis(100);
const LOCK_STALE: i64 = 5 * 60 * 1000;
/// How long a just prepared binary is safe from being uninstalled: the settings
/// that name it are saved a moment later.
const RESERVED: i64 = 30 * 1000;

/// The names of an archive's program path, if it stays where it is put.
#[must_use]
pub fn command_path(command: &str) -> Option<Vec<String>> {
    let normalized = js::trim(command).replace('\\', "/");
    let normalized = normalized.strip_prefix("./").unwrap_or(&normalized);
    let segments: Vec<String> = normalized
        .split('/')
        .filter(|segment| !segment.is_empty())
        .map(str::to_owned)
        .collect();
    let drive = normalized
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphabetic)
        && normalized.get(1..2) == Some(":");
    let unsafe_path = segments.is_empty()
        || normalized.starts_with('/')
        || drive
        || segments.iter().any(|it| it == "." || it == "..");
    (!unsafe_path).then_some(segments)
}

/// Whether every name an archive lists stays inside.
fn entries_stay(listing: &str) -> bool {
    listing
        .lines()
        .map(js::trim)
        .filter(|entry| !entry.is_empty())
        .all(|entry| entry == "./" || command_path(entry).is_some())
}

/// A folder name of a platform, as installs are named.
fn is_platform(name: &str) -> bool {
    let name = name.strip_suffix("-musl").unwrap_or(name);
    name.split_once('-').is_some_and(|(os, arch)| {
        matches!(os, "darwin" | "linux" | "windows") && matches!(arch, "aarch64" | "x86_64")
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Archive {
    TarGz,
    TarBz2,
    Zip,
    /// The program itself.
    Raw,
}

fn archive_of(url: &str) -> Archive {
    let path = url::Url::parse(url).map_or_else(|_| String::new(), |url| url.path().to_lowercase());
    let ends = |end: &str| path.ends_with(end);
    if ends(".tar.gz") || ends(".tgz") {
        Archive::TarGz
    } else if ends(".tar.bz2") || ends(".tbz2") {
        Archive::TarBz2
    } else if ends(".zip") {
        Archive::Zip
    } else {
        Archive::Raw
    }
}

fn invalid(message: String) -> Refusal {
    Refusal::new(Reason::ArchiveInvalid, message)
}

fn not_downloaded(message: String) -> Refusal {
    Refusal::new(Reason::DownloadFailed, message)
}

fn failed(message: String) -> Refusal {
    Refusal::new(Reason::InstallFailed, message)
}

/// The program at `executable`, with links resolved, if it lies in `root` and
/// can be run. `make` sets the mode first.
fn inside(root: &Path, executable: &Path, make: bool) -> Result<PathBuf, Refusal> {
    let unreadable = |_| failed("Could not validate the ACP Registry agent's program.".to_owned());
    let root = std::fs::canonicalize(root).map_err(unreadable)?;
    let real = std::fs::canonicalize(executable).map_err(unreadable)?;
    if !real.starts_with(&root) {
        return Err(invalid(
            "ACP Registry archive command resolves outside its installation directory.".to_owned(),
        ));
    }
    // The mode follows links, so only once the file is known to be inside.
    if make {
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755))
            .map_err(unreadable)?;
    }
    let info = std::fs::metadata(&real).map_err(unreadable)?;
    if !info.is_file() || info.permissions().mode() & 0o111 == 0 {
        return Err(invalid(
            "ACP Registry archive command is not a regular executable file.".to_owned(),
        ));
    }
    Ok(real)
}

/// A lock on an install that another server with the same folder sees too.
struct Lock(PathBuf);

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Where one download of an agent is installed.
struct Place {
    /// `<tools>/<id>/<version>/<platform>`
    root: PathBuf,
    command: Vec<String>,
}

impl Place {
    fn executable(&self, root: &Path) -> PathBuf {
        let mut path = root.to_owned();
        path.extend(&self.command);
        path
    }
}

pub struct Binaries {
    /// `<base>/tools`
    tools: PathBuf,
    fetch: Arc<dyn Fetch>,
    clock: Arc<dyn Clock>,
    /// Agents just prepared, and until when.
    reserved: Mutex<HashMap<String, i64>>,
}

impl Binaries {
    #[must_use]
    pub fn new(base: &Path, fetch: Arc<dyn Fetch>, clock: Arc<dyn Clock>) -> Self {
        Self {
            tools: base.join("tools"),
            fetch,
            clock,
            reserved: Mutex::default(),
        }
    }

    /// `platform` is the key of the index's download that is taken.
    fn place(&self, agent: &Agent, binary: &Binary, platform: &str) -> Result<Place, Refusal> {
        let command = command_path(&binary.command).ok_or_else(|| {
            invalid(format!(
                "ACP Registry agent {} declares an unsafe command path '{}'.",
                agent.id, binary.command
            ))
        })?;
        let version = version_folder(&agent.version);
        Ok(Place {
            root: self.tools.join(&agent.id).join(version).join(platform),
            command,
        })
    }

    /// Whether the agent's program of this version is installed.
    pub fn has(&self, agent: &Agent, binary: &Binary, platform: &str) -> Result<bool, Refusal> {
        let place = self.place(agent, binary, platform)?;
        let executable = place.executable(&place.root);
        if !executable.exists() {
            return Ok(false);
        }
        inside(&place.root, &executable, false).map(|_| true)
    }

    /// Whether any version of the agent is installed for one of `platforms`.
    #[must_use]
    pub fn has_any(&self, agent: &str, platforms: &[&str]) -> bool {
        let Ok(versions) = std::fs::read_dir(self.tools.join(agent)) else {
            return false;
        };
        versions.flatten().any(|version| {
            platforms
                .iter()
                .any(|platform| version.path().join(platform).exists())
        })
    }

    /// Keeps an uninstall away for a moment.
    pub fn reserve(&self, agent: &str) {
        let until = self.clock.now_millis() + RESERVED;
        let mut reserved = self.reserved.lock().unwrap_or_else(PoisonError::into_inner);
        reserved.insert(agent.to_owned(), until);
    }

    /// Ends the reservation: the agent is in use now, or not wanted.
    pub fn unreserve(&self, agent: &str) {
        let mut reserved = self.reserved.lock().unwrap_or_else(PoisonError::into_inner);
        reserved.remove(agent);
    }

    fn is_reserved(&self, agent: &str) -> bool {
        let reserved = self.reserved.lock().unwrap_or_else(PoisonError::into_inner);
        let now = self.clock.now_millis();
        reserved.get(agent).is_some_and(|until| now < *until)
    }

    async fn lock(&self, file: PathBuf) -> Result<Lock, Refusal> {
        let unlocked = |_| {
            failed(format!(
                "Could not acquire install lock {}.",
                file.display()
            ))
        };
        for _ in 0..LOCK_TRIES {
            let made = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&file);
            match made {
                Ok(_) => return Ok(Lock(file)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(unlocked(error)),
            }
            let age = std::fs::metadata(&file)
                .and_then(|info| info.modified())
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .and_then(|since| i64::try_from(since.as_millis()).ok())
                .map(|at| self.clock.now_millis() - at);
            if age.is_some_and(|age| age > LOCK_STALE) {
                let _ = std::fs::remove_file(&file);
                continue;
            }
            self.clock.sleep(LOCK_WAIT).await;
        }
        Err(failed(format!(
            "Timed out waiting for ACP Registry install lock {}.",
            file.display()
        )))
    }

    /// Writes the archive to `file` and checks it.
    async fn download(&self, agent: &Agent, binary: &Binary, file: &Path) -> Result<(), Refusal> {
        let named = format!("{} {}", agent.id, agent.version);
        let body = timeout(&*self.clock, DOWNLOAD, self.fetch.get(&binary.archive))
            .await
            .ok_or_else(|| {
                not_downloaded(format!("Timed out downloading ACP Registry agent {named}."))
            })?
            .map_err(|_| {
                not_downloaded(format!("Could not download ACP Registry agent {named}."))
            })?;
        let unsaved = || not_downloaded(format!("Could not save ACP Registry agent {named}."));
        let save = async {
            let mut body = body;
            let mut file = tokio::fs::File::create(file).await.map_err(|_| unsaved())?;
            let (mut hash, mut size) = (Sha256::new(), 0_u64);
            while let Some(chunk) = body.chunk().await.map_err(|_| unsaved())? {
                size = size.saturating_add(chunk.len() as u64);
                if size > MOST_ARCHIVE {
                    return Err(invalid(format!(
                        "ACP Registry agent {} archive exceeds {MOST_ARCHIVE} bytes.",
                        agent.id
                    )));
                }
                hash.update(&chunk);
                file.write_all(&chunk).await.map_err(|_| unsaved())?;
            }
            file.flush().await.map_err(|_| unsaved())?;
            Ok::<_, Refusal>(hash.finalize())
        };
        let hash = timeout(&*self.clock, DOWNLOAD, save)
            .await
            .ok_or_else(|| {
                not_downloaded(format!(
                    "Timed out reading ACP Registry agent {} download.",
                    agent.id
                ))
            })??;
        let actual: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
        if let Some(wanted) = &binary.sha256
            && !wanted.eq_ignore_ascii_case(&actual)
        {
            return Err(Refusal::new(
                Reason::ChecksumMismatch,
                format!(
                    "ACP Registry agent {} download did not match its declared SHA-256.",
                    agent.id
                ),
            ));
        }
        Ok(())
    }

    async fn unpack_tool(&self, name: &str, args: &[&str], env: &Env) -> Result<String, Refusal> {
        let program = find_on_path(name, env).ok_or_else(|| {
            failed(format!(
                "Could not run ACP Registry install command '{name}'."
            ))
        })?;
        let run = Run {
            program: &program,
            args,
            env,
            timeout: UNPACK,
            most_output: MOST_LISTING,
            too_much: Reason::ArchiveInvalid,
        };
        run.output(&*self.clock).await
    }

    /// Unpacks `archive` into `into`, once every name it lists stays inside.
    async fn unpack(
        &self,
        agent: &Agent,
        kind: Archive,
        archive: &Path,
        into: &Path,
        env: &Env,
    ) -> Result<(), Refusal> {
        let (archive, into) = (archive.display().to_string(), into.display().to_string());
        let (tool, list, extract): (&str, &[&str], &[&str]) = match kind {
            Archive::TarGz => ("tar", &["-tzf", &archive], &["-xzf", &archive, "-C", &into]),
            Archive::TarBz2 => ("tar", &["-tjf", &archive], &["-xjf", &archive, "-C", &into]),
            _ => ("unzip", &["-Z1", &archive], &["-q", &archive, "-d", &into]),
        };
        if !entries_stay(&self.unpack_tool(tool, list, env).await?) {
            return Err(invalid(format!(
                "ACP Registry agent {} archive contains an unsafe path.",
                agent.id
            )));
        }
        self.unpack_tool(tool, extract, env).await?;
        Ok(())
    }

    /// The agent's program, installed now if it is not there. `env` is the
    /// server's: `tar` and `unzip` are found on its `PATH`.
    pub async fn install(
        &self,
        agent: &Agent,
        binary: &Binary,
        platform: &str,
        env: &Env,
    ) -> Result<PathBuf, Refusal> {
        let place = self.place(agent, binary, platform)?;
        let executable = place.executable(&place.root);
        if executable.exists() {
            return inside(&place.root, &executable, false);
        }
        let not_installed = |_| {
            failed(format!(
                "Could not install ACP Registry agent {}.",
                agent.id
            ))
        };
        let parent = place.root.parent().unwrap_or(&self.tools);
        std::fs::create_dir_all(parent).map_err(|_| {
            failed(format!(
                "Could not create ACP Registry cache for {}.",
                agent.id
            ))
        })?;
        let mut lock = place.root.clone().into_os_string();
        lock.push(".lock");
        let _lock = self.lock(PathBuf::from(lock)).await?;
        if executable.exists() {
            return inside(&place.root, &executable, false);
        }
        // Removed when this ends, however it ends.
        let temporary = tempfile::Builder::new()
            .prefix(&format!(".{}-install-", agent.id))
            .tempdir_in(parent)
            .map_err(not_installed)?;
        let extracted = temporary.path().join("extracted");
        std::fs::create_dir_all(&extracted).map_err(not_installed)?;
        let kind = archive_of(&binary.archive);
        let file_name = match kind {
            Archive::TarGz => "agent.tar.gz",
            Archive::TarBz2 => "agent.tar.bz2",
            Archive::Zip => "agent.zip",
            Archive::Raw => "agent.bin",
        };
        let archive = temporary.path().join(file_name);
        self.download(agent, binary, &archive).await?;
        let staged = place.executable(&extracted);
        if kind == Archive::Raw {
            let folder = staged.parent().unwrap_or(&extracted);
            std::fs::create_dir_all(folder).map_err(not_installed)?;
            std::fs::rename(&archive, &staged).map_err(not_installed)?;
        } else {
            self.unpack(agent, kind, &archive, &extracted, env).await?;
        }
        if !staged.exists() {
            return Err(invalid(format!(
                "ACP Registry archive for {} did not contain '{}'.",
                agent.id, binary.command
            )));
        }
        inside(&extracted, &staged, true)?;
        let root = place.root.clone();
        // What is left of an install that did not finish goes first, which may
        // be a large tree.
        tokio::task::spawn_blocking(move || {
            if root.symlink_metadata().is_ok() {
                std::fs::remove_dir_all(&root)?;
            }
            std::fs::rename(&extracted, &root)
        })
        .await
        .map_err(std::io::Error::other)
        .and_then(|moved| moved)
        .map_err(not_installed)?;
        inside(&place.root, &executable, false)
    }

    /// Removes the agent's binaries of every version. Packages installed beside
    /// them stay. `referenced` says whether an instance still names the agent.
    /// True when something was removed.
    pub async fn uninstall(&self, agent: &str, referenced: bool) -> Result<bool, Refusal> {
        let named = !agent.is_empty()
            && agent.len() <= 128
            && agent.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
            && agent
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c));
        if !named {
            return Err(failed(
                "ACP Registry managed binary uninstall received an invalid agent ID.".to_owned(),
            ));
        }
        if referenced {
            self.unreserve(agent);
            return Ok(false);
        }
        if self.is_reserved(agent) {
            return Ok(false);
        }
        let folder = self.tools.join(agent);
        let removed = tokio::task::spawn_blocking(move || {
            // Also the agent's own folder may be a link, which is not followed.
            match folder.symlink_metadata() {
                Ok(found) if found.is_dir() => remove_platforms(&folder),
                _ => Ok(false),
            }
        });
        removed
            .await
            .map_err(std::io::Error::other)
            .and_then(|removed| removed)
            .map_err(|_| {
                failed(format!(
                    "Could not remove managed binaries for ACP Registry agent {agent}."
                ))
            })
    }
}

/// Removes the platform folders below each version of an agent, then what that
/// left empty. A link is never followed.
fn remove_platforms(agent: &Path) -> std::io::Result<bool> {
    let empty =
        |folder: &Path| Ok::<_, std::io::Error>(std::fs::read_dir(folder)?.next().is_none());
    let mut removed = false;
    for version in std::fs::read_dir(agent)? {
        let version = version?;
        if !version.file_type()?.is_dir() {
            continue;
        }
        let version = version.path();
        for entry in std::fs::read_dir(&version)? {
            let entry = entry?;
            if !entry.file_name().to_str().is_some_and(is_platform) {
                continue;
            }
            if entry.file_type()?.is_dir() {
                std::fs::remove_dir_all(entry.path())?;
            } else {
                std::fs::remove_file(entry.path())?;
            }
            removed = true;
        }
        if empty(&version)? {
            std::fs::remove_dir(&version)?;
        }
    }
    if empty(agent)? {
        std::fs::remove_dir(agent)?;
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_path_stays_inside_its_folder() {
        let path = |command| command_path(command).map(|parts| parts.join("/"));
        assert_eq!(path("./bin/agent").as_deref(), Some("bin/agent"));
        assert_eq!(path("bin\\agent.exe").as_deref(), Some("bin/agent.exe"));
        assert_eq!(path(" agent ").as_deref(), Some("agent"));
        for bad in [
            "", "./", "/bin/sh", "../x", "a/../x", "a/./x", "C:/x", "c:x", "\\x",
        ] {
            assert_eq!(path(bad), None, "{bad}");
        }
        assert!(entries_stay("./\nbin/\nbin/agent\n"));
        assert!(!entries_stay("bin/agent\n../escape\n"));
        assert!(!entries_stay("/etc/passwd\n"));
    }

    #[test]
    fn only_platform_folders_are_taken_away() {
        for name in [
            "linux-x86_64",
            "darwin-aarch64",
            "linux-aarch64-musl",
            "windows-x86_64",
        ] {
            assert!(is_platform(name), "{name}");
        }
        for name in [
            "npm",
            "python",
            "linux",
            "linux-x86_64.lock",
            "freebsd-x86_64",
        ] {
            assert!(!is_platform(name), "{name}");
        }
    }
}
