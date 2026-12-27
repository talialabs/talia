//! `talia import`: a copy of the home of an installed upstream app, for talia to
//! use while that app goes on. The app's home is only read, and may be in use.
//!
//! The copy starts no work by itself ([`park`]), and what both servers still
//! have in common afterwards (worktrees, the agents' own sessions) is written
//! down, for the features that must be careful with it ([`shared`]).

mod access;
mod antigravity;
mod error;
mod files;
mod legacy;
mod merge;
mod newer;
mod no_project;
mod not_here;
mod park;
mod place;
mod report;
mod settings;
mod shared;
mod sign_ins;
mod source;
mod space;
mod steps;
mod unreadable;

use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use talia_kernel::Env;
use talia_store::{HEAD, OwnerLock, StateDir, Store};

pub use access::{Access, Machine};
pub use antigravity::Antigravity;
pub use error::{Error, Result};
pub use legacy::{Converted, Error as LegacyError, LegacyImporter};
pub use merge::{Allowed, LeftOut, Look, Merged, Merger, Parts};
pub use newer::Newer;
pub use not_here::Unrunnable;
pub use park::{MovedThread, Stopped, SwitchedOff};
pub use place::left_aside;
pub use report::Report;
pub use shared::ImportFeature;
pub use sign_ins::SignIn;
pub use space::{NoSpace, Shortage};
pub use steps::Step;
pub use unreadable::Unreadable;

use error::file;
use park::Parked;
use shared::Shared;
use source::{How, Source};

/// What to copy where. Both are homes: folders with a `userdata` in them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Import {
    pub from: PathBuf,
    pub to: PathBuf,
    /// Keep what is in `to` as a backup and import over it.
    pub replace: bool,
}

/// Hears what the import does next.
pub type Progress = Box<dyn Fn(&str) + Send + Sync>;

/// Copies a home. Until all of it is done no data in the target changes, and no
/// server can start on it: `userdata` is made where there is none, for its lock.
///
/// # Errors
///
/// When the source cannot be imported, the target cannot be used, or something
/// fails on the way. Then what was made so far is removed, the target's folder
/// too if it was not there before.
pub async fn import(import: Import, env: &Env, progress: Progress) -> Result<Report> {
    let now = env.now().to_string();
    let plan = tokio::task::spawn_blocking({
        let now = now.clone();
        move || Plan::make(&import, &now)
    });
    let mut plan = joined(plan.await)?;
    let making = &plan.making;
    progress(&making.needs.room(making.how).to_string());
    let made = making.fill(env, now, &progress).await;
    let result = made.and_then(|(mut report, _)| {
        let backup = plan.backup.as_deref();
        // Also what came into the folder while the import ran.
        report.backup = place::put(&making.staging, &making.state, backup, &plan.spare)?;
        Ok(report)
    });
    match result {
        Ok(_) => plan.claim.keep(),
        // The first error is the one to tell.
        Err(_) => {
            let _ = fs::remove_dir_all(&making.staging);
        }
    }
    result.map_err(Error::or_filled)
}

/// Whether an import into `home` is running: the lock it holds on that folder.
/// What a killed import left holds none.
#[must_use]
pub fn is_running(home: &Path) -> bool {
    // Shared, so that two that only ask do not take each other for an import.
    fs::File::open(home)
        .is_ok_and(|folder| matches!(folder.try_lock_shared(), Err(fs::TryLockError::WouldBlock)))
}

fn joined<T>(result: Result<T, tokio::task::JoinError>) -> T {
    match result {
        Ok(value) => value,
        Err(error) => std::panic::resume_unwind(error.into_panic()),
    }
}

/// The folders that were made for the target, the outermost first. Unless they
/// are kept, those that are still empty go again when this is dropped: an import
/// that did not happen must not leave a `~/.talia` that is in the way of what a
/// person does next.
struct Made(Vec<PathBuf>);

impl Made {
    /// `create_dir_all` that notes what was not there.
    fn folders(target: &Path) -> Result<Self> {
        let missing: Vec<&Path> = { target.ancestors() }
            .take_while(|folder| !folder.exists())
            .collect();
        let mut made = Self(Vec::new());
        for folder in missing.into_iter().rev() {
            match fs::create_dir(folder) {
                Ok(()) => made.0.push(folder.to_owned()),
                // Made by somebody else just now: not ours to remove.
                Err(error) if error.kind() == ErrorKind::AlreadyExists && folder.is_dir() => {}
                Err(error) => return Err(file("create", folder)(error)),
            }
        }
        Ok(made)
    }

