//! An import into a talia in use. Of the other app's home a copy is made ready
//! as for a new talia, and then what is not here yet goes from that copy into
//! this one, thread by thread. What is here is never changed or removed: the
//! same thread stays as it is here, a deleted one stays deleted, a setting that
//! somebody made here stays.
//!
//! The database is copied before the first row is written. Each thread is one
//! transaction, so that an import that is cut off leaves only whole ones, and
//! the next one goes on with the rest.

mod files;
mod journal;
mod keys;
mod look;
mod port;
mod report;
mod rows;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;
use talia_app::{EnvironmentCapabilities, Need, Phase, Registry, ServerOptions, Want};
use talia_kernel::{
    AppImport, Env, EventSink, KeysTaken, KeysToTake, OF_AN_OLD_IMPORT, ProjectActions, Reads as _,
    RecordFilter, ScheduledTaskTools, SettingsTaken, SettingsWriter, Write, cause,
};
use talia_log::Log;
use talia_model::{EventBody, EventDraft, ProjectId, ThreadId};
use talia_reads::SqlReads;
use talia_store::rusqlite::{self, Connection};
use talia_store::{StateDir, Store};

pub(crate) use files::{Names, names as file_names};
pub(crate) use journal::replace;
pub use keys::Allowed;
pub use look::Look;
pub use report::{LeftOut, Merged};
pub(crate) use rows::{Keys, no_keys, removable};

use crate::error::{Error, Result, file, merge as failed};
use crate::not_here::{ACCOUNTS, UNKNOWN_SETTING, in_words};
use crate::park::MovedThread;
use crate::shared::{Came, Imported, Known, Shared};
use crate::source::{How, Source};
use crate::steps::{self, Brought};
use crate::{LegacyImporter, Making, Progress, Report, joined, resolved, space, stamp};
use files::Noted;
use journal::Journal;
use report::Counted;

/// The copy that threads are taken from, beside the state folder and with its
/// name before this. `talia import` removes what is left of its own copies,
/// which have another name.
const STAGE: &str = ".merging-";
/// The log of talia's database is copied back before the next thread when it is
/// longer than this many bytes.
const LONG_LOG: u64 = 64 * 1024 * 1024;
/// What came of an import, in the state folder.
const REPORT: &str = "imported-";

/// Imports into the talia it is part of.
pub struct Merger {
    parts: Parts,
    imported: Arc<Imported>,
    /// One at a time.
    turn: tokio::sync::Mutex<()>,
}

/// What a [`Merger`] works with.
pub struct Parts {
    pub options: Need<ServerOptions>,
    pub store: Need<Store>,
    pub env: Need<Env>,
    pub sink: Need<dyn EventSink>,
    pub settings: Want<dyn SettingsWriter>,
    pub projects: Want<dyn ProjectActions>,
    pub tasks: Want<dyn ScheduledTaskTools>,
}

pub(crate) fn register(app: &mut Registry, imported: Arc<Imported>) {
    let parts = Parts {
        options: app.needs(),
        store: app.needs(),
        env: app.needs(),
        sink: app.needs(),
        settings: app.wants(),
        projects: app.wants(),
        tasks: app.wants(),
    };
    let usual = imported.usual();
    let merger = Arc::new(Merger::with(parts, imported));
    if usual.is_some() {
        app.slot::<EnvironmentCapabilities>()
            .announce(&["appImport", "appImportKeys"]);
    }
    let (port, allowed) = merger.port(usual);
    keys::register(app, allowed);
    app.provides::<dyn AppImport>(port);
    app.provides::<Merger>(Arc::clone(&merger));
    // The copy of an import that ended with its server is as large as the other
    // home, and nobody might import again.
    app.on_start(Phase::Background, move |_stop| {
        let merger = Arc::clone(&merger);
        tokio::task::spawn_blocking(move || {
            let Ok(_turn) = merger.turn.try_lock() else {
                return;
            };
            if let Err(error) = merger.remove_stages() {
                tracing::warn!(%error, "the copy of an import that was cut off is still there");
            }
        });
        async { Ok(()) }
    });
}

/// The copy of the other home while an import takes rows from it.
struct Stage {
    report: Report,
    shared: Shared,
}

/// What became of the threads.
#[derive(Default)]
struct Threads {
    came: Vec<String>,
    /// With the deleted ones that others begin in.
    brought: Vec<String>,
    here: usize,
    went_on: Vec<String>,
    left_out: Vec<LeftOut>,
}

fn left_out(title: impl Into<String>, why: impl Into<String>) -> LeftOut {
    LeftOut {
        title: title.into(),
        why: why.into(),
    }
}

