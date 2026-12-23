//! Checkpoints: commits under hidden refs that snapshot a work tree without
//! touching the user's index (`vcs/GitVcsDriver.ts`, `checkpoints`).
//!
//! A capture stages into a temporary index and writes objects into a private
//! directory, which are linked into the shared store only once the checkpoint
//! commit exists.

mod authored;
mod capture;
mod look;
mod prepared;
mod restore;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use sha2::{Digest as _, Sha256};
use tokio_util::sync::CancellationToken;

use crate::driver::{GitDriver, non_empty_or, resolve_path, split_nul, strip_newline};
use crate::error::{Error, Invocation, Result};
use crate::patch_path;
use crate::process::Env;
use crate::vcs::{CHECKPOINT_CAPTURE_OPERATION, DEFAULT_TIMEOUT, Done, Invoke, git_config_entries};

pub(crate) use prepared::PreparedIndex;

pub const CHECKPOINT_REFS_PREFIX: &str = "refs/t3/orchestration-v2/checkpoints";
pub const CHECKPOINT_DIFF_MAX_OUTPUT_BYTES: usize = 10_000_000;

const CAPTURE: &str = CHECKPOINT_CAPTURE_OPERATION;
const RESTORE: &str = "GitVcsDriver.checkpoints.restoreCheckpoint";
const DIFF: &str = "GitVcsDriver.checkpoints.diffCheckpoints";
const AUTHORED: &str = "GitVcsDriver.checkpoints.listAuthoredPaths";
const DELETE: &str = "GitVcsDriver.checkpoints.deleteCheckpointRefs";
const CLEAN_HEAD: &str = "GitVcsDriver.checkpoints.resolveCleanHead";

const WORKSPACE_FILES_MAX_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
const FLAGGED_INDEX_ENTRIES_MAX_BYTES: usize = 1024 * 1024;
const RECOVERY_MAX_CANDIDATES: usize = 64;
const RECOVERY_TIMEOUT: Duration = Duration::from_secs(5);
const PREPARATION_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const HEAD_MOVES_SCAN_LIMIT: usize = 512;
const HEAD_MARK_TRAILER: &str = "T3-Head-Moved-At";

const IDENTITY: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "T3 Code"),
    ("GIT_AUTHOR_EMAIL", "t3code@users.noreply.github.com"),
    ("GIT_COMMITTER_NAME", "T3 Code"),
    ("GIT_COMMITTER_EMAIL", "t3code@users.noreply.github.com"),
];

/// Scratch split-index writes can expire shared index files the real index
/// still uses, and `ignorestat` would hide later edits from `add -A`.
const INDEX_CONFIG: [&str; 10] = [
    "-c",
    "core.fsmonitor=false",
    "-c",
    "sparse.expectFilesOutsideOfPatterns=false",
    "-c",
    "core.splitIndex=false",
    "-c",
    "splitIndex.sharedIndexExpire=never",
    "-c",
    "core.ignorestat=false",
];

/// Git's defaults can leave empty refs after a crash.
#[cfg(not(target_os = "macos"))]
const DURABLE_WRITE: &[&str] = &[
    "-c",
    "core.fsync=objects,reference",
    "-c",
    "core.fsyncMethod=fsync",
];
#[cfg(target_os = "macos")]
const DURABLE_WRITE: &[&str] = &[
    "-c",
    "core.fsync=objects,reference",
    "-c",
    "core.fsyncMethod=fsync",
    "-c",
    "core.fsyncMethod=batch",
];

const PATCH_PREFIX_ARGS: [&str; 2] = ["--src-prefix=a/", "--dst-prefix=b/"];

fn args<const N: usize>(groups: [&[&str]; N]) -> Vec<OsString> {
    groups
        .iter()
        .flat_map(|group| group.iter().map(OsString::from))
        .collect()
}

/// The ref of the checkpoint at `ordinal` within a scope.
pub fn checkpoint_ref(scope_id: &str, ordinal: u64) -> String {
    let digest: String = Sha256::digest(scope_id.as_bytes())
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let key = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest);
    format!("{CHECKPOINT_REFS_PREFIX}/{key}/ordinal/{ordinal}")
}

/// How a folder was before a rewind, while one is under way. `name` is any
/// checkpoint of the scope. When a rewind left one, the next adds `-2` and so on.
/// The names of everything that a rewind keeps begin with this.
pub fn pre_rewind_ref(name: &str) -> String {
    let scope = name
        .rsplit_once("ordinal/")
        .map_or(name, |(scope, _)| scope);
    format!("{scope}pre-rewind")
}

