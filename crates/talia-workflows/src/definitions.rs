//! The definition files: which are loaded, what is wrong with them, and what
//! runs meanwhile. Upstream: `workflows/WorkflowRuntime.ts`, `make`.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::io;
use std::sync::Arc;
use std::time::Duration;

use indexmap::IndexMap;
use serde::Deserialize;
use serde_json::{Map, Number, Value};
use talia_contracts_rpc::{
    Number as Wire, WorkflowDefinitionChangeResult, WorkflowDefinitionFile,
    WorkflowDefinitionFiles, WorkflowDefinitionProblem,
};
use talia_prims::collate::locale_compare;
use talia_store::{Query as _, Store};
use tokio::sync::watch;

use crate::exec::{Folder, is_definition_name};
use crate::host::Host;

/// The name of the cleanup step, and how often it is tried.
pub(crate) const END_STEP: &str = "onEnd";
pub(crate) const END_TRIES: i64 = 5;

const NAMING: &str = "Name the file with letters, digits, dashes, underscores and dots, ending in .ts: for example release.ts.";

/// Longer than the host's own deadline for a file that never finishes loading.
const LOAD_LIMIT: Duration = Duration::from_secs(30);

/// One `T3.workflow(…)` as the host read it.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Definition {
    pub(crate) name: String,
    pub(crate) version: Number,
    #[serde(default)]
    pub(crate) resume_after_ms: Vec<f64>,
    #[serde(default)]
    pub(crate) on_end: bool,
    #[serde(default)]
    pub(crate) asks: Vec<(String, String)>,
    #[serde(default)]
    pub(crate) triggers: Vec<Trigger>,
    /// The load it came from, which the host runs it by.
    #[serde(skip)]
    pub(crate) load: u64,
    /// What its file and that file's imports said, which a second load of the
    /// same text does not change.
    #[serde(skip)]
    pub(crate) revision: u64,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Trigger {
    pub(crate) kind: String,
    /// A webhook trigger's name.
    #[serde(default)]
    pub(crate) name: Option<String>,
    /// In words, as the page lists it.
    pub(crate) text: String,
    /// The same for every spelling of one trigger, and across restarts; a
    /// webhook has none.
    #[serde(default)]
    pub(crate) id: Option<String>,
    /// A time trigger's `ScheduledTaskSchedule`.
    #[serde(default)]
    pub(crate) schedule: Option<Value>,
    /// What an `opened` trigger watches: a project by path or id, and which of
    /// its issues or pull requests.
    #[serde(default)]
    pub(crate) project: Option<String>,
    #[serde(default)]
    pub(crate) labels: Option<Vec<String>>,
    #[serde(default)]
    pub(crate) query: Option<String>,
}

impl Definition {
    /// `name@version`, the one name of a body.
    pub(crate) fn tag(&self) -> String {
        tag(&self.name, &self.version)
    }
}

pub(crate) fn tag(name: &str, version: &Number) -> String {
    format!(
        "{name}@{}",
        talia_json::stringify(&Value::Number(version.clone()))
    )
}

/// What the page asks again about when it changes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct State {
    pub(crate) revision: u64,
    pub(crate) problem: Option<String>,
}

/// What runs now.
#[derive(Clone, Debug, Default)]
pub(crate) struct Registered {
    /// In the order of the files, then of each file.
    pub(crate) definitions: Arc<Vec<Definition>>,
    /// No file defines anything and no run is kept: there is no engine.
    pub(crate) disabled: bool,
    /// The files have been taken in at least once.
    pub(crate) loaded: bool,
}

impl Registered {
    /// The newest version of `name`.
    pub(crate) fn latest(&self, name: &str) -> Option<&Definition> {
        self.definitions
            .iter()
            .filter(|definition| definition.name == name)
            .max_by(|a, b| number(&a.version).total_cmp(&number(&b.version)))
    }