/// How much the copy has of the threads `ids`, and how much of that is here:
/// somebody may have gone on with one of them already. Those that are deleted
/// are not counted as threads, but what they hold is.
fn counted(conn: &Connection, ids: &str) -> rusqlite::Result<(Counted, Counted)> {
    // One that somebody deleted here meanwhile is emptied, and misses nothing.
    let ids: String = conn.query_row(
        "SELECT json_group_array(value) FROM json_each(?1) WHERE value NOT IN (
           SELECT thread_id FROM main.orchestration_v2_projection_threads AS mine
           JOIN stage.orchestration_v2_projection_threads AS theirs USING (thread_id)
           WHERE mine.deleted_at IS NOT NULL AND theirs.deleted_at IS NULL)",
        [ids],
        |row| row.get(0),
    )?;
    let of = |table: &str, key: &str, which: &str| {
        let sql = format!(
            "SELECT count(*), count(mine.{key})
             FROM stage.orchestration_v2_projection_{table} AS theirs
             LEFT JOIN main.orchestration_v2_projection_{table} AS mine USING ({key})
             WHERE theirs.thread_id IN (SELECT value FROM json_each(?1)) AND {which}"
        );
        conn.query_row(&sql, [&ids], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        })
    };
    let threads = of("threads", "thread_id", "theirs.deleted_at IS NULL")?;
    let messages = of("messages", "message_id", "TRUE")?;
    let turns = of("runs", "run_id", "TRUE")?;
    let entries = of("turn_items", "turn_item_id", "TRUE")?;
    let all = |of: fn((i64, i64)) -> i64| Counted {
        threads: of(threads),
        messages: of(messages),
        turns: of(turns),
        entries: of(entries),
    };
    Ok((all(|(there, _)| there), all(|(_, here)| here)))
}

/// Why the rows of a thread do not go in with those that are here; `None` for
/// an error that is not about this thread.
fn conflict(error: &talia_store::Error) -> Option<&'static str> {
    use rusqlite::ffi::{SQLITE_CONSTRAINT_PRIMARYKEY, SQLITE_CONSTRAINT_UNIQUE};
    let talia_store::Error::Sqlite(rusqlite::Error::SqliteFailure(failure, words)) = error else {
        return None;
    };
    if failure.code != rusqlite::ErrorCode::ConstraintViolation {
        return None;
    }
    let is_taken =
        [SQLITE_CONSTRAINT_PRIMARYKEY, SQLITE_CONSTRAINT_UNIQUE].contains(&failure.extended_code);
    let of_session = words
        .as_deref()
        .is_some_and(|words| words.contains("_provider_threads."));
    Some(match (is_taken, of_session) {
        (true, true) => "the same session of its agent is in a thread here already",
        (true, false) => "a record of it has the name of one that is here",
        (false, _) => "its records do not fit into talia's database",
    })
}

/// Why threads do not come that nothing is known of yet but their rows.
struct Refusals<'a> {
    projects: &'a rows::Projects,
    unreadable: BTreeMap<&'a str, &'a str>,
    /// Old ones whose messages were not all converted.
    half: BTreeSet<String>,
    /// Those whose sessions are threads here already, and that no other one that
    /// comes needs: that one would not come either.
    made_here: HashSet<String>,
    /// Threads there that are not here afterwards, and whether somebody deleted
    /// them here.
    absent: HashMap<String, bool>,
}

impl<'a> Refusals<'a> {
    fn new(
        threads: &[rows::Thread],
        projects: &'a rows::Projects,
        report: &'a Report,
        half: BTreeSet<String>,
        made_here: HashSet<String>,
    ) -> Self {
        let does_not_come = |thread: &rows::Thread| {
            half.contains(&thread.id) || report.unreadable.iter().any(|one| one.id == thread.id)
        };
        let coming: Vec<(&str, Vec<&str>)> = { threads.iter() }
            .filter(|thread| thread.here.is_none() && !does_not_come(thread))
            .map(|thread| {
                let needs = { thread.parent.iter() }
                    .chain(&thread.begins_in)
                    .chain(&thread.begins_in_deleted);
                (&*thread.id, needs.map(String::as_str).collect())
            })
            .collect();
        let made_here = rows::without_needed(made_here, &coming);
        let mut refusals = Self {
            projects,
            unreadable: { report.unreadable.iter() }
                .map(|thread| (thread.id.as_str(), thread.records.as_str()))
                .collect(),
            half,
            made_here,
            absent: { report.unreadable.iter().filter(|thread| thread.left_out) }
                .map(|thread| (thread.id.clone(), false))
                .collect(),
        };
        let deleted = threads.iter().filter(|thread| thread.here == Some(true));
        refusals
            .absent
            .extend(deleted.map(|thread| (thread.id.clone(), true)));
        // One that does not come takes those along that need it, which may be
        // older than it.
        loop {
            let more: Vec<String> = { threads.iter() }
                .filter(|thread| thread.here.is_none())
                .filter(|thread| !refusals.absent.contains_key(&thread.id))
                .filter(|thread| refusals.of(thread).is_some())
                .map(|thread| thread.id.clone())
                .collect();
            if more.is_empty() {
                return refusals;
            }
            refusals
                .absent
                .extend(more.into_iter().map(|id| (id, false)));
        }
    }

