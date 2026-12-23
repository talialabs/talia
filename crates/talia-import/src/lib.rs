//! `talia import`: a copy of the home of an installed upstream app, for talia to
//! use while that app goes on. The app's home is only read, and may be in use.
//!
//! The copy starts no work by itself ([`park`]), and what both servers still
//! have in common afterwards (worktrees, the agents' own sessions) is written
//! down, for the features that must be careful with it ([`shared`]).

mod error;
mod files;
mod legacy;
mod park;
mod report;
mod settings;
mod shared;
mod sign_ins;
mod source;

use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Component, Path, PathBuf};

use talia_kernel::Env;
use talia_store::{HEAD, StateDir, Store};

pub use error::{Error, Result};
pub use legacy::{Converted, Error as LegacyError, LegacyImporter};
pub use park::Stopped;
pub use report::Report;
pub use shared::ImportFeature;
pub use sign_ins::SignIn;

use error::file;
use shared::Shared;
use source::Source;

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

/// Copies a home. Until all of it is done nothing in the target changes.
///
/// # Errors
///
/// When the source cannot be imported, the target cannot be used, or something
/// fails on the way. Then what was made so far is removed.
pub async fn import(import: Import, env: &Env, progress: Progress) -> Result<Report> {
    let now = env.now().to_string();
    let plan = tokio::task::spawn_blocking({
        let now = now.clone();
        move || Plan::make(&import, &now)
    });
    let plan = joined(plan.await)?;
    let made = plan.fill(env, now, &progress).await;
    let result = match made {
        Ok(made) => plan.put_in_place().map(|()| made),
        Err(error) => Err(error),
    };
    if result.is_err() {
        // The first error is the one to tell.
        let _ = fs::remove_dir_all(&plan.staging);
    }
    result
}

fn joined<T>(result: Result<T, tokio::task::JoinError>) -> T {
    match result {
        Ok(value) => value,
        Err(error) => std::panic::resume_unwind(error.into_panic()),
    }
}

struct Plan {
    source: Source,
    target: PathBuf,
    state: PathBuf,
    /// The new state folder while it is made, beside its place.
    staging: PathBuf,
    /// Where the state folder that is there now goes.
    backup: Option<PathBuf>,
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

fn megabytes(bytes: u64) -> String {
    format!("{} MB", bytes.div_ceil(1024 * 1024))
}

/// A copy of a first-generation database gets no free space back by itself,
/// and what the upgrade dropped, old pairing codes among it, is still in the
/// file. Upstream writes the copy anew too.
async fn give_back(store: &Store, progress: &Progress) -> Result<()> {
    if store.size().await?.needs_rewrite() {
        progress("Rewriting the copy to leave its free space out");
        store.rewrite().await?;
    }
    Ok(())
}

impl Plan {
    fn make(import: &Import, now: &str) -> Result<Self> {
        let source = Source::find(&import.from)?;
        let target = resolved(&import.to)?;
        if target.starts_with(source.home()) || source.home().starts_with(&target) {
            return Err(Error::Overlap(target));
        }
        source.migration()?;
        let state = target.join("userdata");
        let found = found_in(&target)?;
        if !import.replace && !found.is_empty() {
            return Err(Error::NotEmpty(target));
        }
        if talia_store::is_owner_lock_held(&StateDir::new(&state))? {
            return Err(Error::InUse(target));
        }
        fs::create_dir_all(&target).map_err(file("create", &target))?;
        // Migrating and stopping work rewrites part of the copy, and keeps the
        // old pages in the log until the end.
        let database = source.database_bytes();
        // The rewrite of a first-generation copy holds it twice more.
        let rewrite = if source.is_first_generation() {
            database * 2
        } else {
            0
        };
        let attachments = files::bytes_in(&source.state().join("attachments"));
        let needed = database + database / 2 + rewrite + attachments;
        let space = rustix::fs::statvfs(&target).map_err(|error| {
            file("read the free space at", &target)(std::io::Error::from(error))
        })?;
        let free = space.f_bavail.saturating_mul(space.f_frsize);
        if free < needed {
            return Err(Error::NoSpace {
                at: target,
                needed: megabytes(needed),
                free: megabytes(free),
            });
        }
        let stamp: String = { now.chars() }
            .filter(|c| c.is_ascii_digit() || *c == 'T')
            .take("20261222T010203".len())
            .collect();
        // Only the state moves: other servers' and talia's own worktrees below
        // the home are registered in their repositories under their paths.
        let backup = state
            .symlink_metadata()
            .is_ok()
            .then(|| target.join(format!("userdata.backup-{stamp}")));
        Ok(Self {
            staging: target.join(format!("{STAGING}{stamp}")),
            source,
            target,
            state,
            backup,
        })
    }