    pub(crate) fn get(&self, tag: &str) -> Option<&Definition> {
        self.definitions
            .iter()
            .find(|definition| definition.tag() == tag)
    }
}

pub(crate) fn number(value: &Number) -> f64 {
    value.as_f64().unwrap_or_default()
}

type Loaded = Arc<[Definition]>;

struct Problem {
    message: String,
    file: Option<String>,
    line: Option<u64>,
}

impl Problem {
    fn of(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            file: None,
            line: None,
        }
    }

    fn in_file(mut self, name: &str) -> Self {
        self.file = Some(name.to_owned());
        self
    }

    fn told(&self) -> String {
        match &self.file {
            Some(file) => format!("{file}: {}", self.message),
            None => self.message.clone(),
        }
    }

    fn wire(&self) -> WorkflowDefinitionProblem {
        WorkflowDefinitionProblem {
            message: self.message.clone(),
            file: self.file.clone().map(Some),
            line: self.line.map(|line| Some(wire_number(line))),
        }
    }
}

/// What the host says of one file.
#[derive(Deserialize)]
struct Answer {
    definitions: Option<Vec<Definition>>,
    problem: Option<AnswerProblem>,
    #[serde(default)]
    imports: Vec<String>,
}

#[derive(Deserialize)]
struct AnswerProblem {
    message: String,
    line: Option<u64>,
}

struct Load {
    definitions: Result<Loaded, Problem>,
    helpers: Vec<String>,
    /// The host could not be asked, so the same file is tried again.
    unasked: bool,
}

/// A problem that stands between files, with the files that could be its cause.
struct Between {
    message: String,
    files: Vec<String>,
    clash: bool,
}

#[derive(Default)]
struct Files {
    /// Each file and its local imports as last looked at.
    seen: HashMap<String, String>,
    helpers: HashMap<String, Vec<String>>,
    /// The last version of each file that loaded and was taken.
    good: IndexMap<String, Loaded>,
    /// Files that loaded or went away since, until the change is taken.
    pending: IndexMap<String, Option<Loaded>>,
    broken: IndexMap<String, Problem>,
    /// Files whose change clashes with another or drops what a run needs.
    held: IndexMap<String, Vec<Problem>>,
    between: Vec<Problem>,
    misnamed: Vec<Problem>,
    /// Why nothing can be run: no Node.js, or too old a one.
    runtime: Option<Problem>,
    loads: u64,
    /// The host process everything was last loaded into anew.
    host: u64,
}

pub(crate) struct Definitions {
    pub(crate) folder: Folder,
    host: Arc<Host>,
    store: Store,
    files: tokio::sync::Mutex<Files>,
    state: watch::Sender<State>,
    registered: watch::Sender<Registered>,
    /// The folder could not be listed, and is looked at again later.
    unread: watch::Sender<bool>,
}

impl Definitions {
    pub(crate) fn new(folder: Folder, host: Arc<Host>, store: Store) -> Self {
        Self {
            folder,
            host,
            store,
            files: tokio::sync::Mutex::new(Files::default()),
            state: watch::Sender::new(State::default()),
            registered: watch::Sender::new(Registered {
                definitions: Arc::default(),
                disabled: true,
                loaded: false,
            }),
            unread: watch::Sender::new(false),
        }
    }

    pub(crate) fn state(&self) -> watch::Receiver<State> {
        self.state.subscribe()
    }

    pub(crate) fn registered(&self) -> watch::Receiver<Registered> {
        self.registered.subscribe()
    }

    /// Whether something is to be tried again without a change of the folder.
    pub(crate) async fn retries(&self) -> bool {
        let files = self.files.lock().await;
        !files.held.is_empty() || files.runtime.is_some() || *self.unread.borrow()
    }

    /// Why nothing can be run, in one sentence.
    pub(crate) async fn missing(&self) -> Option<String> {
        let files = self.files.lock().await;
        files.runtime.as_ref().map(Problem::told)
    }