    /// Why a thread that is not here does not come.
    fn of(&self, thread: &rows::Thread) -> Option<String> {
        if let Some(records) = self.unreadable.get(thread.id.as_str()) {
            return Some(unreadable(records));
        }
        let absent = |id: &String| self.absent.get(id);
        let why = if self.half.contains(&thread.id) {
            "its old transcript cannot be read. The other app still has it"
        } else if self.made_here.contains(&thread.id) {
            "it is here already, as a thread made of the same session of its agent. What was said \
             since comes with \"Import projects and their threads\""
        } else if thread.parent.as_ref().and_then(absent).is_some() {
            "the thread it worked for did not come"
        } else if self.projects.deleted_here.contains(&thread.project) {
            "its project was deleted here"
        } else if !self.projects.ids.contains_key(&thread.project) {
            "its project was deleted in the other app"
        } else {
            // One that does not read is as if deleted in the copy.
            let mut begins_in = thread.begins_in.iter().chain(&thread.begins_in_deleted);
            match begins_in.find_map(absent) {
                Some(true) => "it goes on from a thread that was deleted here",
                Some(false) => "it goes on from a thread that did not come",
                None if thread.begins_short => {
                    "it goes on from a turn that the thread here does not have"
                }
                None => return None,
            }
        };
        Some(why.to_owned())
    }
}

fn unreadable(records: &str) -> String {
    format!("{records} cannot be read. The other app still has it")
}

impl Merger {
    /// One that no server has.
    #[must_use]
    pub fn new(parts: Parts) -> Self {
        let imported = Arc::new(Imported::of(parts.options.clone()));
        Self::with(parts, imported)
    }

    fn with(parts: Parts, imported: Arc<Imported>) -> Self {
        Self {
            parts,
            imported,
            turn: tokio::sync::Mutex::default(),
        }
    }

    fn state(&self) -> &Path {
        &self.parts.options.get().state_dir
    }

    /// The folder with the state folder in it.
    fn beside(&self) -> &Path {
        let state = self.state();
        state.parent().unwrap_or(state)
    }

    /// The first words of the names of this talia's copies.
    fn stage_name(&self) -> String {
        let name = self.state().file_name().unwrap_or_default();
        format!("{}{STAGE}", name.to_string_lossy())
    }

    /// Removes what imports that were cut off left beside the state folder.
    fn remove_stages(&self) -> Result<()> {
        let (home, name) = (self.beside(), self.stage_name());
        let entries = fs::read_dir(home).map_err(file("read", home))?;
        for entry in entries {
            let entry = entry.map_err(file("read", home))?;
            if entry.file_name().to_string_lossy().starts_with(&name) {
                let path = entry.path();
                fs::remove_dir_all(&path).map_err(file("remove", &path))?;
            }
        }
        Ok(())
    }

    /// What earlier imports noted, as it is in the file now.
    fn earlier(&self) -> Result<Option<Shared>> {
        tokio::task::block_in_place(|| self.imported.read_again().earlier(self.state()))
    }

    fn importing(&self) -> Error {
        Error::Importing(self.parts.options.get().base_dir.clone())
    }

    fn source(&self, from: &Path) -> Result<Source> {
        let source = Source::find(from)?;
        let home = resolved(&self.parts.options.get().base_dir)?;
        if home.starts_with(source.home()) || source.home().starts_with(&home) {
            return Err(Error::Overlap(home));
        }
        Ok(source)
    }

    /// What an import from `from` would bring. Only reads.
    ///
    /// # Errors
    ///
    /// When there is nothing that can be imported.
    pub async fn look(&self, from: &Path) -> Result<Look> {
        let source = tokio::task::block_in_place(|| self.source(from))?;
        let now = self.parts.env.get().now().to_string();
        let store = self.parts.store.get();
        let (earlier, unreadable) = match self.earlier() {
            Ok(earlier) => (earlier, None),
            Err(error) => (None, Some(error)),
        };
        let api_keys = |settings: &Value, copy: &Value| {
            let ours = self.parts.settings.get();
            ours.map_or_else(Vec::new, |ours| ours.api_keys(settings, copy))
        };
        let looked = look::look(
            &source,
            store,
            earlier.as_ref(),
            self.state(),
            self.beside(),
            &now,
            api_keys,
        );
        let mut looked = looked.await?;
        let is_at_work = self.turn.try_lock().is_err();
        let refused = unreadable.or_else(|| is_at_work.then(|| self.importing()));
        looked.refused = refused.map(|error| error.to_string()).or(looked.refused);
        Ok(looked)
    }