    fn keep(&mut self) {
        self.0.clear();
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        // `remove_dir` takes only an empty folder.
        for folder in self.0.iter().rev() {
            if fs::remove_dir(folder).is_err() {
                break;
            }
        }
    }
}

/// The target, while the import works on it.
struct Claim {
    /// Removed, unless the import is kept, while the locks are still held.
    state: Option<MadeState>,
    made: Made,
    /// The lock a server holds on the data, so that none starts on it: one of
    /// another version of talia does not look for the lock below.
    _owner: Option<OwnerLock>,
    /// The lock of [`lock_target`].
    _lock: fs::File,
}

impl Claim {
    fn keep(&mut self) {
        self.state = None;
        self.made.keep();
    }

    /// Takes the owner lock of `state`, and makes the folder for it where there
    /// is none. Unless the import is kept, what was made for that goes again.
    fn own(&mut self, state: &Path, target: &Path) -> Result<()> {
        let folder = state.symlink_metadata().is_err();
        let lock = !StateDir::new(state).owner_lock().exists();
        if folder {
            fs::create_dir(state).map_err(file("create", state))?;
        }
        self.state = (folder || lock).then(|| MadeState {
            path: state.to_owned(),
            folder,
            lock,
        });
        match OwnerLock::acquire(&StateDir::new(state)) {
            Err(talia_store::Error::ServerAlreadyRunning(_)) => {
                // The lock file is the other's now.
                self.state = None;
                Err(Error::InUse(target.to_owned()))
            }
            owner => {
                self._owner = Some(owner?);
                Ok(())
            }
        }
    }
}

/// What was made to hold the owner lock of a target that had none.
struct MadeState {
    path: PathBuf,
    folder: bool,
    lock: bool,
}

/// The names of the owner lock and what a server keeps beside it.
pub(crate) const OWNER_FILES: &str = "server-owner";

impl Drop for Claim {
    fn drop(&mut self) {
        let Some(made) = self.state.take() else {
            return;
        };
        // A lock file that is not the one this import holds is somebody else's.
        let ours = self._owner.as_ref().is_some_and(OwnerLock::is_current);
        if made.lock
            && ours
            && let Ok(entries) = fs::read_dir(&made.path)
        {
            for entry in entries.flatten() {
                if entry.file_name().to_string_lossy().starts_with(OWNER_FILES) {
                    let path = entry.path();
                    let _ = fs::remove_file(&path).or_else(|_| fs::remove_dir_all(&path));
                }
            }
        }
        if made.folder {
            let _ = fs::remove_dir(&made.path);
        }
    }
}

/// Whether something is mounted on `folder`, which lies in `parent`.
fn is_mount(folder: &Path, parent: &Path) -> bool {
    // Also sees a bind mount of the same disk, and does not take a Btrfs
    // subvolume, which can be renamed, for a mount.
    #[cfg(target_os = "linux")]
    {
        use rustix::fs::{AtFlags, CWD, StatxAttributes, StatxFlags, statx};
        if let Ok(found) = statx(CWD, folder, AtFlags::SYMLINK_NOFOLLOW, StatxFlags::empty())
            && found
                .stx_attributes_mask
                .contains(StatxAttributes::MOUNT_ROOT)
        {
            return found.stx_attributes.contains(StatxAttributes::MOUNT_ROOT);
        }
    }
    let device = |path: &Path| fs::symlink_metadata(path).map(|found| found.dev());
    matches!((device(folder), device(parent)), (Ok(a), Ok(b)) if a != b)
}

/// Whether there are only folders in `folder`.
fn holds_no_file(folder: &Path) -> bool {
    fs::read_dir(folder).is_ok_and(|mut entries| {
        entries.all(|entry| {
            entry.is_ok_and(|entry| {
                entry.file_type().is_ok_and(|kind| kind.is_dir()) && holds_no_file(&entry.path())
            })
        })
    })
}

/// Whether `state` is a folder with no data in it: nothing but the owner lock
/// that a killed import left, and what a server that was turned away by it
/// makes before it asks for the lock.
fn is_unused(state: &Path) -> bool {
    state.symlink_metadata().is_ok_and(|found| found.is_dir())
        && fs::read_dir(state).is_ok_and(|mut entries| {
            entries.all(|entry| {
                entry.is_ok_and(|entry| {
                    let name = entry.file_name();
                    name.to_string_lossy().starts_with(OWNER_FILES)
                        || name == "logs"
                        || (entry.file_type().is_ok_and(|kind| kind.is_dir())
                            && holds_no_file(&entry.path()))
                })
            })
        })
}