    /// Loads every file anew, once for a host that was started again, however
    /// many runs find that out.
    pub(crate) async fn forget(&self) {
        let mut files = self.files.lock().await;
        let started = self.host.started();
        if files.host != started {
            files.host = started;
            files.seen.clear();
            self.reload_held(&mut files).await;
        }
    }

    /// Takes in what is in the folder now; also the first load.
    pub(crate) async fn reload(&self) {
        let mut files = self.files.lock().await;
        if let Err(error) = self.folder.make() {
            tracing::warn!(%error, "the workflows folder could not be made");
        }
        self.reload_held(&mut files).await;
        // Nothing is defined, though runs kept from before may still be read.
        if self.registered.borrow().disabled && self.kept().await {
            self.registered.send_modify(|held| held.disabled = false);
        }
    }

    /// Returns whether the folder could be listed.
    async fn reload_held(&self, files: &mut Files) -> bool {
        let Ok(listed) = self.folder.entries() else {
            tracing::warn!(
                "the workflows folder could not be read; its workflows stay as they are"
            );
            self.unread.send_replace(true);
            return false;
        };
        self.unread.send_replace(false);
        let present: Vec<String> = listed
            .iter()
            .filter(|name| is_definition_name(name))
            .cloned()
            .collect();
        let was = std::mem::take(&mut files.misnamed);
        files.misnamed = listed
            .iter()
            .filter(|name| is_code(name) && !is_definition_name(name))
            .map(|name| Problem::of(format!("It is not loaded. {NAMING}")).in_file(name))
            .collect();
        let renamed = !files
            .misnamed
            .iter()
            .map(|problem| &problem.file)
            .eq(was.iter().map(|problem| &problem.file));
        for problem in &files.misnamed {
            if !was.iter().any(|known| known.file == problem.file) {
                tracing::warn!(
                    problem = problem.told(),
                    "a file in the workflows folder is not loaded because of its name"
                );
            }
        }
        // What runs the files is looked for first: without it there is one
        // thing to say, not one for every file.
        let was_missing = files.runtime.take().map(|problem| problem.message);
        files.runtime = self
            .host
            .usable()
            .await
            .err()
            .map(|error| Problem::of(error.to_string()));
        if let Some(missing) = &files.runtime {
            if was_missing.as_ref() != Some(&missing.message) {
                tracing::warn!(problem = missing.message, "workflows cannot run");
                self.report(files);
            }
            return true;
        }
        let changed_runtime = was_missing.is_some();
        let mut changed = false;
        for name in &present {
            let Some(source) = self.folder.read(name) else {
                continue;
            };
            let helpers = files.helpers.get(name).map_or(&[][..], Vec::as_slice);
            if files.seen.get(name) == Some(&snapshot(&source, helpers)) {
                continue;
            }
            changed = true;
            let loaded = self.load(files, &self.folder.path(name), name).await;
            let held = snapshot(&source, &loaded.helpers);
            let revision = hashed(&held);
            if !loaded.unasked {
                files.seen.insert(name.clone(), held);
            }
            files.helpers.insert(name.clone(), loaded.helpers);
            match loaded.definitions {
                Err(problem) => {
                    tracing::warn!(
                        problem = problem.told(),
                        "a workflow definitions file was not loaded"
                    );
                    files.broken.insert(name.clone(), problem);
                    files.pending.shift_remove(name);
                }
                Ok(definitions) => {
                    let definitions: Loaded = definitions
                        .iter()
                        .map(|definition| Definition {
                            revision,
                            ..definition.clone()
                        })
                        .collect();
                    files.broken.shift_remove(name);
                    files.pending.insert(name.clone(), Some(definitions));
                }
            }
        }
        let gone: Vec<String> = files
            .seen
            .keys()
            .chain(files.good.keys())
            .filter(|known| !present.contains(known))
            .cloned()
            .collect();
        for name in gone {
            changed |= files.seen.remove(&name).is_some() || !files.pending.contains_key(&name);
            files.helpers.remove(&name);
            files.broken.shift_remove(&name);
            files.pending.insert(name, None);
        }
        // Asked again while something stands between files: the runs that held
        // a version may be over.
        if !changed && files.between.is_empty() && files.held.is_empty() {
            if renamed || changed_runtime {
                self.report(files);
            }
            return true;
        }
        let unfinished = self.unfinished().await;
        // A change that clashes is held back like a file that does not load,
        // and every other change is taken.
        files.held.clear();
        let mut next;
        let mut problems;
        loop {
            let mut blamed = false;
            next = files.good.clone();
            for (name, definitions) in &files.pending {
                if files.held.contains_key(name) {
                    continue;
                }
                match definitions {
                    Some(definitions) => next.insert(name.clone(), definitions.clone()),
                    None => next.shift_remove(name),
                };
            }
            problems = between(&gathered(&next), unfinished.as_deref(), &files.good);
            for found in &problems {
                let changing: Vec<&String> = found
                    .files
                    .iter()
                    .filter(|name| {
                        files.pending.contains_key(*name) && !files.held.contains_key(*name)
                    })
                    .collect();
                // Between new files that define the same workflow, the first
                // in the folder's order stays.
                let spared = usize::from(found.clash && changing.len() == found.files.len());
                for name in changing.into_iter().skip(spared) {
                    files
                        .held
                        .entry(name.clone())
                        .or_default()
                        .push(Problem::of(found.message.clone()).in_file(name));
                    blamed = true;
                }
            }
            if !blamed {
                break;
            }
        }
        // What is left was so before any of these changes.
        files.between = problems
            .into_iter()
            .map(|found| Problem::of(found.message))
            .collect();
        for problem in files.held.values().flatten().chain(&files.between) {
            tracing::warn!(
                problem = problem.told(),
                "workflow definitions have a problem"
            );
        }
        let taking: Vec<String> = files
            .pending
            .keys()
            .filter(|name| !files.held.contains_key(*name))
            .cloned()
            .collect();
        if !taking.is_empty() {
            self.boot(&gathered(&next)).await;
            files.good = next;
            for name in &taking {
                files.pending.shift_remove(name);
            }
        }
        self.report(files);
        true
    }

