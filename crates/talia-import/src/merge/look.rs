//! What an import would bring, read from the other app's database where it is.
//! Nothing is copied and nothing written.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;
use talia_store::rusqlite::{self, Connection, OptionalExtension as _};
use talia_store::{HEAD, StateDir, Store};

use super::journal;
use super::rows::{self, Holder, folder};
use crate::access::{self, Access};
use crate::error::{Error, Result};
use crate::files;
use crate::report::plain;
use crate::shared::Shared;
use crate::source::Source;
use crate::{antigravity, megabytes, settings, space};

const SCHEDULES: &str = "scheduled_tasks";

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
    /// Of them, those that would come, those that are here already, those that
    /// somebody deleted here, and those whose project was deleted here or there.
    pub threads_new: usize,
    pub threads_here: usize,
    pub threads_deleted_here: usize,
    pub threads_without_project: usize,
    pub messages: i64,
    /// Scheduled tasks that would come, by title. They come switched off.
    pub schedules: Vec<String>,
    pub file_bytes: u64,
    /// What a person signs in to, links or enters again afterwards.
    pub access: Access,
    pub accounts: Vec<String>,
    pub keys: Vec<String>,
    /// Those of them that come where the person lets the API keys come.
    pub api_keys: Vec<String>,
    /// When an import from there began that was cut off. This one goes on.
    pub cut_off: Option<String>,
    /// Why it cannot be done now.
    pub refused: Option<String>,
}

struct Thread {
    id: String,
    project: String,
    /// The one whose subagent it is, and the one that it goes on from.
    parent: Option<String>,
    begins_in: Option<String>,
}

struct Schedule {
    id: String,
    title: String,
    project: String,
    /// The one it writes to, if not to a new one each time.
    thread: Option<String>,
    created_at: String,
}

struct There {
    /// Id, title and folder.
    projects: Vec<(String, String, String)>,
    threads: Vec<Thread>,
    /// The sessions that its threads go on in.
    sessions: Vec<Holder>,
    messages: i64,
    schedules: Vec<Schedule>,
    access: Access,
}

fn has(conn: &Connection, table: &str) -> rusqlite::Result<bool> {
    let sql = "SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1";
    let found = conn.query_row(sql, [table], |_| Ok(())).optional()?;
    Ok(found.is_some())
}

/// Any database that can be imported: an old one has fewer tables.
fn there(conn: &Connection, now: &str) -> rusqlite::Result<There> {
    let mut found = There {
        projects: Vec::new(),
        threads: Vec::new(),
        sessions: Vec::new(),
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
                parent: row.get(2)?,
                begins_in: row.get(3)?,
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
            "SELECT thread_id, project_id,
                    CASE WHEN json_valid(payload_json)
                      AND payload_json ->> '$.lineage.relationshipToParent' = 'subagent'
                      THEN payload_json ->> '$.lineage.parentThreadId' END,
                    CASE WHEN json_valid(payload_json)
                      AND payload_json ->> '$.forkedFrom.type' = 'run'
                      THEN payload_json ->> '$.forkedFrom.threadId' END
             FROM orchestration_v2_projection_threads WHERE deleted_at IS NULL",
            "SELECT count(*) FROM orchestration_v2_projection_messages
             JOIN orchestration_v2_projection_threads AS thread USING (thread_id)
             WHERE thread.deleted_at IS NULL",
        )?;
        found.sessions = rows::sessions(conn, "main", false)?;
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
            &format!(
                "SELECT thread_id, project_id, NULL, NULL FROM projection_threads WHERE {old}"
            ),
            &format!(
                "SELECT count(*) FROM projection_thread_messages WHERE thread_id IN (
                   SELECT thread_id FROM projection_threads WHERE {old})"
            ),
        )?;
    }
    if has(conn, "scheduled_tasks")? {
        let mut statement = conn.prepare(
            "SELECT task_id, title, project_id, thread_id, created_at FROM scheduled_tasks
             ORDER BY title, task_id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(Schedule {
                id: row.get(0)?,
                title: row.get(1)?,
                project: row.get(2)?,
                thread: row.get(3)?,
                created_at: row.get(4)?,
            })
        })?;
        found.schedules = rows.collect::<rusqlite::Result<_>>()?;
    }
    if has(conn, "peer_environment_links")? {
        found.access.machines = access::machines(conn)?;
    }
    if has(conn, "auth_sessions")? {
        // Only a name for a person: columns that an old one lacks leave it out.
        found.access.devices = access::devices(conn, now).unwrap_or_default();
    }
    Ok(found)
}