    /// Imports from `from` what is not here yet. It goes on when the caller
    /// leaves.
    ///
    /// # Errors
    ///
    /// When it cannot begin, or something fails on the way. What came until then
    /// is whole, and the next import goes on after it.
    pub async fn merge(self: &Arc<Self>, from: PathBuf, progress: Progress) -> Result<Merged> {
        self.merge_with(from, None, progress).await
    }

    /// [`Self::merge`], and the API keys at the places `keys` come too, which a
    /// look named: only where a person said so.
    ///
    /// # Errors
    ///
    /// As [`Self::merge`].
    pub async fn merge_with(
        self: &Arc<Self>,
        from: PathBuf,
        keys: Option<Vec<String>>,
        progress: Progress,
    ) -> Result<Merged> {
        let merger = Arc::clone(self);
        let run = async move { merger.run(&from, keys, &progress).await };
        joined(tokio::spawn(run).await)
    }

    /// The import as the tool of an agent has it, with `usual` for the home of
    /// the other app, and who may let its API keys come.
    #[must_use]
    pub fn port(self: &Arc<Self>, usual: Option<PathBuf>) -> (Arc<dyn AppImport>, Arc<Allowed>) {
        let allowed = Arc::new(Allowed::default());
        let port = port::Port::new(Arc::clone(self), usual, Arc::clone(&allowed));
        (Arc::new(port), allowed)
    }

    async fn run(
        &self,
        from: &Path,
        keys: Option<Vec<String>>,
        progress: &Progress,
    ) -> Result<Merged> {
        let Ok(_turn) = self.turn.try_lock() else {
            return Err(self.importing());
        };
        let earlier = self.earlier()?;
        let now = self.parts.env.get().now().to_string();
        let (source, needs) = tokio::task::block_in_place(|| {
            self.remove_stages()?;
            let source = self.source(from)?;
            let needs = look::needs(&source, self.state(), self.beside())?;
            space::check(self.beside(), needs, needs.how())?;
            Ok::<_, Error>((source, needs))
        })?;
        let making = Making {
            staging: self.beside().join(self.stage_name() + &stamp(&now)),
            source,
            target: self.parts.options.get().base_dir.clone(),
            named: self.parts.options.get().base_dir.clone(),
            state: self.state().to_owned(),
            is_stage: true,
            needs,
            how: needs.how(),
        };
        let folder = making.staging.clone();
        let home = making.source.home().to_owned();
        let bring = self.bring(making, earlier, keys, now, progress);
        let result = bring.await;
        let detached = self.parts.store.get().exclusive(rows::detach).await;
        let removed = tokio::task::block_in_place(|| {
            fs::remove_dir_all(&folder).map_err(file("remove", &folder))
        });
        if result.is_ok() {
            detached?;
            removed?;
            let mut open = journal::read(self.state());
            open.retain(|journal| journal.source != home);
            journal::write(self.state(), &open)?;
        }
        // The first error is the one to tell.
        result.map_err(|error| match error.or_filled() {
            Error::Filled(why) => Error::FilledHere(why),
            other => other,
        })
    }