    /// Makes these definitions the ones that run.
    async fn boot(&self, files: &[(String, Loaded)]) {
        let definitions: Vec<Definition> = files
            .iter()
            .flat_map(|(_, definitions)| definitions.iter().cloned())
            .collect();
        let loads: Vec<Value> = definitions.iter().map(|d| d.load.into()).collect();
        let fields = Map::from_iter([("loads".to_owned(), Value::Array(loads))]);
        if let Err(error) = self.host.request("keep", fields, Some(LOAD_LIMIT)).await {
            tracing::warn!(%error, "the workflow host kept old loads");
        }
        // Once there was an engine there is one, as upstream imports it once.
        let disabled =
            definitions.is_empty() && self.registered.borrow().disabled && !self.kept().await;
        if !definitions.is_empty() {
            let tags: Vec<String> = definitions.iter().map(Definition::tag).collect();
            tracing::info!(workflows = ?tags, "workflows registered");
        }
        self.registered.send_replace(Registered {
            definitions: Arc::new(definitions),
            disabled,
            loaded: true,
        });
    }

    fn report(&self, files: &Files) {
        let problems: Vec<String> = files
            .runtime
            .iter()
            .chain(files.broken.values())
            .chain(files.held.values().flatten())
            .chain(&files.misnamed)
            .chain(&files.between)
            .map(Problem::told)
            .collect();
        self.state.send_modify(|state| {
            state.revision += 1;
            state.problem = (!problems.is_empty()).then(|| problems.join("\n"));
        });
    }