/// The threads and projects here, and whether each was deleted.
struct Here {
    threads: BTreeMap<String, bool>,
    /// The sessions that threads here were made of.
    sessions: Vec<Holder>,
    schedules: HashSet<String>,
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
            let mut schedules = conn.prepare("SELECT task_id FROM scheduled_tasks")?;
            let schedules = schedules.query_map([], |row| row.get(0))?;
            let schedules = schedules.collect::<Result<_, _>>()?;
            Ok(Here {
                threads,
                sessions: rows::sessions(conn, "main", true)?,
                schedules,
                projects,
            })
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

/// Looks at `source` for the talia with `store` and `state`, which imported
/// `earlier`. `target` is its home.
pub(super) async fn look(
    source: &Source,
    store: &Store,
    earlier: Option<&Shared>,
    state: &Path,
    target: &Path,
    now: &str,
    api_keys: impl FnOnce(&Value, &Value) -> Vec<String>,
) -> Result<Look> {
    let here = here(store).await?;
    tokio::task::block_in_place(|| {
        let before = source.before()?;
        let there = source.read(|conn| there(conn, now))?;
        let settings = std::fs::read(source.state().join("settings.json")).unwrap_or_default();
        let mut settings: Value = talia_json::from_slice(&settings).unwrap_or_default();
        let access = Access {
            machines: there.access.machines,
            devices: there.access.devices,
            ..access::of_files(source.state(), &settings)
        };
        let mut accounts = settings::codex_accounts(&settings);
        accounts.extend(access.cursor_accounts.iter().cloned());
        let own = settings.clone();
        let keys = settings::separate(&mut settings).secrets;
        let api_keys = api_keys(&own, &settings);

        let nothing = Shared::default();
        let earlier = earlier.unwrap_or(&nothing);
        let joined = &earlier.projects;
        // Those there that threads can go to.
        let mut open = HashSet::new();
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
            if becomes != "deletedHere" {
                open.insert(id);
            }
            LookedAt {
                title,
                folder: root,
                becomes,
                threads,
            }
        };
        let projects: Vec<LookedAt> = there.projects.into_iter().map(project).collect();
        let mine = &here.threads;
        let state_of = |state: Option<bool>| {
            let is_so = move |thread: &&Thread| mine.get(&thread.id).copied() == state;
            there.threads.iter().filter(is_so)
        };
        let coming: Vec<(&str, Vec<&str>)> = { state_of(None) }
            .map(|thread| {
                let needs = thread.parent.iter().chain(&thread.begins_in);
                (&*thread.id, needs.map(String::as_str).collect())
            })
            .collect();
        let made_here = rows::made_of(&here.sessions, &there.sessions);
        let made_here = rows::without_needed(made_here, &coming);
        let made_here = |thread: &&Thread| made_here.contains(&thread.id);
        let as_session = state_of(None).filter(made_here).count();
        let comes = |thread: &&Thread| open.contains(&thread.project) && !made_here(thread);
        let new: HashSet<&str> = { state_of(None).filter(comes) }
            .map(|thread| &*thread.id)
            .collect();
        let all_came = earlier.unnoted(source.home());
        let is_to_come = |task: &&Schedule| {
            let is_open = match &task.thread {
                Some(id) => new.contains(id.as_str()) || mine.get(id) == Some(&false),
                None => true,
            };
            is_open
                && open.contains(&task.project)
                && !here.schedules.contains(&task.id)
                && !earlier.came.has(SCHEDULES, &task.id)
                && !all_came.is_some_and(|at| *task.created_at <= *at)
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
            threads: there.threads.len(),
            threads_new: new.len(),
            threads_here: state_of(Some(false)).count() + as_session,
            threads_deleted_here: state_of(Some(true)).count(),
            threads_without_project: state_of(None).count() - as_session - new.len(),
            messages: there.messages,
            schedules: { there.schedules.iter().filter(is_to_come) }
                .map(|task| task.title.clone())
                .collect(),
            file_bytes: written.files,
            access,
            accounts,
            keys,
            api_keys,
            cut_off: { journal::read(state).into_iter() }
                .find(|journal| journal.source == source.home())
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
        writeln!(f, "Threads that would come: {}.", self.threads_new)?;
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
        if self.threads_without_project > 0 {
            writeln!(
                f,
                "Left there, as their project was deleted: {}.",
                self.threads_without_project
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
