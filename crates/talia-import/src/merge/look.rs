//! What an import would bring, read from the other app's database where it is.
//! Nothing is copied and nothing written.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;
use talia_store::rusqlite::{self, Connection, OptionalExtension as _};
use talia_store::{HEAD, StateDir, Store};

use super::journal::Journal;
use super::rows::folder;
use crate::access::{self, Access};
use crate::error::{Error, Result};
use crate::files;
use crate::report::plain;
use crate::shared::Known;
use crate::source::Source;
use crate::{antigravity, megabytes, settings, space};

/// A project there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LookedAt {
    pub title: String,
    pub folder: String,
    /// `new`; `joins` one here on the same folder; `here` already; `deletedHere`.
    pub becomes: &'static str,
    pub threads: usize,
}

/// What would come.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Look {
    pub home: PathBuf,
    /// The other app is newer than this talia: what only it has stays there.
    pub is_newer: bool,
    pub projects: Vec<LookedAt>,
    pub threads: usize,
    /// Of them, those that are here already and those that somebody deleted
    /// here. Neither comes.
    pub threads_here: usize,
    pub threads_deleted_here: usize,
    pub messages: i64,
    /// Scheduled tasks, by title. They come switched off.
    pub schedules: Vec<String>,
    pub file_bytes: u64,
    /// What a person signs in to, links or enters again afterwards.
    pub access: Access,
    pub accounts: Vec<String>,
    pub keys: Vec<String>,
    /// When an import from there began that was cut off. This one goes on.
    pub cut_off: Option<String>,
    /// Why it cannot be done now.
    pub refused: Option<String>,
}

impl Look {
    pub fn new_threads(&self) -> usize {
        self.threads
            .saturating_sub(self.threads_here + self.threads_deleted_here)
    }
}

struct Thread {
    id: String,
    project: String,
}

struct There {
    /// Id, title and folder.
    projects: Vec<(String, String, String)>,
    threads: Vec<Thread>,
    messages: i64,
    schedules: Vec<String>,
    access: Access,
}

fn has(conn: &Connection, table: &str) -> rusqlite::Result<bool> {
    let sql = "SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1";
    let found = conn.query_row(sql, [table], |_| Ok(())).optional()?;
    Ok(found.is_some())
}

/// Any database that can be imported: an old one has fewer tables.
fn there(conn: &Connection, state: &Path, now: &str) -> rusqlite::Result<There> {
    let texts = |sql: &str| -> rusqlite::Result<Vec<String>> {
        let mut statement = conn.prepare(sql)?;
        let rows = statement.query_map([], |row| row.get(0))?;
        rows.collect()
    };
    let mut found = There {
        projects: Vec::new(),
        threads: Vec::new(),
        messages: 0,
        schedules: Vec::new(),
        access: Access::default(),
    };
    {
        let mut statement = conn.prepare(
            "SELECT project_id, title, workspace_root FROM projection_projects
             WHERE deleted_at IS NULL ORDER BY title, project_id",
        )?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        found.projects = rows.collect::<rusqlite::Result<_>>()?;
    }
    let mut add = |threads: &str, messages: &str| -> rusqlite::Result<()> {
        let mut statement = conn.prepare(threads)?;
        let rows = statement.query_map([], |row| {
            Ok(Thread {
                id: row.get(0)?,
                project: row.get(1)?,
            })
        })?;
        for thread in rows {
            found.threads.push(thread?);
        }
        found.messages += conn.query_row(messages, [], |row| row.get::<_, i64>(0))?;
        Ok(())
    };
    let is_second = has(conn, "orchestration_v2_projection_threads")?;
    if is_second {
        add(
            "SELECT thread_id, project_id FROM orchestration_v2_projection_threads
             WHERE deleted_at IS NULL",
            "SELECT count(*) FROM orchestration_v2_projection_messages
             JOIN orchestration_v2_projection_threads AS thread USING (thread_id)
             WHERE thread.deleted_at IS NULL",
        )?;
    }
    if has(conn, "projection_threads")? {
        // Those that were not converted yet.
        let old = match is_second {
            true => {
                "deleted_at IS NULL AND thread_id NOT IN (
                   SELECT thread_id FROM orchestration_v2_projection_threads)"
            }
            false => "deleted_at IS NULL",
        };
        add(
            &format!("SELECT thread_id, project_id FROM projection_threads WHERE {old}"),
            &format!(
                "SELECT count(*) FROM projection_thread_messages WHERE thread_id IN (
                   SELECT thread_id FROM projection_threads WHERE {old})"
            ),
        )?;
    }
    if has(conn, "scheduled_tasks")? {
        found.schedules = texts("SELECT title FROM scheduled_tasks ORDER BY title, task_id")?;
    }
    if has(conn, "peer_environment_links")? {
        found.access.machines = access::machines(conn)?;
    }
    if has(conn, "auth_sessions")? {
        // Only a name for a person: columns that an old one lacks leave it out.
        found.access.devices = access::devices(conn, now).unwrap_or_default();
    }
    let of_files = access::of_files(state);
    found.access.mcp_servers = of_files.mcp_servers;
    found.access.cursor_accounts = of_files.cursor_accounts;
    found.access.is_connected = of_files.is_connected;
    Ok(found)
}

/// The threads and projects here, and whether each was deleted.
struct Here {
    threads: BTreeMap<String, bool>,
    /// Id, folder, whether deleted.
    projects: Vec<(String, String, bool)>,
}