    /// What the file at `from` defines, or what is wrong with it as `name`.
    async fn load(&self, files: &mut Files, from: &std::path::Path, name: &str) -> Load {
        files.loads += 1;
        let number = files.loads;
        let fields = Map::from_iter([
            (
                "file".to_owned(),
                from.to_string_lossy().into_owned().into(),
            ),
            ("load".to_owned(), number.into()),
        ]);
        let answer = self
            .host
            .request("load", fields, Some(LOAD_LIMIT))
            .await
            .map_err(|error| error.to_string())
            .and_then(|answer| {
                serde_json::from_value::<Answer>(answer).map_err(|error| error.to_string())
            });
        let answer = match answer {
            Ok(answer) => answer,
            Err(message) => {
                return Load {
                    definitions: Err(Problem::of(message).in_file(name)),
                    helpers: Vec::new(),
                    unasked: true,
                };
            }
        };
        let mut helpers = answer.imports;
        helpers.sort();
        let definitions = match (answer.definitions, answer.problem) {
            (Some(mut definitions), _) => {
                for definition in &mut definitions {
                    definition.load = number;
                }
                let loaded: Loaded = definitions.into();
                // Alone, a file can only be wrong by defining a version twice.
                let alone = [(name.to_owned(), loaded.clone())];
                match between(&alone, Some(&[]), &IndexMap::new())
                    .into_iter()
                    .next()
                {
                    Some(twice) => Err(Problem::of(twice.message).in_file(name)),
                    None => Ok(loaded),
                }
            }
            (None, problem) => {
                let (message, line) = problem.map_or_else(
                    || ("The file could not be loaded.".to_owned(), None),
                    |problem| (problem.message, problem.line),
                );
                Err(Problem {
                    message,
                    file: Some(name.to_owned()),
                    line,
                })
            }
        };
        Load {
            definitions,
            helpers,
            unasked: false,
        }
    }

    /// What each run that has something left to do is a run of: one that has not
    /// ended, or one cancelled whose cleanup is not done.
    /// `None` when that cannot be read, and then no version may go.
    async fn unfinished(&self) -> Option<Vec<String>> {
        let on_end: Vec<String> = self
            .registered
            .borrow()
            .definitions
            .iter()
            .filter(|definition| definition.on_end)
            .map(Definition::tag)
            .collect();
        let read = self
            .store
            .read(move |conn| -> Result<_, talia_store::Error> {
                let unfinished = conn.all::<Unfinished>(
                    "SELECT workflow, version FROM workflow_runs WHERE ended_at IS NULL",
                    [],
                )?;
                let cancelled = crate::store::to_end(conn, END_STEP, END_TRIES, &on_end)?;
                let mut tags: Vec<String> = unfinished.into_iter().map(|run| run.0).collect();
                for (run_id, ..) in cancelled {
                    tags.extend(crate::store::run(conn, &run_id)?.map(|run| run.engine_tag));
                }
                Ok(tags)
            });
        match read.await {
            Ok(tags) => Some(tags),
            Err(error) => {
                tracing::warn!(%error, "the unfinished workflow runs could not be read");
                None
            }
        }
    }

    /// Whether any run is kept, which the page reads even with no definition.
    async fn kept(&self) -> bool {
        self.store
            .read(|conn| -> Result<_, talia_store::Error> {
                conn.query_row("SELECT EXISTS (SELECT 1 FROM workflow_runs)", [], |row| {
                    row.get(0)
                })
                .map_err(Into::into)
            })
            .await
            .unwrap_or(true)
    }

