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
mod look;
mod port;
mod report;
mod rows;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use talia_app::{EnvironmentCapabilities, Need, Phase, Registry, ServerOptions, Want};
use talia_kernel::{
    AppImport, Env, EventSink, ProjectActions, Reads as _, RecordFilter, ScheduledTaskTools,
    SettingsTaken, SettingsWriter, Write, cause,
};
use talia_log::Log;
use talia_model::{EventBody, EventDraft, ProjectId, ThreadId};
use talia_reads::SqlReads;
use talia_store::rusqlite::{self, Connection};
use talia_store::{StateDir, Store};

pub(crate) use journal::replace;
pub use look::Look;
pub use report::{LeftOut, Merged};

use crate::error::{Error, Result, file, merge as failed};
use crate::shared::{Imported, Known, Shared};
use crate::source::Source;
use crate::steps;
use crate::{LegacyImporter, Making, Progress, Report, joined, resolved, space, stamp};
use journal::Journal;
use report::Counted;

/// The copy that threads are taken from, beside the state folder. `talia import`
/// removes what is left of its own copies, which have another name.
const STAGE: &str = "userdata.merging-";
/// For the definitions of workflows, which nothing runs there.
const WORKFLOWS: &str = "workflows-imported";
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
            .announce(&["appImport"]);
    }
    app.provides::<dyn AppImport>(Arc::new(port::Port::new(Arc::clone(&merger), usual)));
    app.provides::<Merger>(Arc::clone(&merger));
    // The copy of an import that ended with its server is as large as the other
    // home, and nobody might import again.
    app.on_start(Phase::Background, move |_stop| {
        let merger = Arc::clone(&merger);
        tokio::task::spawn_blocking(move || {
            let Ok(_turn) = merger.turn.try_lock() else {
                return;
            };
            if let Err(error) = remove_stages(merger.beside()) {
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

/// Removes what imports that were cut off left beside the state folder.
fn remove_stages(home: &Path) -> Result<()> {
    let entries = fs::read_dir(home).map_err(file("read", home))?;
    for entry in entries {
        let entry = entry.map_err(file("read", home))?;
        if entry.file_name().to_string_lossy().starts_with(STAGE) {
            let path = entry.path();
            fs::remove_dir_all(&path).map_err(file("remove", &path))?;
        }
    }
    Ok(())
}

/// How much `database` has of the threads `ids`.
fn counted(conn: &Connection, database: &str, ids: &str) -> rusqlite::Result<Counted> {
    let of = |table: &str| {
        let sql = format!(
            "SELECT count(*) FROM {database}.orchestration_v2_projection_{table}
             WHERE thread_id IN (SELECT value FROM json_each(?1))"
        );
        conn.query_row(&sql, [ids], |row| row.get::<_, i64>(0))
    };
    Ok(Counted {
        threads: of("threads")?,
        messages: of("messages")?,
        turns: of("runs")?,
        entries: of("turn_items")?,
    })
}

/// Whether a row could not be added because of one that is here.
fn is_conflict(error: &talia_store::Error) -> bool {
    matches!(error, talia_store::Error::Sqlite(error)
        if error.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation))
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
        let (known, store) = (self.imported.known(), self.parts.store.get());
        look::look(&source, store, &known, self.state(), self.beside(), &now).await
    }

    /// Imports from `from` what is not here yet. It goes on when the caller
    /// leaves.
    ///
    /// # Errors
    ///
    /// When it cannot begin, or something fails on the way. What came until then
    /// is whole, and the next import goes on after it.
    pub async fn merge(self: &Arc<Self>, from: PathBuf, progress: Progress) -> Result<Merged> {
        let merger = Arc::clone(self);
        joined(tokio::spawn(async move { merger.run(&from, &progress).await }).await)
    }

    async fn run(&self, from: &Path, progress: &Progress) -> Result<Merged> {
        let Ok(_turn) = self.turn.try_lock() else {
            return Err(Error::Importing(self.parts.options.get().base_dir.clone()));
        };
        let now = self.parts.env.get().now().to_string();
        let source = tokio::task::block_in_place(|| {
            remove_stages(self.beside())?;
            let source = self.source(from)?;
            let own = talia_store::database_bytes(&StateDir::new(self.state()));
            space::check(self.beside(), look::written(&source, own)?)?;
            Ok::<_, Error>(source)
        })?;
        let making = Making {
            staging: self.beside().join(format!("{STAGE}{}", stamp(&now))),
            source,
            target: self.parts.options.get().base_dir.clone(),
            named: self.parts.options.get().base_dir.clone(),
            state: self.state().to_owned(),
            is_stage: true,
        };
        let folder = making.staging.clone();
        let result = self.bring(making, now, progress).await;
        let detached = self.parts.store.get().exclusive(rows::detach).await;
        let removed = tokio::task::block_in_place(|| {
            fs::remove_dir_all(&folder).map_err(file("remove", &folder))
        });
        if result.is_ok() {
            detached?;
            removed?;
            Journal::remove(self.state())?;
        }
        // The first error is the one to tell.
        result
    }

    async fn bring(&self, making: Making, now: String, progress: &Progress) -> Result<Merged> {
        let (home, folder) = (making.source.home().to_owned(), making.staging.clone());
        let stage = self.stage(&making, now.clone(), progress).await?;

        progress("Copying talia's own database, as it is now");
        let before = Journal::read(self.state());
        let state = StateDir::new(self.state());
        let keep = before.as_ref().map(|journal| journal.backup.clone());
        let store = self.parts.store.get();
        let backup = store.copy_before_import(&state, &stamp(&now), keep).await?;
        let cut_off = before.is_some();
        let journal = before.clone().unwrap_or_else(|| Journal {
            source: home.clone(),
            started_at: now.clone(),
            backup: backup.clone(),
        });
        journal.write(self.state())?;

        let database = StateDir::new(&folder).database();
        { store.exclusive(move |conn| rows::attach(conn, &database)) }.await?;
        // First what keeps the features here from what both servers use.
        let known = self.imported.known();
        let threads = store.exclusive(rows::threads).await?;
        let new: HashSet<String> = { threads.iter() }
            .filter(|thread| thread.here.is_none())
            .map(|thread| thread.id.clone())
            .collect();
        let joined = known.projects();
        self.note(&known, stage.shared, new, joined.clone())?;

        progress("Moving attachments");
        let (attachments, workflows) = tokio::task::block_in_place(|| {
            let to = self.beside().join(WORKFLOWS);
            let copied = files::workflows(&home.join("workflows"), &to)?;
            let attachments = files::bring(&folder, self.state())?;
            Ok::<_, Error>((attachments, copied.then_some(to)))
        })?;

        progress("Bringing projects");
        let projects = { store.write(move |tx| rows::projects(tx, &joined)) }.await?;
        self.note_projects(&projects.ids)?;
        if let Some(actions) = self.parts.projects.get() {
            let ids: Vec<ProjectId> = { projects.added.iter().chain(&projects.joined) }
                .filter_map(|(id, _)| ProjectId::new(id.clone()).ok())
                .collect();
            let told = actions.arrived(&ids).await;
            told.map_err(failed("tell the apps of the projects"))?;
        }

        let threads = self.threads(threads, &projects, &stage.report, progress);
        let threads = threads.await?;

        progress("Bringing schedules and settings");
        let ids = projects.ids.clone();
        let tasks = store.write(move |tx| rows::rest(tx, &ids)).await?;
        if let Some(tools) = self.parts.tasks.get() {
            tools.arrived();
        }
        let settings = match self.parts.settings.get() {
            Some(settings) => { settings.take_in(&folder, &projects.ids).await }
                .map_err(|error| failed("take over the settings")(error).to_string()),
            None => Err("this talia has no settings".to_owned()),
        };
        let came = serde_json::json!(threads.came).to_string();
        let checked = store.exclusive(move |conn| {
            let there = counted(conn, "stage", &came)?;
            Ok::<_, talia_store::Error>((there, counted(conn, "main", &came)?))
        });
        let (there, here) = checked.await?;
        let ids = threads.came.clone();
        let twice = store.exclusive(move |conn| rows::twins(conn, &ids)).await?;

        let mut merged = told(stage.report, threads, projects, tasks, settings);
        merged.source = home;
        merged.went_on_after = cut_off.then_some(journal.started_at);
        merged.backup = backup;
        (merged.there, merged.here) = (there, here);
        merged.twice = twice;
        merged.attachments = attachments;
        merged.workflows = workflows;
        merged.report = self.state().join(format!("{REPORT}{}.txt", stamp(&now)));
        journal::replace(&merged.report, &format!("{merged:#}"))
            .map_err(file("write", &merged.report))?;
        Ok(merged)
    }

    /// Makes the copy ready: as talia knows it, with nothing at work in it.
    async fn stage(&self, making: &Making, now: String, progress: &Progress) -> Result<Stage> {
        let env = self.parts.env.get();
        let report = making.fill(env, now, progress).await?;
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
        let shared = match Known::load(&folder) {
            Known::These(shared) => *shared,
            Known::Nothing | Known::Everything => return Err(Error::NoDatabase(folder)),
        };
        Ok(Stage { report, shared })
    }

    /// Notes what both servers use, before the first row of it is here.
    fn note(
        &self,
        known: &Known,
        theirs: Shared,
        threads: HashSet<String>,
        projects: BTreeMap<String, String>,
    ) -> Result<()> {
        let mut shared = match known {
            Known::Nothing => theirs,
            Known::These(mine) => {
                let mut shared = Shared::clone(mine);
                shared.add(theirs, threads);
                shared
            }
            // All is taken to be shared already, and stays so.
            Known::Everything => return Ok(()),
        };
        shared.projects = projects;
        shared.write(self.state())?;
        self.imported.read_again();
        Ok(())
    }

    fn note_projects(&self, ids: &BTreeMap<String, String>) -> Result<()> {
        if let Known::These(shared) = &*self.imported.known() {
            let mut shared = Shared::clone(shared);
            let other = ids.iter().filter(|(there, here)| there != here);
            shared
                .projects
                .extend(other.map(|(there, here)| (there.clone(), here.clone())));
            shared.write(self.state())?;
            self.imported.read_again();
        }
        Ok(())
    }

    /// Why a thread that is not here does not come.
    fn refusal(
        &self,
        thread: &rows::Thread,
        projects: &rows::Projects,
        unreadable: &BTreeMap<&str, &str>,
        absent: &BTreeSet<String>,
    ) -> Option<String> {
        let of_parent = |parent: &String| absent.contains(parent);
        if let Some(records) = unreadable.get(thread.id.as_str()) {
            return Some(format!(
                "{records} cannot be read. The other app still has it"
            ));
        }
        if thread.parent.as_ref().is_some_and(of_parent) {
            return Some("the thread it worked for did not come".to_owned());
        }
        if projects.deleted_here.contains(&thread.project) {
            return Some("its project was deleted here".to_owned());
        }
        if !projects.ids.contains_key(&thread.project) {
            return Some("its project was deleted in the other app".to_owned());
        }
        None
    }

    async fn threads(
        &self,
        threads: Vec<rows::Thread>,
        projects: &rows::Projects,
        report: &Report,
        progress: &Progress,
    ) -> Result<Threads> {
        let unreadable: BTreeMap<&str, &str> = { report.unreadable.iter() }
            .map(|thread| (thread.id.as_str(), thread.records.as_str()))
            .collect();
        let mut done = Threads::default();
        for thread in &report.unreadable {
            // Those that the copy itself left out are not among `threads`.
            if thread.left_out {
                let why = format!(
                    "{} cannot be read. The other app still has it",
                    thread.records
                );
                done.left_out.push(left_out(&thread.title, why));
            }
        }
        // Threads there that are not here, for those that belong to them.
        let mut absent = BTreeSet::new();
        let total = threads.iter().filter(|one| one.here.is_none()).count();
        let mut nth = 0;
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
                    absent.insert(thread.id);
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
            let refusal = self.refusal(&thread, projects, &unreadable, &absent);
            let refusal = match (refusal, projects.ids.get(&thread.project)) {
                (None, Some(project)) => self.thread(&thread.id, project).await?,
                (refusal, _) => refusal,
            };
            match refusal {
                None => done.came.push(thread.id),
                Some(why) => {
                    absent.insert(thread.id);
                    done.left_out.push(left_out(thread.title, why));
                }
            }
        }
        Ok(done)
    }

    async fn went_on(&self, thread: &rows::Thread) -> Result<bool> {
        let since = match &*self.imported.known() {
            Known::These(shared) => shared.at(&thread.id).to_owned(),
            Known::Nothing | Known::Everything => return Ok(false),
        };
        let id = thread.id.clone();
        let store = self.parts.store.get();
        Ok({ store.exclusive(move |conn| rows::went_on(conn, &id, &since)) }.await?)
    }

    /// Brings one thread and tells the apps of it. Says why it could not come.
    async fn thread(&self, id: &str, project: &str) -> Result<Option<String>> {
        let store = self.parts.store.get();
        let (row, to) = (id.to_owned(), project.to_owned());
        match store.write(move |tx| rows::thread(tx, &row, &to)).await {
            Ok(()) => {}
            Err(error) if is_conflict(&error) => {
                tracing::warn!(thread = id, %error, "a thread was not imported");
                return Ok(Some(
                    "a record of it has the name of one that is here".to_owned(),
                ));
            }
            Err(error) => return Err(error.into()),
        }
        let what = "tell the apps of a thread";
        let id = { ThreadId::new(id.to_owned()) }.map_err(|error| failed(what)(cause(error)))?;
        let reads = SqlReads::new((**store).clone());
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
        Ok(None)
    }
}

/// The report, but for what [`Merger::bring`] knows itself.
fn told(
    mut report: Report,
    threads: Threads,
    projects: rows::Projects,
    tasks: rows::Tasks,
    settings: Result<SettingsTaken, String>,
) -> Merged {
    // The settings of a project are under its id here now.
    const OF_PROJECTS: &str = "projectSettingsOverrides.";
    for path in &mut report.secrets {
        let of_project = path.strip_prefix(OF_PROJECTS);
        let found = of_project.and_then(|rest| {
            { projects.ids.iter() }
                .find_map(|(there, here)| Some((here, rest.strip_prefix(there.as_str())?)))
        });
        if let Some((here, rest)) = found {
            *path = format!("{OF_PROJECTS}{here}{rest}");
        }
    }
    let settings_failed = settings.as_ref().err().cloned();
    let settings = settings.unwrap_or_default();
    let mut left = threads.left_out;
    let task = "a scheduled task whose project or thread is not here";
    left.extend({ tasks.left_out.iter() }.map(|title| left_out(title, task)));
    let not_copied = { report.not_copied.iter() }
        .chain(&report.antigravity.not_copied)
        .map(|(path, why)| left_out(path.to_string_lossy(), why));
    Merged {
        source: PathBuf::new(),
        went_on_after: None,
        backup: PathBuf::new(),
        steps: steps::steps(&report, &settings.kept, &tasks.came),
        report: PathBuf::new(),
        projects: projects.added.into_iter().map(|(_, title)| title).collect(),
        joined_projects: projects
            .joined
            .into_iter()
            .map(|(_, title)| title)
            .collect(),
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
        settings: settings.taken,
        settings_kept: settings.kept,
        keybindings: settings.keybindings_taken,
        keybindings_kept: settings.keybindings_kept,
        settings_failed,
        settings_not_taken: { report.reset_settings.iter() }
            .map(|(setting, why)| left_out(setting, *why))
            .collect(),
        not_known: { report.newer.iter() }
            .flat_map(|newer| newer.left_out.iter().map(ToString::to_string))
            .collect(),
        not_copied: not_copied.collect(),
    }
}