async fn here(store: &Store) -> Result<Here, talia_store::Error> {
    store
        .read(|conn| -> Result<Here, talia_store::Error> {
            let mut threads = conn.prepare(
                "SELECT thread_id, deleted_at IS NOT NULL FROM orchestration_v2_projection_threads",
            )?;
            let threads = threads.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            let threads = threads.collect::<Result<_, _>>()?;
            let mut projects = conn.prepare(
                "SELECT project_id, workspace_root, deleted_at IS NOT NULL FROM projection_projects",
            )?;
            let projects =
                projects.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
            let projects = projects.collect::<Result<_, _>>()?;
            Ok(Here { threads, projects })
        })
        .await
}

/// What the import needs on the disk, besides the copy of the other database.
pub(super) fn beside(own: u64, live: u64) -> u64 {
    // The rows are written with their indexes, through the log.
    own.saturating_add(live.saturating_mul(2))
}

/// Room for what [`Written`](space::Written) says about `source`.
pub(super) fn written(source: &Source, own: u64) -> Result<space::Written> {
    let before = source.before()?;
    let files =
        files::bytes_in(&source.state().join("attachments")) + antigravity::bytes(source.state())?;
    Ok(space::Written {
        database: source.database_bytes(),
        live: before.live_bytes,
        is_upgraded: before.migration != HEAD,
        is_written_anew: false,
        files,
        beside: beside(own, before.live_bytes),
    })
}

/// Looks at `source` for the talia with `store` and `state`. `target` is its home.
pub(super) async fn look(
    source: &Source,
    store: &Store,
    known: &Known,
    state: &Path,
    target: &Path,
    now: &str,
) -> Result<Look> {
    let here = here(store).await?;
    tokio::task::block_in_place(|| {
        let before = source.before()?;
        let there = source.read(|conn| there(conn, source.state(), now))?;
        let settings = std::fs::read(source.state().join("settings.json")).unwrap_or_default();
        let mut settings: Value = talia_json::from_slice(&settings).unwrap_or_default();
        let mut accounts = settings::codex_accounts(&settings);
        accounts.extend(there.access.cursor_accounts.iter().cloned());
        let keys = settings::separate(&mut settings).secrets;

        let joined = known.projects();
        let project = |(id, title, root): (String, String, String)| {
            let threads = { there.threads.iter() }
                .filter(|thread| thread.project == id)
                .count();
            let mine = joined.get(&id).unwrap_or(&id);
            let same = here.projects.iter().find(|(id, ..)| id == mine);
            let place = folder(&root);
            let on_folder =
                || { here.projects.iter() }.any(|(_, r, gone)| !gone && folder(r) == place);
            let becomes = match same {
                Some((.., false)) => "here",
                Some((.., true)) => "deletedHere",
                None if joined.contains_key(&id) => "deletedHere",
                None if on_folder() => "joins",
                None => "new",
            };
            LookedAt {
                title,
                folder: root,
                becomes,
                threads,
            }
        };
        let projects: Vec<LookedAt> = there.projects.into_iter().map(project).collect();
        let ids: HashSet<&str> = there.threads.iter().map(|thread| &*thread.id).collect();
        let state_of = |deleted: bool| {
            { ids.iter() }
                .filter(|id| here.threads.get(**id) == Some(&deleted))
                .count()
        };
        let written = written(source, talia_store::database_bytes(&StateDir::new(state)))?;
        let refused = match space::check(target, written) {
            Ok(()) => None,
            Err(error @ Error::NoSpace(_)) => Some(error.to_string()),
            Err(error) => return Err(error),
        };
        Ok(Look {
            home: source.home().to_owned(),
            is_newer: before.migration > HEAD,
            threads: ids.len(),
            threads_here: state_of(false),
            threads_deleted_here: state_of(true),
            messages: there.messages,
            schedules: there.schedules,
            file_bytes: written.files,
            access: there.access,
            accounts,
            keys,
            cut_off: Journal::read(state)
                .filter(|journal| journal.source == source.home())
                .map(|journal| journal.started_at),
            refused,
            projects,
        })
    })
}

impl fmt::Display for Look {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "{} has {} projects, {} threads with {} messages, and {} of files.",
            self.home.display(),
            self.projects.len(),
            self.threads,
            self.messages,
            megabytes(self.file_bytes),
        )?;
        if let Some(cut_off) = &self.cut_off {
            writeln!(
                f,
                "An import from there that began at {cut_off} was cut off. This one goes on with \
                 what it did not get to."
            )?;
        }
        if self.is_newer {
            writeln!(
                f,
                "The other app is newer than this talia. What only the newer app has stays there."
            )?;
        }
        writeln!(f, "Threads that would come: {}.", self.new_threads())?;
        if self.threads_here > 0 {
            writeln!(
                f,
                "Here already, and left as they are: {}.",
                self.threads_here
            )?;
        }
        if self.threads_deleted_here > 0 {
            writeln!(
                f,
                "Deleted here, and not brought back: {}.",
                self.threads_deleted_here
            )?;
        }
        for (becomes, what) in [
            ("new", "New projects:"),
            (
                "joins",
                "Projects that join the one here on the same folder:",
            ),
            ("here", "Projects that are here already:"),
            (
                "deletedHere",
                "Projects that were deleted here. Their threads do not come:",
            ),
        ] {
            let of_these = self.projects.iter().filter(|one| one.becomes == becomes);
            for (nth, project) in of_these.enumerate() {
                if nth == 0 {
                    writeln!(f, "{what}")?;
                }
                let (title, folder) = (plain(&project.title), plain(&project.folder));
                writeln!(f, "  {title}, {folder}: {} threads", project.threads)?;
            }
        }
        if let Some(refused) = &self.refused {
            writeln!(f, "It cannot be done now: {refused}")?;
        }
        Ok(())
    }
}