    /// The files as they are on disk now, with what is wrong with them.
    pub(crate) async fn read(&self) -> WorkflowDefinitionFiles {
        let files = self.files.lock().await;
        let names: Vec<String> = self
            .folder
            .entries()
            .unwrap_or_default()
            .into_iter()
            .filter(|name| is_definition_name(name))
            .collect();
        let listed: Vec<WorkflowDefinitionFile> = names
            .iter()
            .map(|name| {
                // A change waiting is what the file defines.
                let taken = (!files.held.contains_key(name))
                    .then(|| files.pending.get(name).and_then(Option::as_ref))
                    .flatten()
                    .or_else(|| files.good.get(name));
                WorkflowDefinitionFile {
                    name: name.clone(),
                    source: self.folder.read(name).unwrap_or_default(),
                    workflows: taken
                        .into_iter()
                        .flat_map(|definitions| definitions.iter().map(Definition::tag))
                        .collect(),
                    problems: files
                        .broken
                        .get(name)
                        .into_iter()
                        .chain(files.held.get(name).into_iter().flatten())
                        .map(Problem::wire)
                        .collect(),
                }
            })
            .collect();
        let state = self.state.borrow().clone();
        // A file held back after it was deleted has no entry to say so.
        let gone = files
            .held
            .iter()
            .filter(|(name, _)| !names.contains(name))
            .flat_map(|(_, problems)| problems);
        WorkflowDefinitionFiles {
            directory: self.folder.directory.to_string_lossy().into_owned(),
            single: self.folder.single.is_some(),
            files: listed,
            problems: files
                .runtime
                .iter()
                .chain(&files.misnamed)
                .chain(&files.between)
                .chain(gone)
                .map(Problem::wire)
                .collect(),
            revision: wire_number(state.revision),
            problem: state.problem,
        }
    }

    /// Why `name` cannot be a file here.
    fn refused(&self, name: &str) -> Option<Problem> {
        match &self.folder.single {
            Some(single) if single != name => Some(self.alone()),
            _ => (!is_definition_name(name)).then(|| Problem::of(NAMING)),
        }
    }

    fn alone(&self) -> Problem {
        let target = self
            .folder
            .path(self.folder.single.as_deref().unwrap_or_default());
        Problem::of(format!(
            "This server reads its workflows from {} alone.",
            target.display()
        ))
    }

    /// What would be wrong between files after `change` to those that load.
    async fn would_break(
        &self,
        files: &Files,
        change: impl FnOnce(&mut IndexMap<String, Loaded>),
    ) -> Vec<Problem> {
        let mut after = files.good.clone();
        change(&mut after);
        between(
            &gathered(&after),
            self.unfinished().await.as_deref(),
            &files.good,
        )
        .into_iter()
        .map(|found| Problem::of(found.message))
        .collect()
    }

    /// What keeps a change to `name` from running, once it is made on disk.
    async fn taken(&self, files: &mut Files, name: &str) -> WorkflowDefinitionChangeResult {
        let problems = if self.reload_held(files).await {
            files
                .broken
                .get(name)
                .into_iter()
                .chain(files.held.get(name).into_iter().flatten())
                .chain(&files.between)
                .map(Problem::wire)
                .collect()
        } else {
            vec![
                Problem::of(format!(
                    "{} could not be read just now, so the change does not run yet.",
                    self.folder.directory.display()
                ))
                .wire(),
            ]
        };
        WorkflowDefinitionChangeResult {
            changed: true,
            problems,
        }
    }

    pub(crate) async fn save(&self, name: &str, source: &str) -> WorkflowDefinitionChangeResult {
        if let Some(no) = self.refused(name) {
            return refusal(&[no]);
        }
        let mut files = self.files.lock().await;
        let draft = self.folder.draft(name, files.loads + 1);
        let checked = match Folder::write(&draft, source) {
            Ok(()) => Some(self.load(&mut files, &draft, name).await),
            Err(error) => {
                return refusal(&[Problem::of(format!(
                    "Could not write in {}: {}",
                    self.folder.directory.display(),
                    file_error("writeFileString", &draft, &error)
                ))]);
            }
        };
        let _ = Folder::delete(&draft);
        let definitions = match checked.map(|load| load.definitions) {
            Some(Ok(definitions)) => definitions,
            Some(Err(problem)) => return refusal(&[problem]),
            None => return refusal(&[]),
        };
        let owned = name.to_owned();
        let problems = self
            .would_break(&files, |after| {
                after.insert(owned, definitions);
            })
            .await;
        if !problems.is_empty() {
            return refusal(&problems);
        }
        let file = self.folder.path(name);
        if let Err(error) = Folder::write(&file, source) {
            return refusal(&[Problem::of(format!(
                "Could not write {}: {}",
                file.display(),
                file_error("writeFileString", &file, &error)
            ))]);
        }
        self.taken(&mut files, name).await
    }