struct Plan {
    claim: Claim,
    making: Making,
    /// Where the state folder that is there now goes.
    backup: Option<PathBuf>,
    /// Where it goes if there is something in it after all.
    spare: PathBuf,
}

/// A copy of a source that a talia can use, while it is made.
struct Making {
    source: Source,
    target: PathBuf,
    /// The target as it was named: a server names its folders so.
    named: PathBuf,
    /// The place of the copy, or of what goes from it into a talia in use.
    state: PathBuf,
    /// The new state folder while it is made, beside its place.
    staging: PathBuf,
    /// Its threads go into a talia in use ([`merge`]) and it is removed: each
    /// is read first, and its file may be larger than it has to be.
    is_stage: bool,
    needs: space::Needs,
    /// The way to copy the database that `needs` has room for.
    how: How,
}

/// The path with the links of the part that exists resolved.
fn resolved(path: &Path) -> Result<PathBuf> {
    let path = std::path::absolute(path).map_err(file("resolve", path))?;
    let mut missing = Vec::new();
    let mut existing = path.as_path();
    loop {
        match fs::canonicalize(existing) {
            Ok(found) => return Ok(missing.iter().rev().fold(found, |at, name| at.join(name))),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(file("resolve", &path)(error)),
        }
        match (existing.components().next_back(), existing.parent()) {
            (Some(Component::Normal(name)), Some(parent)) => {
                missing.push(name.to_owned());
                existing = parent;
            }
            _ => return Err(file("resolve", &path)(ErrorKind::InvalidInput.into())),
        }
    }
}

const STAGING: &str = "userdata.importing-";

/// What is in a folder, apart from what imports that were killed left there.
/// That is removed.
fn found_in(target: &Path) -> Result<Vec<OsString>> {
    let entries = match fs::read_dir(target) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(file("read", target)(error)),
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry.map_err(file("read", target))?;
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with(STAGING) {
            found.push(name);
            continue;
        }
        let path = entry.path();
        if talia_store::is_owner_lock_held(&StateDir::new(&path))? {
            return Err(Error::InUse(target.to_owned()));
        }
        fs::remove_dir_all(&path).map_err(file("remove", &path))?;
    }
    Ok(found)
}

/// A time in the name of a folder: `20261222T010203`.
fn stamp(now: &str) -> String {
    { now.chars() }
        .filter(|c| c.is_ascii_digit() || *c == 'T')
        .take("20261222T010203".len())
        .collect()
}

fn megabytes(bytes: u64) -> String {
    format!("{} MB", bytes.div_ceil(1024 * 1024))
}

/// `850 MB`, `12.3 GB`
fn size(bytes: u64) -> String {
    const MB: u64 = 1024 * 1024;
    match bytes.div_ceil(MB) {
        megabytes @ ..1024 => format!("{megabytes} MB"),
        megabytes => {
            let tenths = (megabytes * 10).div_ceil(1024);
            format!("{}.{} GB", tenths / 10, tenths % 10)
        }
    }
}

/// A copy of the pages of a database that gets no free space back by itself (that
/// of a first generation, or an old one) keeps what the upgrade dropped, old
/// pairing codes among it, in its file. So the copy is written anew, as upstream
/// writes it, into `into`; says whether it was.
async fn write_anew(store: &Store, into: &Path, progress: &Progress) -> Result<bool> {
    if !store.size().await?.needs_rewrite() {
        return Ok(false);
    }
    progress("Rewriting the copy to leave its free space out");
    store.rewrite_into(into.to_owned()).await?;
    Ok(true)
}

/// Held while an import works on a target: another one would take its half
/// made folder for one that a killed import left, and remove it. The lock is
/// the folder's own, so it leaves no file, and the system lets it go when the
/// process ends.
fn lock_target(target: &Path) -> Result<fs::File> {
    lock_target_waiting(target, || std::thread::sleep(Duration::from_millis(10)))
}

/// A server that starts asks for this lock and lets go at once (`is_running`):
/// about a quarter of a second of `pause`s is waited for that.
fn lock_target_waiting(target: &Path, mut pause: impl FnMut()) -> Result<fs::File> {
    let folder = fs::File::open(target).map_err(file("open", target))?;
    for _ in 0..25 {
        match folder.try_lock() {
            Ok(()) => return Ok(folder),
            Err(fs::TryLockError::WouldBlock) => pause(),
            Err(fs::TryLockError::Error(error)) => return Err(file("lock", target)(error)),
        }
    }
    Err(Error::Importing(target.to_owned()))
}