    async fn bring(
        &self,
        making: Making,
        earlier: Option<Shared>,
        keys: Option<Vec<String>>,
        now: String,
        progress: &Progress,
    ) -> Result<Merged> {
        let (home, folder) = (making.source.home().to_owned(), making.staging.clone());
        let mut stage = self.stage(&making, now.clone(), progress).await?;

        progress("Copying talia's own database, as it is now");
        let mut open = journal::read(self.state());
        let was_cut_off = !open.is_empty();
        let keep = open.iter().map(|journal| journal.backup.clone()).collect();
        let store = self.parts.store.get();
        let (state, at) = (StateDir::new(self.state()), stamp(&now));
        let copied = store.copy_before_import(&state, &at, keep).await?;
        let of_home = open.iter().find(|journal| journal.source == home);
        let went_on_after = of_home.map(|journal| journal.started_at.clone());
        // The one from before all of what comes from there.
        let backup = of_home.map_or(&copied, |journal| &journal.backup).clone();
        if of_home.is_none() {
            open.push(Journal {
                source: home.clone(),
                started_at: now.clone(),
                backup: copied,
            });
            journal::write(self.state(), &open)?;
        }

        let database = StateDir::new(&folder).database();
        { store.exclusive(move |conn| rows::attach(conn, &database)) }.await?;
        let untold = match was_cut_off {
            true => self.announce_untold(earlier.as_ref()).await?,
            false => Vec::new(),
        };
        // First what keeps the features here from what both servers use.
        let threads = store.exclusive(rows::threads).await?;
        let half = store.exclusive(rows::half_converted).await?;
        // What came once is here, whatever became of it there since.
        let unreadable = &mut stage.report.unreadable;
        let left: Vec<String> = { unreadable.iter().filter(|thread| thread.left_out) }
            .map(|thread| thread.id.clone())
            .collect();
        let kept = store.read(move |conn| rows::present(conn, &left)).await?;
        unreadable.retain(|thread| !(thread.left_out && kept.contains(&thread.id)));
        let new: HashSet<String> = { threads.iter() }
            .filter(|thread| thread.here.is_none())
            .flat_map(|thread| [&thread.id].into_iter().chain(&thread.begins_in_deleted))
            .cloned()
            .collect();
        let mut earlier = earlier.unwrap_or_default();
        let mut noted = Noted::default();
        if let Some(at) = earlier.unnoted(&home).map(str::to_owned) {
            let state = making.source.state();
            noted.here = tokio::task::block_in_place(|| files::older(&folder, state, &at))?;
            earlier.came.files.extend(noted.here.iter().cloned());
            earlier.came.rows = store.exclusive(move |conn| rows::older(conn, &at)).await?;
        }
        noted.before = std::mem::take(&mut earlier.came.files);
        self.note(stage.shared, new)?;

        progress("Moving attachments");
        let moved = tokio::task::block_in_place(|| {
            let from = home.join("workflows");
            let workflows = files::workflows(&from, &self.workflows(), &mut noted)?;
            let attachments = files::bring(&folder, self.state(), &mut noted)?;
            Ok::<_, Error>((attachments, workflows))
        });
        // Also those before one that could not be moved.
        self.change_note(|shared| shared.came.files.extend(noted.here))?;
        let (attachments, workflows) = moved?;

        progress("Bringing projects");
        let joined = earlier.projects;
        let plan = { store.exclusive(move |conn| rows::plan(conn, &joined)) }.await?;
        // Before the first of them is here, or its folder could be pulled now.
        let new: Vec<String> = plan.added.iter().map(|(id, _)| id.clone()).collect();
        let pulls_here = match self.parts.settings.get() {
            Some(settings) => match settings.hold_pulls(&new).await {
                Err(_) if new.is_empty() => false,
                held => held.map_err(failed("switch off the pulls of the new projects"))?,
            },
            None => false,
        };
        let projects = Arc::new(plan);
        let plan = Arc::clone(&projects);
        { store.write(move |tx| rows::projects(tx, &plan)) }.await?;
        self.change_note(|shared| {
            let other = projects.ids.iter().filter(|(there, here)| there != here);
            let other = other.map(|(there, here)| (there.clone(), here.clone()));
            shared.projects.extend(other);
        })?;
        if let Some(actions) = self.parts.projects.get() {
            let added = projects.added.iter().map(|(id, _)| id);
            let joined = projects.joined.iter().map(|(_, here, _)| here);
            // One that was cut off may have told nobody of those it brought.
            let earlier = projects.ids.values().filter(|_| was_cut_off);
            let ids: BTreeSet<&String> = added.chain(joined).chain(earlier).collect();
            let ids: Vec<ProjectId> = { ids.into_iter() }
                .filter_map(|id| ProjectId::new(id.clone()).ok())
                .collect();
            let told = actions.arrived(&ids).await;
            told.map_err(failed("tell the apps of the projects"))?;
        }

        let made_here = store.exclusive(rows::made_here).await?;
        let refusals = Refusals::new(&threads, &projects, &stage.report, half, made_here);
        let threads = self.threads(threads, refusals, &stage.report, progress);
        let mut threads = threads.await?;
        threads.here += kept.len();
        threads.left_out.extend(untold);

        progress("Bringing schedules and settings");
        let (ids, before) = (projects.ids.clone(), earlier.came.rows);
        let tasks = { store.write(move |tx| rows::rest(tx, &ids, &before)) }.await?;
        self.change_note(|shared| shared.came.rows.clone_from(&tasks.keys))?;
        if let Some(tools) = self.parts.tasks.get() {
            tools.arrived();
        }
        let before = &earlier.came.settings;
        // The copy has no keys: they are read where they are.
        let state = making.source.state();
        let places = keys.as_deref().filter(|places| !places.is_empty());
        let take = places.map(|places| KeysToTake { state, places });
        let settings = match self.parts.settings.get() {
            Some(settings) => { settings.take_in(&folder, &projects.ids, before, take).await }
                .map_err(|error| failed("take over the settings")(error).to_string()),
            None => Err("this talia has no settings".to_owned()),
        };
        if let Ok(settings) = &settings {
            self.change_note(|shared| {
                if settings.settings_failed.is_none() {
                    shared.came.settings.remove(OF_AN_OLD_IMPORT);
                }
                shared.came.settings.extend(settings.seen().cloned());
            })?;
        }
        let came = serde_json::json!(threads.brought).to_string();
        let checked =
            store.exclusive(move |conn| Ok::<_, talia_store::Error>(counted(conn, &came)?));
        let (there, here) = checked.await?;
        let ids = threads.came.clone();
        let twice = store.exclusive(move |conn| rows::twins(conn, &ids)).await?;

        let is_unread = stage.report.unreadable_settings;
        let mut merged = told(
            stage.report,
            threads,
            &projects,
            tasks,
            settings,
            pulls_here,
        );
        merged.source = home;
        merged.copies_keys = keys.is_some();
        // Of settings that are not even JSON nobody can say that they have none.
        if keys.is_some_and(|places| places.is_empty()) && !is_unread {
            merged.keys = Some(KeysTaken::default());
        }
        merged.went_on_after = went_on_after;
        merged.backup = backup;
        (merged.there, merged.here) = (there, here);
        merged.twice = twice;
        merged.attachments = attachments;
        merged.workflows = (workflows.copied > 0).then(|| self.workflows());
        let not_copied = workflows.not_copied.iter();
        let not_copied = not_copied.map(|(path, why)| left_out(path.to_string_lossy(), why));
        merged.not_copied.extend(not_copied);
        if { crate::files::USAGE.iter() }.any(|name| folder.join(name).exists()) {
            let why = "talia counts anew, from the agents' own files";
            merged
                .not_copied
                .push(left_out("the saved numbers of the Usage page", why));
        }
        merged.report = self.state().join(format!("{REPORT}{}.txt", stamp(&now)));
        journal::replace(&merged.report, &format!("{merged:#}"))
            .map_err(file("write", &merged.report))?;
        Ok(merged)
    }