/// There once the files are back that the rewind `request` asked for, until the
/// next one is done.
pub fn rewound_ref(name: &str, request: &str) -> String {
    format!("{}-done-{}", pre_rewind_ref(name), short(request))
}

/// There instead of [`rewound_ref`] when the folder was made anew since, so that
/// the files have to go back again, and only there.
pub fn made_anew_ref(name: &str, request: &str) -> String {
    format!("{}-again-{}", pre_rewind_ref(name), short(request))
}

/// There while the rewind `request` is under way: after a stop of the server it
/// tells that the folder can be half restored.
pub fn begun_ref(name: &str, request: &str) -> String {
    format!("{}-begun-{}", pre_rewind_ref(name), short(request))
}

fn short(request: &str) -> String {
    Sha256::digest(request.as_bytes())
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Beside [`begun_ref`]: what git ignored then, which no snapshot has.
pub fn ignored_ref(name: &str, request: &str) -> String {
    format!("{}-ignored-{}", pre_rewind_ref(name), short(request))
}

/// Whether `name` is a [`rewound_ref`] of the scope of the checkpoint `of`.
pub fn is_rewound_ref(of: &str, name: &str) -> bool {
    let request = name.strip_prefix(&pre_rewind_ref(of));
    let is_hex = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
    request
        .and_then(|rest| rest.strip_prefix("-done-"))
        .is_some_and(|request| request.len() == 16 && request.bytes().all(is_hex))
}

/// Where a turn started, when that differs from the previous completion.
pub fn turn_start_ref(checkpoint_ref: &str) -> String {
    format!("{checkpoint_ref}-start")
}

#[derive(Clone, Debug, Default)]
pub struct Capture {
    pub cwd: PathBuf,
    pub checkpoint_ref: String,
    /// The checkpoint this one follows, so a turn that switched branches
    /// starts where it landed.
    pub previous_checkpoint_ref: Option<String>,
    /// Preferred over the previous checkpoint when it exists.
    pub turn_start_ref: Option<String>,
    /// Folders below `cwd` that other checkpoints own.
    pub exclude_paths: Vec<String>,
}

/// A folder that git could not stage in time.
#[derive(Clone, Debug)]
pub struct SlowStaging {
    capture: Capture,
    /// The repository then: another can be in its place later.
    common_dir: PathBuf,
}

/// A turn's range as its capture found it: commits, not refs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckpointRange {
    pub from: String,
    pub to: String,
    /// `from`'s commit time, in epoch seconds.
    pub from_captured_at: String,
    /// The HEADs `from` and `to` recorded as first parent; empty for none.
    pub start_head: String,
    pub end_head: String,
    /// `to` holds the same files as `from`.
    pub unchanged: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Restore {
    pub cwd: PathBuf,
    pub checkpoint_ref: String,
    pub submodules: Submodules,
    pub fallback_to_head: bool,
    pub exclude_paths: Vec<String>,
}

/// The submodules that a restore changes too, if they have the checkpoint.
#[derive(Clone, Debug, Default)]
pub enum Submodules {
    /// Those that git lists afterwards.
    #[default]
    Listed,
    /// The same, for who saved the files of these before
    /// ([`GitDriver::save_files`]). Another is not touched and counts as failed:
    /// what is in it would be lost. What git ignored when they were saved is not
    /// in the snapshot, so it stays, also where the checkpoint does not ignore
    /// it: see [`RestoredFiles::exposed`].
    Saved(Vec<SavedFolder>),
    /// These, whatever git lists: for the way back.
    These(Vec<PathBuf>),
}

/// A folder or submodule whose files were saved before a restore.
#[derive(Clone, Debug)]
pub struct SavedFolder {
    pub cwd: PathBuf,
    /// What git ignores in it, as `ls-files` names it: a folder ends with `/`.
    ignored: HashSet<Vec<u8>>,
}

impl SavedFolder {
    fn ignores(&self, path: &[u8]) -> bool {
        let folders = path.iter().enumerate().filter(|(_, byte)| **byte == b'/');
        self.ignored.contains(path) || self.ignored.contains(b"./".as_slice()) || { folders }
            .any(|(at, _)| self.ignored.contains(&path[..=at]))
    }
}

/// What a restore came to.
#[derive(Debug, Default)]
pub struct RestoredFiles {
    /// The submodules that were restored too: those that have the checkpoint.
    pub submodules: Vec<PathBuf>,
    /// Why submodules failed: they can be partly restored.
    pub failed: Vec<Error>,
    /// Files that git ignored before and does not ignore now, for example since
    /// a `.gitignore` of the turn is gone. No snapshot has them. They go with
    /// [`GitDriver::remove_exposed`], once nothing can bring the old state back.
    pub exposed: Vec<PathBuf>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DiffFormat {
    #[default]
    Patch,
    Numstat,
}

#[derive(Clone, Debug, Default)]
pub struct CheckpointDiff {
    pub cwd: PathBuf,
    pub from_ref: String,
    pub to_ref: String,
    pub fallback_from_to_head: bool,
    pub ignore_whitespace: bool,
    pub format: DiffFormat,
    pub max_output_bytes: Option<usize>,
    /// An empty list yields an empty diff.
    pub file_paths: Option<Vec<String>>,
    pub exclude_paths: Vec<String>,
    /// The range the capture returned; the refs are then not read.
    pub range: Option<CheckpointRange>,
}

/// Removes a capture's scratch files however it ends.
#[derive(Default)]
struct Scratch {
    files: Vec<PathBuf>,
    directory: Option<PathBuf>,
}

impl Scratch {
    fn remove_files(&self) {
        for file in &self.files {
            let _ = std::fs::remove_file(file);
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        self.remove_files();
        if let Some(directory) = &self.directory {
            let _ = std::fs::remove_dir_all(directory);
        }
    }
}

struct Repo {
    common_dir: PathBuf,
    index_path: Option<PathBuf>,
    top_level: Option<PathBuf>,
    prefix: String,
    head_exists: bool,
    head: Option<String>,
}

struct HeadMove {
    to: String,
    at: String,
    reason: String,
}

/// Splits a NUL-delimited stream, holding only the record in progress.
#[derive(Default)]
struct Records(Vec<u8>);

impl Records {
    fn push(&mut self, mut chunk: &[u8], record: &mut dyn FnMut(&[u8])) {
        while let Some(end) = chunk.iter().position(|&b| b == 0) {
            self.0.extend_from_slice(&chunk[..end]);
            record(&self.0);
            self.0.clear();
            chunk = &chunk[end + 1..];
        }
        self.0.extend_from_slice(chunk);
    }
}

/// Index entries git hides edits of: assume-unchanged (lowercase tag) and
/// skip-worktree.
fn is_flagged_tag(tag: u8) -> bool {
    tag.is_ascii_lowercase() || tag == b'S'
}

/// The last value of `key` in `config --null` output: `Some(None)` for a key
/// without a value.
fn last_config_value<'a>(stdout: &'a str, key: &str) -> Option<Option<&'a str>> {
    let mut value = None;
    for record in stdout.split('\0') {
        let (name, rest) = match record.split_once('\n') {
            Some((name, rest)) => (name, Some(rest)),
            None => (record, None),
        };
        if name == key {
            value = Some(rest);
        }
    }
    value
}

/// Git's reading of a boolean.
pub(crate) fn git_bool(value: Option<&str>) -> bool {
    let Some(value) = value else { return true };
    if ["true", "yes", "on"]
        .iter()
        .any(|word| value.eq_ignore_ascii_case(word))
    {
        return true;
    }
    let number = value.trim_start();
    let number = number.strip_prefix(['+', '-']).unwrap_or(number);
    let number = number
        .strip_suffix(['k', 'm', 'g', 'K', 'M', 'G'])
        .unwrap_or(number);
    let (digits, radix) = match number
        .strip_prefix("0x")
        .or_else(|| number.strip_prefix("0X"))
    {
        Some(hex) => (hex, 16),
        None if number.starts_with('0') => (number, 8),
        None => (number, 10),
    };
    !digits.is_empty()
        && digits.chars().all(|c| c.is_digit(radix))
        && digits.chars().any(|c| c != '0')
}

fn config_enabled(stdout: &str, key: &str) -> bool {
    last_config_value(stdout, key).is_some_and(git_bool)
}

/// Nested checkouts have checkpoints of their own.
fn excluded(paths: &[String]) -> Vec<String> {
    paths
        .iter()
        .map(|path| format!(":(exclude,literal){path}"))
        .collect()
}

/// `^(\d+) (\d+)$` after the trailer name, on any line.
fn head_mark(message: &str) -> Option<(&str, usize)> {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    message.lines().find_map(|line| {
        let rest = line.strip_prefix(HEAD_MARK_TRAILER)?.strip_prefix(": ")?;
        let (at, count) = rest.split_once(' ')?;
        (digits(at) && digits(count)).then_some((at, count.parse().ok()?))
    })
}

fn checkpoint_message(checkpoint_ref: &str, mark: Option<&str>) -> String {
    let trailer = mark.map_or_else(String::new, |mark| {
        format!("\n\n{HEAD_MARK_TRAILER}: {mark}")
    });
    format!("t3 checkpoint ref={checkpoint_ref}{trailer}")
}

/// Where HEAD's reflog stood, as the trailer records it: moves share a second,
/// so the mark counts how many of that second were seen.
fn mark_of(moves: &[&HeadMove], head: Option<&str>) -> Option<String> {
    let last = moves.first()?;
    (Some(last.to.as_str()) == head).then(|| {
        let count = moves.iter().filter(|m| m.at == last.at).count();
        format!("{} {count}", last.at)
    })
}

fn seconds_of(time: SystemTime) -> i64 {
    let millis = time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
    i64::try_from(millis).unwrap_or(0)
}

async fn modified_millis(path: &Path) -> io::Result<i64> {
    Ok(seconds_of(tokio::fs::metadata(path).await?.modified()?))
}

async fn set_times(path: &Path, seconds: i64) -> io::Result<()> {
    let path = path.to_owned();
    let time = UNIX_EPOCH + Duration::from_secs(u64::try_from(seconds).unwrap_or(0));
    blocking(move || {
        let file = std::fs::OpenOptions::new().write(true).open(path)?;
        file.set_times(
            std::fs::FileTimes::new()
                .set_accessed(time)
                .set_modified(time),
        )
    })
    .await
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(io::Error::other)?
}

fn is_hex(name: &str, lengths: &[usize]) -> bool {
    lengths.contains(&name.len()) && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn link_object(from: &Path, to: &Path) -> io::Result<()> {
    match std::fs::hard_link(from, to) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Err(error),
        // Git also falls back to rename without hard links.
        Err(_) if to.exists() => Ok(()),
        Err(_) => std::fs::rename(from, to),
    }
}

/// Moves a capture's objects into the shared store.
fn publish_objects(private: &Path, shared: &Path) -> io::Result<()> {
    for entry in std::fs::read_dir(private)? {
        let name = entry?.file_name();
        let Some(directory) = name.to_str() else {
            continue;
        };
        if directory != "pack" && !is_hex(directory, &[2]) {
            continue;
        }
        let source = private.join(directory);
        let destination = shared.join(directory);
        if !destination.exists() {
            match std::fs::create_dir(&destination) {
                // Git has applied core.sharedRepository to the source.
                Ok(()) => std::fs::set_permissions(
                    &destination,
                    std::fs::metadata(&source)?.permissions(),
                )?,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        let names: HashSet<String> = std::fs::read_dir(&source)?
            .map(|entry| entry.map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect::<io::Result<_>>()?;
        if directory != "pack" {
            for name in names.iter().filter(|name| is_hex(name, &[38, 62])) {
                link_object(&source.join(name), &destination.join(name))?;
            }
            continue;
        }
        for name in &names {
            let Some(base) = name.strip_suffix(".pack") else {
                continue;
            };
            let hashed = base
                .strip_prefix("pack-")
                .is_some_and(|hash| is_hex(hash, &[40, 64]));
            if !hashed || !names.contains(&format!("{base}.idx")) {
                continue;
            }
            // The pack goes last, so no large pack is left without its index.
            for extension in [".keep", ".promisor", ".rev", ".idx", ".pack"] {
                let file = format!("{base}{extension}");
                if names.contains(&file) {
                    link_object(&source.join(&file), &destination.join(&file))?;
                }
            }
        }
    }
    Ok(())
}

/// The LFS objects (`ab/cd/<sha256>`) a capture's clean filter stored.
fn lfs_objects(root: &Path) -> io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let children = |path: &Path| -> io::Result<Vec<String>> {
        match std::fs::read_dir(path) {
            Ok(entries) => entries
                .map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned()))
                .collect(),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                Ok(Vec::new())
            }
            Err(error) => Err(error),
        }
    };
    for first in children(root)?.into_iter().filter(|n| is_hex(n, &[2])) {
        for second in children(&root.join(&first))?
            .into_iter()
            .filter(|n| is_hex(n, &[2]))
        {
            let directory = root.join(&first).join(&second);
            for name in children(&directory)?
                .into_iter()
                .filter(|n| is_hex(n, &[64]))
            {
                found.push(Path::new(&first).join(&second).join(name));
            }
        }
    }
    Ok(found)
}