/// Puts the new file where the database is, which is closed.
fn take_place(new: &Path, database: &Path) -> Result<()> {
    // The log and its index belong to the old file: the new one has all of it.
    for suffix in ["-wal", "-shm"] {
        let mut beside = database.as_os_str().to_owned();
        beside.push(suffix);
        let beside = PathBuf::from(beside);
        match fs::remove_file(&beside) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                return Err(file("remove", &beside)(error));
            }
            _ => {}
        }
    }
    let written = fs::File::open(new).and_then(|new| new.sync_all());
    written.map_err(file("write", new))?;
    fs::rename(new, database).map_err(file("replace", database))
}

impl Plan {
    /// Also locks the data that is replaced: a server that starts meanwhile (a
    /// service does so by itself) would go on writing into the backup.
    fn make(import: &Import, now: &str) -> Result<Self> {
        let source = Source::find(&import.from)?;
        let target = resolved(&import.to)?;
        let named = std::path::absolute(&import.to).map_err(file("resolve", &import.to))?;
        if target.starts_with(source.home()) || source.home().starts_with(&target) {
            return Err(Error::Overlap(target));
        }
        let before = source.before()?;
        let state = target.join("userdata");
        let mut made = Made::folders(&target)?;
        let locked = lock_target(&target);
        if matches!(locked, Err(Error::Importing(_))) {
            // The folder is the other import's now, whoever made it.
            made.keep();
        }
        let mut claim = Claim {
            state: None,
            made,
            _owner: None,
            _lock: locked?,
        };
        let mut found = found_in(&target)?;
        // Said before anything else: `--replace` would not help against it.
        if talia_store::is_owner_lock_held(&StateDir::new(&state))? {
            return Err(Error::InUse(target));
        }
        if is_unused(&state) {
            found.retain(|name| name != "userdata");
        }
        // A server that was turned away leaves these empty beside `userdata`.
        found.retain(|name| {
            !(["caches", "worktrees"].iter().any(|made| name == made)
                && holds_no_file(&target.join(name)))
        });
        if !import.replace && !found.is_empty() {
            return Err(Error::NotEmpty(target));
        }
        // The last step renames it, which the system refuses for a mount.
        if is_mount(&state, &target) {
            return Err(Error::Mounted(state));
        }
        let files = files::bytes_in(&source.state().join("attachments"))
            + antigravity::bytes(source.state())?;
        let needs = space::Needs::of(&source, before, files, None, &target);
        let how = needs.how();
        space::check(&target, needs, how)?;
        let stamp = stamp(now);
        if state.is_dir() || state.symlink_metadata().is_err() {
            claim.own(&state, &target)?;
        }
        // Looked at again now that no server can write here.
        let there = !is_unused(&state) && state.symlink_metadata().is_ok();
        if there && !import.replace {
            return Err(Error::NotEmpty(target));
        }
        // Only the state moves: other servers' and talia's own worktrees below
        // the home are registered in their repositories under their paths.
        let spare = target.join(format!("userdata.backup-{stamp}"));
        let backup = there.then(|| spare.clone());
        let making = Making {
            staging: target.join(format!("{STAGING}{stamp}")),
            source,
            target,
            named,
            state,
            is_stage: false,
            needs,
            how,
        };
        Ok(Self {
            claim,
            making,
            backup,
            spare,
        })
    }
}

impl Making {
    /// Copies the database in the way there is room for, or in another one if this
    /// database cannot be copied so. That one may need more room, which is looked
    /// at again.
    fn copy(&self, database: &Path, progress: &Progress) -> Result<(u32, How)> {
        let mut how = self.how;
        loop {
            if let Some(found) = self.source.copy(how, database, progress)? {
                return Ok((found, how));
            }
            how = how
                .next()
                .ok_or_else(|| Error::NoDatabase(self.staging.clone()))?;
            space::check(&self.target, self.needs, how)?;
        }
    }