    /// Where the definitions of workflows go.
    fn workflows(&self) -> PathBuf {
        self.beside().join(files::WORKFLOWS)
    }

    /// Makes the copy ready: as talia knows it, with nothing at work in it.
    async fn stage(&self, making: &Making, now: String, progress: &Progress) -> Result<Stage> {
        let env = self.parts.env.get();
        let (report, how) = making.fill(env, now, progress).await?;
        let folder = making.staging.clone();
        let store = Store::open(talia_store::Options::new(StateDir::new(&folder))).await?;
        let log: Arc<dyn EventSink> = Arc::new(Log::new(store.clone(), (**env).clone()));
        let legacy = LegacyImporter::new(
            Need::ready(Arc::new(store.clone())),
            Need::ready(log),
            Need::ready(Arc::clone(env)),
        );
        let converted = legacy.reconcile_shells().await;
        if converted.is_ok() {
            legacy.pending_transcripts().await;
        }
        store.close().await;
        converted?;
        // The rows that come need the room. In a shared copy these take none.
        if how != How::Shared {
            let database = StateDir::new(&folder).database();
            let shrink = || talia_store::shrink_copy(&database, rows::empty_logs);
            tokio::task::block_in_place(shrink)?;
        }
        let shared = match Known::load(&folder) {
            Known::These(shared) => *shared,
            Known::Nothing | Known::Everything => return Err(Error::NoDatabase(folder)),
        };
        Ok(Stage { report, shared })
    }

    /// Notes what both servers use, before the first row of it is here. `new` are
    /// the threads there that are not here.
    fn note(&self, mut theirs: Shared, new: HashSet<String>) -> Result<()> {
        theirs.came = Came::nothing_yet();
        if let Some(mut shared) = self.earlier()? {
            shared.add(theirs, new);
            shared.write(self.state())?;
        } else {
            theirs.threads = new;
            theirs.write(self.state())?;
        }
        self.imported.read_again();
        Ok(())
    }

    fn change_note(&self, change: impl FnOnce(&mut Shared)) -> Result<()> {
        let mut shared = self.earlier()?.unwrap_or_default();
        change(&mut shared);
        shared.write(self.state())?;
        self.imported.read_again();
        Ok(())
    }