type CaptureFuture<'a> = Pin<Box<dyn Future<Output = Result<Option<CheckpointRange>>> + Send + 'a>>;
type Unit<'a> = Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;
type Saved<'a> = Pin<Box<dyn Future<Output = Result<Vec<SavedFolder>>> + Send + 'a>>;
type Restored<'a> = Pin<Box<dyn Future<Output = Result<Option<RestoredFiles>>> + Send + 'a>>;

/// What a capture's commands share.
struct Staging<'a> {
    cwd: &'a Path,
    /// What `config` said of what decides the blobs of unchanged files.
    config: &'a str,
    /// Environment of every command on the scratch index.
    env: Env,
    index: PathBuf,
    sparse: bool,
    workspace_ignored: bool,
    /// Fail when git cannot read a file, instead of leaving it out.
    whole: bool,
    /// How long `git add` may take.
    limit: Duration,
    /// How long a second try may take when git cannot add everything.
    recovery_limit: Duration,
}

/// What a capture writes, which goes when this is dropped, and where it belongs.
struct Store {
    id: String,
    index: PathBuf,
    shared: PathBuf,
    private: PathBuf,
    private_lfs: PathBuf,
    scratch: Scratch,
}

impl Store {
    async fn publish(&self, cwd: &Path) -> Result<()> {
        let (from, to) = (self.private.clone(), self.shared.clone());
        let published = blocking(move || publish_objects(&from, &to)).await;
        published.map_err(|source| storage(cwd, "publish", source))
    }
}