    /// Also answers how the database was copied.
    async fn fill(&self, env: &Env, now: String, progress: &Progress) -> Result<(Report, How)> {
        fs::create_dir(&self.staging).map_err(file("create", &self.staging))?;
        fs::set_permissions(&self.staging, fs::Permissions::from_mode(0o700))
            .map_err(file("prepare", &self.staging))?;
        let state = StateDir::new(&self.staging);
        progress(&format!(
            "Copying the database ({})",
            size(self.source.database_bytes())
        ));
        let (attachments, (from, how)) = tokio::task::block_in_place(|| {
            let attachments = files::attachments(self.source.state());
            let copied = self.copy(&state.database(), progress);
            copied.map(|copied| (attachments, copied))
        })?;

        let newer = if from > HEAD {
            progress("Leaving out of the copy what only the newer app knows");
            Some(tokio::task::block_in_place(|| {
                self.fit(&state.database(), from)
            })?)
        } else {
            None
        };
        let mut options = talia_store::Options::new(state.clone());
        options.progress = Box::new(|step| {
            tracing::info!(
                "database migration {} of {}: {}",
                step.current,
                step.total,
                step.name
            );
        });
        if from < HEAD {
            progress("Upgrading the copy");
        }
        let store = Store::open(options).await?;
        progress("Ending in the copy what was still running");
        let access = access::of_rows(&store, now.clone()).await;
        let read_all = self.is_stage || newer.is_some();
        let parked = self.park(&store, env, now, read_all).await;
        let sign_ins = sign_ins::read(&store, self.source.state()).await;
        let older = self.only_older(&store).await;
        let by_account = store.read(not_here::threads).await;
        let anew = self.staging.join("rewritten.sqlite");
        let rewritten = match (&parked, how) {
            (Err(_), _) => Ok(false),
            _ if self.is_stage => Ok(false),
            _ => write_anew(&store, &anew, progress).await,
        };
        store.close().await;
        let (mut shared, parked, (threads, old)) = parked?;
        let sign_ins = sign_ins?;
        let access = access?;
        let mut by_account = by_account?;
        by_account.retain(|[id, ..]| !old.left_out.contains(id));
        if rewritten? {
            take_place(&anew, &state.database())?;
        }
        if how == How::Anew && !self.is_stage {
            // What the upgrade dropped. What is free in a shared one takes no room.
            let shrink = || talia_store::shrink_copy(&state.database(), |_| Ok(()));
            tokio::task::block_in_place(shrink)?;
        }
        self.remove_lock()?;

        progress("Copying attachments, conversations and settings");
        let copied = tokio::task::block_in_place(|| {
            let source = &self.source;
            let (home, state) = (source.home(), source.state());
            let copied = files::copy(home, state, &self.staging, &self.state, &attachments)?;
            shared.came.files = merge::file_names(&self.staging)?;
            shared.write(&self.staging)?;
            Ok::<_, Error>(copied)
        })?;
        let access = access::Access {
            machines: access.machines,
            devices: access.devices,
            ..copied.access
        };
        let Parked {
            stopped,
            mut switched_off,
            projects,
            moves,
            unreadable,
        } = parked;
        let pull = &copied.settings.pull;
        switched_off.pulls_by_default = pull.by_default;
        switched_off.pulling = { projects.iter() }
            .filter(|project| pull.is_on(&project.id, project.pulls))
            .map(|project| project.title.clone())
            .collect();
        let report = Report {
            source: self.source.home().to_owned(),
            target: self.target.clone(),
            backup: None,
            migrations: (from, HEAD),
            newer,
            projects: projects.len(),
            threads: threads + old.listed,
            old_threads: old.listed,
            unreadable_old_threads: i64::try_from(old.left_out.len()).unwrap_or(i64::MAX),
            unreadable,
            moves_stopped: moves.under_way,
            moved_away: moves.done,
            only_older: older.as_ref().map_or(0, |count| *count),
            older_unread: older.is_err(),
            sign_ins,
            access,
            attachments: copied.attachments,
            stopped,
            switched_off,
            antigravity: copied.antigravity,
            not_copied: copied.not_copied,
            codex_accounts: copied.codex_accounts,
            secrets: copied.settings.secrets,
            reset_settings: copied.settings.reset,
            unknown_settings: copied.unknown_settings,
            unrunnable: not_here::unrunnable(by_account, &copied.accounts),
            accounts: copied.accounts,
            unreadable_settings: copied.unreadable_settings,
            left_out: copied.left_out,
        };
        Ok((report, how))
    }