    async fn fill(&self, env: &Env, now: String, progress: &Progress) -> Result<Report> {
        fs::create_dir(&self.staging).map_err(file("create", &self.staging))?;
        fs::set_permissions(&self.staging, fs::Permissions::from_mode(0o700))
            .map_err(file("prepare", &self.staging))?;
        let state = StateDir::new(&self.staging);
        progress(&format!(
            "Copying the database ({})",
            megabytes(self.source.database_bytes())
        ));
        let from = tokio::task::block_in_place(|| self.source.copy(&state.database(), progress))?;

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
        let parked = self.park(&store, env, now).await;
        let sign_ins = sign_ins::read(&store, self.source.state()).await;
        let older = self.only_older(&store).await;
        let rewritten = match parked {
            Ok(_) => give_back(&store, progress).await,
            Err(_) => Ok(()),
        };
        store.close().await;
        let (shared, stopped, projects, counted) = parked?;
        let sign_ins = sign_ins?;
        rewritten?;
        shared.write(&self.staging)?;
        self.remove_lock()?;

        progress("Copying attachments and settings");
        let copied = tokio::task::block_in_place(|| {
            files::copy(self.source.home(), self.source.state(), &self.staging)
        })?;
        Ok(Report {
            source: self.source.home().to_owned(),
            target: self.target.clone(),
            backup: self.backup.clone(),
            migrations: (from, HEAD),
            projects,
            threads: counted.listed,
            unreadable_threads: counted.left_out,
            only_older: older.as_ref().map_or(0, |count| *count),
            older_unread: older.is_err(),
            attachments: copied.attachments,
            stopped,
            sign_ins,
            secrets: copied.settings.secrets,
            reset_settings: copied.settings.reset,
            unreadable_settings: copied.unreadable_settings,
            left_out: copied.left_out,
        })
    }

    async fn park(
        &self,
        store: &Store,
        env: &Env,
        now: String,
    ) -> Result<(Shared, Stopped, i64, legacy::Counted)> {
        let shared = Shared::read_from(store, self.source.home().to_owned(), now).await?;
        let stopped = park::stop_all(store, env).await?;
        let counts = store.read(|conn| -> Result<(i64, i64), talia_store::Error> {
            let count = |table: &str| {
                let sql = format!("SELECT COUNT(*) FROM {table} WHERE deleted_at IS NULL");
                conn.query_row(&sql, [], |row| row.get(0))
            };
            Ok((
                count("projection_projects")?,
                count("orchestration_v2_projection_threads")?,
            ))
        });
        let (projects, converted) = counts.await?;
        // Threads of the first generation are converted when the server first
        // starts on the copy, which leaves out what does not read.
        let mut threads = legacy::preview(store, env.now()).await?;
        threads.listed += converted;
        Ok((shared, stopped, projects, threads))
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

    fn put_in_place(&self) -> Result<()> {
        if let Some(backup) = &self.backup {
            fs::rename(&self.state, backup).map_err(file("move away", &self.state))?;
        }
        fs::rename(&self.staging, &self.state).map_err(|error| {
            if let Some(backup) = &self.backup {
                let _ = fs::rename(backup, &self.state);
            }
            file("put in place", &self.state)(error)
        })
    }
}