    /// Brings the threads that nothing refuses, and says what became of each.
    async fn threads(
        &self,
        threads: Vec<rows::Thread>,
        mut refusals: Refusals<'_>,
        report: &Report,
        progress: &Progress,
    ) -> Result<Threads> {
        let mut done = Threads::default();
        // Those that the copy itself left out are not among `threads`.
        let left = report.unreadable.iter().filter(|thread| thread.left_out);
        done.left_out
            .extend(left.map(|thread| left_out(&thread.title, unreadable(&thread.records))));
        let total = threads.iter().filter(|one| one.here.is_none()).count();
        let ids = Arc::new(refusals.projects.ids.clone());
        let (mut nth, mut long_log) = (0, LONG_LOG);
        for thread in threads {
            match thread.here {
                Some(false) => {
                    done.here += 1;
                    if self.went_on(&thread).await? {
                        done.went_on.push(thread.title);
                    }
                    continue;
                }
                Some(true) => {
                    done.left_out
                        .push(left_out(thread.title, "it was deleted here"));
                    continue;
                }
                None => {}
            }
            nth += 1;
            if nth % 25 == 1 || total < 25 {
                progress(&format!("Bringing thread {nth} of {total}"));
            }
            let refusal = match (refusals.of(&thread), ids.get(&thread.project)) {
                (None, Some(project)) => match self.thread(&thread, project, &ids).await? {
                    Ok(brought) => {
                        let store = self.parts.store.get();
                        if !store.keep_log_short(long_log).await? {
                            // Somebody reads for long: not a wait for each thread.
                            long_log *= 2;
                        }
                        done.came.push(thread.id);
                        done.brought.extend(brought);
                        continue;
                    }
                    Err(why) => Some(why.to_owned()),
                },
                (refusal, _) => refusal,
            };
            refusals.absent.insert(thread.id, false);
            done.left_out
                .push(left_out(thread.title, refusal.unwrap_or_default()));
        }
        Ok(done)
    }

    async fn went_on(&self, thread: &rows::Thread) -> Result<bool> {
        let since = match &*self.imported.known() {
            Known::These(shared) => shared.since(&thread.id).map(str::to_owned),
            Known::Nothing | Known::Everything => None,
        };
        let id = thread.id.clone();
        let store = self.parts.store.get();
        Ok({ store.exclusive(move |conn| rows::went_on(conn, &id, since.as_deref())) }.await?)
    }

    /// Brings one thread and tells the apps of it. Answers with the ids of what
    /// came, or why it could not. `projects` has the id here of each project.
    async fn thread(
        &self,
        thread: &rows::Thread,
        project: &str,
        projects: &Arc<BTreeMap<String, String>>,
    ) -> Result<Result<Vec<String>, &'static str>> {
        let store = self.parts.store.get();
        let (row, to, projects) = (thread.clone(), project.to_owned(), Arc::clone(projects));
        let brought = store.write(move |tx| rows::thread(tx, &row, &to, &projects));
        let brought = match brought.await {
            Ok(brought) => brought,
            Err(error) => {
                let Some(why) = conflict(&error) else {
                    return Err(error.into());
                };
                tracing::warn!(thread = thread.id, %error, "a thread was not imported");
                return Ok(Err(why));
            }
        };
        self.announce(&thread.id).await?;
        Ok(Ok(brought))
    }

    /// Tells the apps of a thread whose rows are here.
    async fn announce(&self, id: &str) -> Result<()> {
        let what = "tell the apps of a thread";
        let id = { ThreadId::new(id.to_owned()) }.map_err(|error| failed(what)(cause(error)))?;
        let reads = SqlReads::new((**self.parts.store.get()).clone());
        let records = reads.thread_records(&id, &[], RecordFilter::default());
        let thread = { records.await }.map_err(|error| failed(what)(cause(error)))?;
        let thread = thread.thread;
        let at = thread.updated_at;
        let body = EventBody::ThreadCreated(Box::new(thread));
        let mut draft = EventDraft::new(id, at, body);
        // It keeps its place in the list.
        draft.cleanup = true;
        let write = Write {
            events: vec![draft.with_id(self.parts.env.get().event_id())],
            ..Write::default()
        };
        let written = self.parts.sink.get().write(write).await;
        written.map_err(|error| failed(what)(cause(error)))?;
        Ok(())
    }

    /// An import that was cut off between the rows of a thread and the word of
    /// it left one that no app shows.
    /// Answers with those that no app can be told of, which are no reason to
    /// bring no more.
    async fn announce_untold(&self, earlier: Option<&Shared>) -> Result<Vec<LeftOut>> {
        let came: Vec<String> = { earlier.into_iter() }
            .flat_map(|shared| shared.threads.iter().cloned())
            .collect();
        let store = self.parts.store.get();
        let untold = store.read(move |conn| rows::untold(conn, &came)).await?;
        let mut left = Vec::new();
        for (id, title) in untold {
            if let Err(error) = self.announce(&id).await {
                tracing::warn!(thread = id, %error, "the apps could not be told of a thread");
                let why = "its records are here, but the apps could not be told of it";
                left.push(left_out(title, why));
            }
        }
        Ok(left)
    }
}