    /// Also counts the threads: those a server shows, and those in the old format
    /// that it converts first.
    async fn park(
        &self,
        store: &Store,
        env: &Env,
        now: String,
        read_all: bool,
    ) -> Result<(Shared, Parked, (i64, legacy::Counted))> {
        let shared = Shared::read_from(store, self.source.home().to_owned(), now).await?;
        let parked = park::stop_all(store, env, read_all).await?;
        no_project::take_over(store, self.source.home(), &self.named).await?;
        // Threads of the first generation are converted when the server first
        // starts on the copy, which leaves out what does not read.
        let at = env.now();
        let threads = store.read(move |conn| -> Result<_, LegacyError> {
            let sql = "SELECT COUNT(*) FROM orchestration_v2_projection_threads
                 WHERE deleted_at IS NULL";
            let threads = conn.query_row(sql, [], |row| row.get::<_, i64>(0));
            let threads = threads.map_err(talia_store::Error::from)?;
            Ok((threads, legacy::unconverted(conn, at)?))
        });
        Ok((shared, parked, threads.await?))
    }

    /// Brings the copy of a newer database back to what talia knows.
    fn fit(&self, database: &Path, from: u32) -> Result<Newer> {
        let opened = talia_store::rusqlite::Connection::open(database);
        let mut conn = opened.map_err(talia_store::Error::from)?;
        newer::fit(&mut conn).map_err(|unfit| self.source.too_new(from, unfit))
    }

    /// The threads that only the older database of the source has.
    async fn only_older(&self, store: &Store) -> Result<i64> {
        let ids = tokio::task::block_in_place(|| self.source.older_threads())?;
        let unknown = store.read(move |conn| -> Result<i64, talia_store::Error> {
            let mut known = conn.prepare(
                "SELECT EXISTS (
                   SELECT 1 FROM orchestration_v2_projection_threads WHERE thread_id = ?1
                   UNION ALL
                   SELECT 1 FROM projection_threads WHERE thread_id = ?1)",
            )?;
            let mut unknown = 0;
            for id in ids {
                let found: bool = known.query_row([id], |row| row.get(0))?;
                unknown += i64::from(!found);
            }
            Ok(unknown)
        });
        Ok(unknown.await?)
    }

    /// The lock of the server that will use the copy is its own to make.
    fn remove_lock(&self) -> Result<()> {
        let entries = fs::read_dir(&self.staging).map_err(file("read", &self.staging))?;
        for entry in entries {
            let entry = entry.map_err(file("read", &self.staging))?;
            if !entry
                .file_name()
                .to_string_lossy()
                .starts_with("server-owner")
            {
                continue;
            }
            let path = entry.path();
            let removed = if path.is_dir() {
                fs::remove_dir_all(&path)
            } else {
                fs::remove_file(&path)
            };
            removed.map_err(file("remove", &path))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A claim that made `userdata` and its lock, and then somebody else's lock
    /// file where that one was.
    fn claim_with_a_foreign_lock(target: &Path) -> (Claim, PathBuf) {
        let state = target.join("userdata");
        let mut claim = Claim {
            state: None,
            made: Made(Vec::new()),
            _owner: None,
            _lock: lock_target(target).unwrap(),
        };
        claim.own(&state, target).unwrap();
        let lock = StateDir::new(&state).owner_lock();
        // Kept, so that the new file cannot be the old one's number.
        fs::rename(&lock, target.join("ours")).unwrap();
        fs::write(&lock, "").unwrap();
        (claim, lock)
    }

    #[test]
    fn a_lock_file_that_is_not_the_imports_stays() {
        for kept in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let (mut claim, lock) = claim_with_a_foreign_lock(dir.path());
            if kept {
                claim.keep();
            }
            drop(claim);
            assert!(lock.exists(), "kept: {kept}");
        }
    }

    #[test]
    fn a_server_that_only_asks_does_not_refuse_an_import() {
        let dir = tempfile::tempdir().unwrap();
        let mut asking = Some(fs::File::open(dir.path()).unwrap());
        asking.as_ref().unwrap().try_lock_shared().unwrap();
        lock_target_waiting(dir.path(), || drop(asking.take())).unwrap();

        let held = lock_target(dir.path()).unwrap();
        let mut waited = 0;
        let refused = lock_target_waiting(dir.path(), || waited += 1);
        assert!(matches!(refused, Err(Error::Importing(_))), "{refused:?}");
        assert_eq!(waited, 25);
        drop(held);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_mounted_folder_is_told_from_one_that_is_not() {
        assert!(is_mount(Path::new("/proc"), Path::new("/")));
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        assert!(!is_mount(&here.join("src"), here));
    }
}