/// For a snapshot from which a restore is taken back: everything that the restore
/// can change has to be in it.
struct BeforeRestore {
    target: Option<String>,
}

/// What [`GitDriver::capture_alone`] found on its way.
struct Alone {
    range: Option<CheckpointRange>,
    top_level: Option<PathBuf>,
    /// Only for [`BeforeRestore`].
    ignored: HashSet<Vec<u8>>,
}

struct Previous {
    commit: String,
    tree: String,
    captured_at: String,
    head: String,
    message: String,
}

struct TurnStart {
    commit: String,
    tree: String,
    landed_on: String,
}

impl GitDriver {
    async fn git(&self, operation: &'static str, cwd: &Path, args: Vec<OsString>) -> Result<Done> {
        self.vcs.run(Invoke::new(operation, cwd, args)).await
    }

    async fn resolve_head_commit(&self, cwd: &Path) -> Result<Option<String>> {
        let done = self
            .vcs
            .run(
                Invoke::new(
                    "GitVcsDriver.checkpoints.resolveHeadCommit",
                    cwd,
                    ["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
                )
                .allow_failure(),
            )
            .await?;
        let commit = done.stdout.trim();
        Ok((done.exit_code == 0 && !commit.is_empty()).then(|| commit.to_owned()))
    }

    async fn has_head_commit(&self, cwd: &Path, env: &Env) -> Result<bool> {
        let done = self
            .vcs
            .run(
                Invoke::new(
                    "GitVcsDriver.checkpoints.hasHeadCommit",
                    cwd,
                    ["rev-parse", "--verify", "HEAD"],
                )
                .env(env)
                .allow_failure(),
            )
            .await?;
        Ok(done.exit_code == 0)
    }

    async fn resolve_checkpoint_commit(
        &self,
        cwd: &Path,
        checkpoint_ref: &str,
    ) -> Result<Option<String>> {
        const OPERATION: &str = "GitVcsDriver.checkpoints.resolveCheckpointCommit";
        let spec = format!("{checkpoint_ref}^{{commit}}");
        let done = self
            .vcs
            .run(
                Invoke::new(
                    OPERATION,
                    cwd,
                    ["rev-parse", "--verify", "--quiet", spec.as_str()],
                )
                .var("LC_ALL", "C")
                .allow_failure(),
            )
            .await?;
        // An absent ref exits 1 quietly; an unreadable object complains.
        if done.exit_code == 1
            && !crate::driver::has_stderr_line(&done.stderr, &["error:", "fatal:"])
        {
            return Ok(None);
        }
        if done.exit_code != 0 {
            return Err(Error::exit(
                OPERATION,
                "git rev-parse",
                cwd,
                done.exit_code,
                non_empty_or(done.stderr.trim(), "git rev-parse failed"),
            ));
        }
        let commit = done.stdout.trim();
        Ok((!commit.is_empty()).then(|| commit.to_owned()))
    }

    async fn git_common_dir(&self, cwd: &Path) -> Result<PathBuf> {
        let done = self
            .git(
                "GitVcsDriver.checkpoints.resolveGitCommonDir",
                cwd,
                args([&["rev-parse", "--git-common-dir"]]),
            )
            .await?;
        let common = strip_newline(&done.stdout);
        if Path::new(common).is_absolute() {
            return Ok(PathBuf::from(common));
        }
        let physical = crate::driver::real_path(cwd).await;
        Ok(resolve_path(&physical, common))
    }

    async fn capture_repository(&self, cwd: &Path) -> Result<Repo> {
        let done = self
            .vcs
            .run(
                Invoke::new(
                    CAPTURE,
                    cwd,
                    [
                        "rev-parse",
                        "--path-format=absolute",
                        "--git-common-dir",
                        "--git-path",
                        "index",
                        "--show-toplevel",
                        "--show-prefix",
                        "--verify",
                        "--quiet",
                        "HEAD",
                    ],
                )
                .allow_failure(),
            )
            .await?;
        let head_exists = done.exit_code == 0;
        let head_checked = head_exists || done.exit_code == 1;
        let lines: Vec<&str> = done.stdout.split('\n').collect();
        if head_checked
            && lines.len() == if head_exists { 6 } else { 5 }
            && lines.last() == Some(&"")
        {
            return Ok(Repo {
                common_dir: PathBuf::from(lines[0]),
                index_path: Some(PathBuf::from(lines[1])),
                top_level: Some(PathBuf::from(lines[2])),
                prefix: lines[3].to_owned(),
                head_exists,
                head: head_exists.then(|| lines[4].to_owned()),
            });
        }
        // Old git echoes --path-format, and a newline in a path spans lines.
        let common_dir = self.git_common_dir(cwd).await?;
        let prefix = self
            .git(CAPTURE, cwd, args([&["rev-parse", "--show-prefix"]]))
            .await?;
        Ok(Repo {
            common_dir,
            index_path: None,
            top_level: None,
            prefix: strip_newline(&prefix.stdout).to_owned(),
            head_exists: if head_checked {
                head_exists
            } else {
                self.has_head_commit(cwd, &Env::new()).await?
            },
            head: None,
        })
    }

    async fn head_moves(&self, cwd: &Path) -> Vec<HeadMove> {
        let limit = HEAD_MOVES_SCAN_LIMIT.to_string();
        let done = self
            .vcs
            .run(
                Invoke::new(
                    CAPTURE,
                    cwd,
                    [
                        "-c",
                        "log.showSignature=false",
                        "log",
                        "--walk-reflogs",
                        "-n",
                        &limit,
                        "--date=unix",
                        "--format=%H %gd %gs",
                        "HEAD",
                        "--",
                    ],
                )
                .allow_failure(),
            )
            .await;
        let Ok(done) = done else { return Vec::new() };
        if done.exit_code != 0 {
            return Vec::new();
        }
        done.stdout
            .split('\n')
            .filter_map(|line| {
                let (to, rest) = line.split_once(" HEAD@{")?;
                let (at, reason) = rest.split_once("} ")?;
                Some(HeadMove {
                    to: to.to_owned(),
                    at: at.to_owned(),
                    reason: reason.to_owned(),
                })
            })
            .collect()
    }

    /// HEAD's commit when the folder matches it exactly, else `None`.
    pub async fn resolve_clean_head(&self, cwd: &Path) -> Result<Option<String>> {
        let status = self
            .vcs
            .run(
                Invoke::new(
                    CLEAN_HEAD,
                    cwd,
                    [
                        "-c",
                        "core.fsmonitor=false",
                        "status",
                        "--porcelain=v2",
                        "--branch",
                        "--untracked-files=normal",
                        "--ignore-submodules=none",
                    ],
                )
                // A refreshing status takes the lock a user's command needs.
                .var("GIT_OPTIONAL_LOCKS", "0")
                .max_output(4_096),
            )
            .await?;
        if status.stdout_truncated {
            return Ok(None);
        }
        let mut lines = status.stdout.split('\n').filter(|line| !line.is_empty());
        if lines.clone().any(|line| !line.starts_with("# ")) {
            return Ok(None);
        }
        let Some(head) = lines
            .find_map(|line| line.strip_prefix("# branch.oid "))
            .filter(|head| {
                (40..=64).contains(&head.len()) && head.bytes().all(|b| b.is_ascii_hexdigit())
            })
        else {
            return Ok(None);
        };
        let mut flagged = false;
        let mut records = Records::default();
        let mut record = |record: &[u8]| {
            flagged |= record.first().is_some_and(|&tag| is_flagged_tag(tag));
        };
        let mut sink = |chunk: &[u8]| records.push(chunk, &mut record);
        self.vcs
            .run(
                Invoke::new(CLEAN_HEAD, cwd, ["ls-files", "-v", "-z"])
                    .max_output(1)
                    .on_stdout(&mut sink),
            )
            .await?;
        Ok((!flagged).then(|| head.to_owned()))
    }

    /// Snapshots a folder that was clean at `head`, without reading its files.
    /// `seen_at` is when it was seen clean, in epoch seconds, if not now.
    pub async fn capture_head_checkpoint(
        &self,
        cwd: &Path,
        checkpoint_ref: &str,
        head: &str,
        seen_at: Option<u64>,
    ) -> Result<()> {
        let moves = self.head_moves(cwd).await;
        let seen: Vec<&HeadMove> = moves
            .iter()
            .filter(|m| seen_at.is_none_or(|at| m.at.parse::<u64>().is_ok_and(|t| t <= at)))
            .collect();
        let mark = mark_of(&seen, Some(head));
        let tree = format!("{head}^{{tree}}");
        let message = checkpoint_message(checkpoint_ref, mark.as_deref());
        let mut commit = Invoke::new(
            CAPTURE,
            cwd,
            args([
                DURABLE_WRITE,
                &["commit-tree", &tree, "-p", head, "-m", &message],
            ]),
        );
        for (key, value) in IDENTITY {
            commit = commit.var(key, value);
        }
        if let Some(at) = seen_at {
            commit = commit.var("GIT_COMMITTER_DATE", format!("@{at} +0000"));
        }
        let commit = self.vcs.run(commit).await?;
        let update = args([
            DURABLE_WRITE,
            &["update-ref", checkpoint_ref, commit.stdout.trim()],
        ]);
        self.git(CAPTURE, cwd, update).await?;
        Ok(())
    }

    /// The refs below `refs/` whose names start with `prefix`.
    pub async fn list_checkpoint_refs(&self, cwd: &Path, prefix: &str) -> Result<Vec<String>> {
        let pattern = format!("{prefix}*");
        let command = args([&["for-each-ref", "--format=%(refname)", &pattern]]);
        let done = self.git(RESTORE, cwd, command).await?;
        Ok(done.stdout.lines().map(str::to_owned).collect())
    }

    /// Names the commit of the checkpoint `from` `to` too.
    pub async fn mark_checkpoint(&self, cwd: &Path, from: &str, to: &str) -> Result<()> {
        let update = args([DURABLE_WRITE, &["update-ref", to, from]]);
        self.git(RESTORE, cwd, update).await?;
        Ok(())
    }

    /// Gives the ref `from` the name `to`, in one step. `false` when it is not there.
    pub async fn rename_checkpoint_ref(&self, cwd: &Path, from: &str, to: &str) -> Result<bool> {
        let Some(commit) = self.resolve_checkpoint_commit(cwd, from).await? else {
            return Ok(false);
        };
        let input = format!("update {to}\0{commit}\0\0delete {from}\0{commit}\0");
        let rename = args([DURABLE_WRITE, &["update-ref", "--stdin", "-z"]]);
        let rename = Invoke::new(RESTORE, cwd, rename).stdin(input.as_bytes());
        self.vcs.run(rename).await?;
        Ok(true)
    }

    /// Names the commit of the checkpoint `from` `to` too, in the submodules that
    /// have it as well. One that is there stays.
    pub async fn keep_checkpoint(&self, cwd: &Path, from: &str, to: &str) -> Result<()> {
        let mut folders = vec![cwd.to_owned()];
        let submodules = self.list_submodules(cwd).await;
        folders.extend(submodules.or_else(ignore_unless_cancelled)?);
        for folder in folders {
            let commit = self.resolve_checkpoint_commit(&folder, from).await?;
            let there = self.has_checkpoint_ref(&folder, to).await?;
            if let (Some(commit), false) = (commit, there) {
                let update = args([DURABLE_WRITE, &["update-ref", to, &commit, ""]]);
                self.git(RESTORE, &folder, update).await?;
            }
        }
        Ok(())
    }

    pub async fn has_checkpoint_ref(&self, cwd: &Path, checkpoint_ref: &str) -> Result<bool> {
        Ok(self
            .resolve_checkpoint_commit(cwd, checkpoint_ref)
            .await?
            .is_some())
    }

    /// Names `from`'s commit `to` too, keeping an existing one. `false` when
    /// the source is absent or the folder has submodules.
    pub async fn copy_checkpoint_ref(&self, cwd: &Path, from: &str, to: &str) -> Result<bool> {
        let Some(commit) = self.resolve_checkpoint_commit(cwd, from).await? else {
            return Ok(false);
        };
        if !self.list_submodules(cwd).await?.is_empty() {
            return Ok(false);
        }
        // An empty old value creates the ref only if it is absent.
        let update = args([DURABLE_WRITE, &["update-ref", to, &commit, ""]]);
        match self.git(CAPTURE, cwd, update).await {
            Ok(_) => Ok(true),
            Err(error) if error.is_cancelled() => Err(error),
            Err(error) => match self.resolve_checkpoint_commit(cwd, to).await? {
                Some(_) => Ok(true),
                None => Err(error),
            },
        }
    }

    /// Names `commit`, a checkpoint that `checkpoint_ref` turned out to equal,
    /// `checkpoint_ref` too: it keeps the time at which the folder was like
    /// that. Not with submodules, which hold refs of the same name.
    pub async fn reuse_checkpoint(
        &self,
        cwd: &Path,
        checkpoint_ref: &str,
        commit: &str,
    ) -> Result<()> {
        if !self.list_submodules(cwd).await?.is_empty() {
            return Ok(());
        }
        let update = args([DURABLE_WRITE, &["update-ref", checkpoint_ref, commit]]);
        self.git(CAPTURE, cwd, update).await?;
        Ok(())
    }

    /// Deletes checkpoint refs here and in submodules.
    pub fn delete_checkpoint_refs<'a>(&'a self, cwd: &'a Path, refs: &'a [String]) -> Unit<'a> {
        Box::pin(async move {
            if refs.is_empty() {
                return Ok(());
            }
            let mut seen = HashSet::new();
            let unique: Vec<String> = refs
                .iter()
                .filter(|r| seen.insert(r.as_str()))
                .cloned()
                .collect();
            for chunk in unique.chunks(4_096) {
                let input: String = chunk.iter().map(|r| format!("delete {r}\0\0")).collect();
                let batch = self
                    .vcs
                    .run(
                        Invoke::new(DELETE, cwd, ["update-ref", "--stdin", "-z"])
                            .stdin(input.as_bytes())
                            .allow_failure(),
                    )
                    .await?;
                // A locked or invalid ref aborts the whole transaction.
                if batch.exit_code != 0 {
                    for name in chunk {
                        self.vcs
                            .run(
                                Invoke::new(DELETE, cwd, ["update-ref", "-d", name])
                                    .allow_failure(),
                            )
                            .await?;
                    }
                }
            }
            if !self.has_gitlinks(cwd).await? {
                return Ok(());
            }
            let submodules = match self.list_submodules(cwd).await {
                Ok(submodules) => submodules,
                Err(error) => {
                    ignore_unless_cancelled::<()>(error)?;
                    Vec::new()
                }
            };
            for submodule in submodules {
                self.delete_checkpoint_refs(&submodule, &unique).await?;
            }
            Ok(())
        })
    }
}

fn ignore_unless_cancelled<T: Default>(error: Error) -> Result<T> {
    if error.is_cancelled() {
        Err(error)
    } else {
        Ok(T::default())
    }
}

fn storage(cwd: &Path, stage: &'static str, source: io::Error) -> Error {
    Error::CheckpointStorage {
        operation: CAPTURE,
        cwd: cwd.to_owned(),
        stage,
        source,
    }
}

async fn create_private_directory(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    let path = path.to_owned();
    blocking(move || std::fs::DirBuilder::new().mode(0o700).create(path)).await
}

async fn recreate(cwd: &Path) -> Result<()> {
    tokio::fs::create_dir_all(cwd).await.map_err(|error| {
        Error::exit(
            RESTORE,
            "git restore",
            cwd,
            0,
            format!("Could not recreate the checkpoint workspace: {error}"),
        )
    })
}

async fn is_empty_directory(path: &Path) -> bool {
    match tokio::fs::read_dir(path).await {
        Ok(mut entries) => matches!(entries.next_entry().await, Ok(None)),
        Err(_) => false,
    }
}