/// The report, but for what [`Merger::bring`] knows itself.
fn told(
    mut report: Report,
    threads: Threads,
    projects: &rows::Projects,
    tasks: rows::Tasks,
    settings: Result<SettingsTaken, String>,
    pulls_here: bool,
) -> Merged {
    // The settings of a project are under its id here now.
    const OF_PROJECTS: &str = "projectSettingsOverrides.";
    let paths = report.secrets.iter_mut();
    for path in paths.chain(&mut report.unknown_settings) {
        let of_project = path.strip_prefix(OF_PROJECTS);
        let found = of_project.and_then(|rest| {
            { projects.ids.iter() }
                .find_map(|(there, here)| Some((here, rest.strip_prefix(there.as_str())?)))
        });
        if let Some((here, rest)) = found {
            *path = format!("{OF_PROJECTS}{here}{rest}");
        }
    }
    let (settings, settings_failed) = match settings {
        Ok(mut settings) => {
            let failed = settings.settings_failed.take();
            (settings, failed)
        }
        Err(error) => (SettingsTaken::default(), Some(error)),
    };
    let mut left = threads.left_out;
    let task = "a scheduled task whose project or thread is not here";
    left.extend({ tasks.left_out.iter() }.map(|title| left_out(title, task)));
    // The definitions of workflows are copied besides.
    let behind = report
        .left_out
        .iter()
        .filter(|(name, _)| *name != "workflows");
    let not_copied = { report.not_copied.iter() }
        .chain(&report.antigravity.not_copied)
        .map(|(path, why)| left_out(path.to_string_lossy(), why))
        .chain(behind.map(|(name, what)| left_out(*name, *what)));
    let new: HashSet<&String> = threads.came.iter().collect();
    let moved = |threads: &[MovedThread]| -> Vec<String> {
        { threads.iter().filter(|thread| new.contains(&thread.id)) }
            .map(|thread| format!("{} (to {})", thread.title, thread.label))
            .collect()
    };
    let titles: Vec<String> = { projects.added.iter() }
        .map(|(_, title)| title.clone())
        .collect();
    let mut settings_not_taken: Vec<LeftOut> = { report.reset_settings.iter() }
        .map(|(setting, why)| left_out(setting, *why))
        .collect();
    let unknown = report.unknown_settings.iter();
    settings_not_taken.extend(unknown.map(|setting| left_out(setting, UNKNOWN_SETTING)));
    if report.unreadable_settings {
        settings_not_taken.push(left_out("settings.json", "it is not valid JSON"));
    }
    let not_run = |path: &str| {
        let id = path.strip_prefix(ACCOUNTS)?.split('.').next()?;
        let account = report.accounts.get(id)?;
        let agent = account.missing.as_ref()?;
        Some(match &account.name {
            name if name == agent => name.clone(),
            name => format!("{name} ({agent})"),
        })
    };
    let accounts: BTreeSet<String> = { settings.taken.iter() }
        .filter_map(|path| not_run(path))
        .collect();
    let accounts_not_run = accounts.into_iter().collect();
    let settings_taken = { settings.taken.iter() }
        .filter(|path| not_run(path).is_none())
        .cloned()
        .collect();
    Merged {
        source: PathBuf::new(),
        went_on_after: None,
        backup: PathBuf::new(),
        steps: steps::steps(
            &report,
            &Brought {
                kept: &settings.kept,
                saved: &crate::settings::separate(&mut settings.here.0.clone()).secrets,
                tasks: &tasks.came,
                projects: &titles,
                pulls_here,
            },
        ),
        report: PathBuf::new(),
        projects: titles,
        joined_projects: { projects.joined.iter() }
            .map(|(.., title)| title.clone())
            .collect(),
        stopped: report.stopped.in_words(),
        moves_stopped: moved(&report.moves_stopped),
        moved_away: moved(&report.moved_away),
        unreadable_old_threads: report.unreadable_old_threads,
        only_older: (!report.older_unread).then_some(report.only_older),
        threads: threads.came.len(),
        threads_here: threads.here,
        went_on: threads.went_on,
        twice: Vec::new(),
        left_out: left,
        there: Counted::default(),
        here: Counted::default(),
        attachments: 0,
        schedules: tasks.came,
        workflows: None,
        settings: settings_taken,
        accounts_not_run,
        unrunnable: { report.unrunnable.iter() }
            .filter(|thread| new.contains(&thread.id))
            .cloned()
            .collect(),
        settings_kept: settings.kept,
        keybindings: settings.keybindings_taken,
        keybindings_kept: settings.keybindings_kept,
        settings_failed,
        keybindings_failed: settings.keybindings_failed,
        copies_keys: false,
        keys: settings.keys,
        settings_not_taken,
        not_known: { report.newer.iter() }
            .flat_map(|newer| newer.left_out.iter().filter_map(|name| in_words(name)))
            .map(str::to_owned)
            .collect(),
        not_copied: not_copied.collect(),
    }
}