    pub(crate) async fn remove(&self, name: &str) -> WorkflowDefinitionChangeResult {
        let no = match self.folder.single {
            Some(_) => Some(self.alone()),
            None => self.refused(name),
        };
        if let Some(no) = no {
            return refusal(&[no]);
        }
        let mut files = self.files.lock().await;
        let problems = self
            .would_break(&files, |after| {
                after.shift_remove(name);
            })
            .await;
        if !problems.is_empty() {
            return refusal(&problems);
        }
        let file = self.folder.path(name);
        if let Err(error) = Folder::delete(&file) {
            return refusal(&[Problem::of(format!(
                "Could not delete {name}: {}",
                file_error("remove", &file, &error)
            ))]);
        }
        self.taken(&mut files, name).await
    }
}

#[allow(clippy::cast_precision_loss)]
fn wire_number(value: u64) -> Wire {
    Wire::new(value as f64)
}

struct Unfinished(String);

impl talia_store::FromRow for Unfinished {
    fn from_row(row: &talia_store::rusqlite::Row<'_>) -> talia_store::rusqlite::Result<Self> {
        let workflow: String = row.get(0)?;
        // Any number, as a definition may give any: `1.5` is a version.
        let version: f64 = row.get(1)?;
        let version = Number::from_f64(version).unwrap_or_else(|| 0.into());
        Ok(Self(tag(&workflow, &version)))
    }
}

fn refusal(problems: &[Problem]) -> WorkflowDefinitionChangeResult {
    WorkflowDefinitionChangeResult {
        changed: false,
        problems: problems.iter().map(Problem::wire).collect(),
    }
}

/// A file error as upstream's file system words it.
fn file_error(method: &str, path: &std::path::Path, error: &io::Error) -> String {
    let (kind, code) = match error.kind() {
        io::ErrorKind::NotFound => ("NotFound", "ENOENT: no such file or directory"),
        io::ErrorKind::PermissionDenied => ("PermissionDenied", "EACCES: permission denied"),
        io::ErrorKind::IsADirectory => ("BadResource", "EISDIR: illegal operation on a directory"),
        _ => return format!("Unknown: FileSystem.{method} ({}): {error}", path.display()),
    };
    // Node names the call that found out, which for a removal is its look first.
    let call = if method == "remove" { "lstat" } else { "open" };
    format!(
        "{kind}: FileSystem.{method} ({path}): {code}, {call} '{path}'",
        path = path.display()
    )
}

/// A code file, whether or not its name is one that loads.
fn is_code(name: &str) -> bool {
    !name.starts_with('.')
        && name
            .rsplit_once('.')
            .is_some_and(|(_, extension)| matches!(extension, "ts" | "mts" | "js" | "mjs"))
}

/// A file and its local imports, to tell whether it changed.
fn snapshot(source: &str, helpers: &[String]) -> String {
    let imports: Vec<Value> = helpers
        .iter()
        .map(|file| {
            let content = std::fs::read_to_string(file).ok();
            Value::Array(vec![file.as_str().into(), content.into()])
        })
        .collect();
    let mut all = vec![Value::String(source.to_owned())];
    all.extend(imports);
    talia_json::stringify(&Value::Array(all))
}

fn hashed(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// What would run with these files, in the order of their names.
fn gathered(files: &IndexMap<String, Loaded>) -> Vec<(String, Loaded)> {
    let mut all: Vec<(String, Loaded)> = files
        .iter()
        .map(|(name, definitions)| (name.clone(), definitions.clone()))
        .collect();
    all.sort_by(|a, b| locale_compare(&a.0, &b.0));
    all
}

/// What is wrong between files that each loaded, given the runs that have not
/// ended (`definitionProblems`).
fn between(
    files: &[(String, Loaded)],
    unfinished: Option<&[String]>,
    before: &IndexMap<String, Loaded>,
) -> Vec<Between> {
    let mut defined: IndexMap<String, Vec<&str>> = IndexMap::new();
    for (name, definitions) in files {
        for definition in definitions.iter() {
            defined.entry(definition.tag()).or_default().push(name);
        }
    }
    let mut waiting: IndexMap<&str, usize> = IndexMap::new();
    for tag in unfinished.unwrap_or_default() {
        if !defined.contains_key(tag) {
            *waiting.entry(tag).or_default() += 1;
        }
    }
    let holding = |tag: &str| {
        before
            .iter()
            .filter(|(_, definitions)| definitions.iter().any(|d| d.tag() == tag))
            .map(|(name, _)| name.clone())
            .collect()
    };
    // With the runs unread, any version may have one.
    let mut unread: IndexMap<String, Between> = IndexMap::new();
    if unfinished.is_none() {
        for definition in before.values().flat_map(|definitions| definitions.iter()) {
            let tag = definition.tag();
            if !defined.contains_key(&tag) {
                let message = format!(
                    "{tag} cannot be taken away just now: whether a run of it has not ended could not be read."
                );
                let found = Between {
                    message,
                    files: holding(&tag),
                    clash: false,
                };
                unread.insert(tag, found);
            }
        }
    }
    let twice = defined
        .iter()
        .filter(|(_, names)| names.len() > 1)
        .map(|(tag, names)| {
            let mut distinct: Vec<String> = Vec::new();
            for name in names {
                if !distinct.iter().any(|known| known == name) {
                    distinct.push((*name).to_owned());
                }
            }
            Between {
                message: format!(
                    "{tag} is defined twice, in {}. A workflow's name and version name one body.",
                    distinct.join(" and ")
                ),
                files: distinct,
                clash: true,
            }
        });
    let dropped = waiting.iter().map(|(tag, runs)| Between {
        message: format!(
            "{tag} is no longer defined, and {runs} of its runs {} not ended. Keep that version until they end, or cancel them first.",
            if *runs == 1 { "has" } else { "have" }
        ),
        files: holding(tag),
        clash: false,
    });
    twice.chain(dropped).chain(unread.into_values()).collect()
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use talia_store::{Options, StateDir};

    use super::*;
    use crate::exec::Exec;

    /// What a page is told when `node` is this shell script.
    async fn told(script: Option<&str>) -> WorkflowDefinitionFiles {
        let home = tempfile::tempdir().unwrap();
        let node = home.path().join("node");
        if let Some(script) = script {
            std::fs::write(&node, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let exec = Exec::new(Some(node.into()), home.path());
        let host = Arc::new(Host::new(exec, Arc::new(talia_kernel::testing::env())));
        let state = StateDir::new(home.path().join("userdata"));
        let store = Store::open(Options::new(state)).await.unwrap();
        let folder = Folder::new(&home.path().join("workflows"));
        let definitions = Definitions::new(folder, host, store);
        definitions.reload().await;
        definitions.read().await
    }

    #[tokio::test]
    async fn without_a_node_that_runs_typescript_the_page_says_so() {
        for (script, ends) in [
            (Some("echo '20.11.1 false'"), "` is 20.11.1."),
            (Some("exit 9"), "it does not answer as Node.js does"),
            (None, "(os error 2)"),
        ] {
            let read = told(script).await;
            let said: Vec<&str> = read.problems.iter().map(|p| p.message.as_str()).collect();
            let [said] = said[..] else {
                panic!("one sentence, not {said:?}");
            };
            assert!(
                said.starts_with("Workflows need Node.js 22.18 or newer on PATH; `"),
                "{said}"
            );
            assert!(said.ends_with(ends), "{said}");
            assert_eq!(read.problem.as_deref(), Some(said));
        }
    }
}
