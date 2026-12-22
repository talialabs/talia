//! Stand-ins for what settlement reads and acts through.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use anyhow::{Context, Result};
use async_trait::async_trait;
use futures_util::stream::{self, BoxStream};
use serde_json::{Value, json};
use talia_kernel::testing::FakeReads;
use talia_kernel::{
    BranchLookup, Cause, CheckoutPullRequest, DispatchError, DispatchOptions, Dispatched,
    Dispatcher, KeyedLocks, ProjectFolders, PullRequestMerge, PullRequestOutcome,
    PullRequestReference, PullRequestSummary, ReadError, Reads, RecordFilter, SettingsReader,
    SettlementPullRequests, StoredEffect, TerminalActivity, ThreadGuard, cause,
};
use talia_model::*;
use talia_store::rusqlite::params_from_iter;
use talia_store::rusqlite::types::Value as Sql;
use talia_store::{Options, StateDir, Store};
use tempfile::TempDir;
use tokio::sync::{mpsc, watch};

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A database holding rows upstream wrote.
pub struct Database {
    pub store: Store,
    _directory: TempDir,
}

fn sql(value: &Value) -> Sql {
    match value {
        Value::Null => Sql::Null,
        Value::Bool(flag) => Sql::Integer(i64::from(*flag)),
        Value::Number(number) => match number.as_i64() {
            Some(integer) => Sql::Integer(integer),
            None => Sql::Real(number.as_f64().unwrap_or_default()),
        },
        Value::String(text) => Sql::Text(text.clone()),
        other => Sql::Text(other.to_string()),
    }
}

impl Database {
    pub async fn new(tables: &Value) -> Result<Self> {
        let directory = tempfile::tempdir()?;
        let store = Store::open(Options::new(StateDir::new(directory.path()))).await?;
        let database = Self {
            store,
            _directory: directory,
        };
        database.load(tables).await?;
        Ok(database)
    }

    /// Puts upstream's rows in place of what the tables hold.
    pub async fn load(&self, tables: &Value) -> Result<()> {
        let tables: Vec<Value> = serde_json::from_value(tables.clone())?;
        self.store
            .write(move |tx| {
                for table in &tables {
                    let name = table["table"].as_str().unwrap_or_default();
                    tx.execute(&format!("DELETE FROM {name}"), [])?;
                }
                for table in &tables {
                    let name = table["table"].as_str().unwrap_or_default();
                    let columns: Vec<&str> = table["columns"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect();
                    let marks = vec!["?"; columns.len()].join(", ");
                    let columns = columns.join(", ");
                    let insert = format!("INSERT INTO {name} ({columns}) VALUES ({marks})");
                    for row in table["rows"].as_array().into_iter().flatten() {
                        let row = row.as_array().into_iter().flatten().map(sql);
                        tx.execute(&insert, params_from_iter(row))?;
                    }
                }
                Ok::<_, talia_store::Error>(())
            })
            .await
            .context("inserting upstream's rows")
    }
}

/// Records the commands it is given and accepts them all.
#[derive(Default)]
pub struct Recorded {
    commands: Mutex<Vec<Command>>,
    locks: KeyedLocks<ThreadId>,
}

impl Recorded {
    pub fn take(&self) -> Vec<Command> {
        std::mem::take(&mut lock(&self.commands))
    }
}

#[async_trait]
impl Dispatcher for Recorded {
    async fn dispatch(
        &self,
        command: Command,
        _options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        lock(&self.commands).push(command);
        Ok(Dispatched {
            sequence: 0,
            events: Vec::new(),
            replayed: false,
        })
    }

    async fn lock_thread(&self, thread_id: &ThreadId) -> ThreadGuard {
        self.locks.thread(thread_id.clone()).await
    }
}

/// Settings a test can change while the server runs.
pub struct Settings {
    current: Mutex<Arc<ServerSettings>>,
    changed: watch::Sender<u64>,
}

impl Settings {
    pub fn new(value: &Value) -> Result<Self> {
        Ok(Self {
            current: Mutex::new(Arc::new(serde_json::from_value(value.clone())?)),
            changed: watch::Sender::new(0),
        })
    }

    pub fn update(&self, patch: &Value) -> Result<()> {
        let mut value = serde_json::to_value(self.current().as_ref())?;
        for (key, field) in patch.as_object().into_iter().flatten() {
            value[key] = field.clone();
        }
        *lock(&self.current) = Arc::new(serde_json::from_value(value)?);
        self.changed.send_modify(|count| *count += 1);
        Ok(())
    }
}

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        Arc::clone(&lock(&self.current))
    }

    fn changes(&self) -> BoxStream<'static, ()> {
        let changed = self.changed.subscribe();
        Box::pin(stream::unfold(changed, |mut changed| async move {
            changed.changed().await.ok()?;
            Some(((), changed))
        }))
    }
}

pub struct Folders(pub HashMap<String, String>);

#[async_trait]
impl ProjectFolders for Folders {
    async fn workspace_root(&self, project_id: &ProjectId) -> Result<Option<String>, Cause> {
        Ok(self.0.get(project_id.as_str()).cloned())
    }
}

pub struct Terminals(pub HashSet<String>);

#[async_trait]
impl TerminalActivity for Terminals {
    async fn has_active_subprocess(&self, thread_id: &ThreadId) -> bool {
        self.0.contains(thread_id.as_str())
    }
}

/// One question settlement asked, in the words the upstream script used.
pub type Lookup = BTreeMap<String, Value>;

fn lookup(value: Value) -> Lookup {
    serde_json::from_value(value).unwrap_or_default()
}

/// Git and the host as a world describes them.
pub struct Pulls {
    branches: Value,
    summaries: Value,
    repository_key: String,
    reads: Mutex<HashMap<String, usize>>,
    asked: Mutex<Vec<Lookup>>,
    merged: Mutex<Option<mpsc::UnboundedReceiver<PullRequestMerge>>>,
    refreshed: Mutex<Option<mpsc::UnboundedReceiver<()>>>,
}

impl Pulls {
    pub fn new(
        world: &Value,
        merged: mpsc::UnboundedReceiver<PullRequestMerge>,
        refreshed: mpsc::UnboundedReceiver<()>,
    ) -> Self {
        Self {
            branches: world["branches"].clone(),
            summaries: world["summaries"].clone(),
            repository_key: world["repositoryKey"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            reads: Mutex::default(),
            asked: Mutex::default(),
            merged: Mutex::new(Some(merged)),
            refreshed: Mutex::new(Some(refreshed)),
        }
    }

    pub fn take(&self) -> Vec<Lookup> {
        std::mem::take(&mut lock(&self.asked))
    }
}

fn outcome(value: &Value) -> PullRequestOutcome {
    match value.as_str() {
        Some("merged") => PullRequestOutcome::Merged,
        Some("closed") => PullRequestOutcome::Closed,
        _ => PullRequestOutcome::Open,
    }
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

fn received<T: Send + 'static>(
    receiver: &Mutex<Option<mpsc::UnboundedReceiver<T>>>,
) -> BoxStream<'static, T> {
    match lock(receiver).take() {
        Some(receiver) => Box::pin(stream::unfold(receiver, |mut receiver| async move {
            let next = receiver.recv().await?;
            Some((next, receiver))
        })),
        None => Box::pin(stream::pending()),
    }
}

#[async_trait]
impl SettlementPullRequests for Pulls {
    async fn summary(
        &self,
        reference: &PullRequestReference,
        bypass_cache: bool,
    ) -> Result<PullRequestSummary, Cause> {
        lock(&self.asked).push(lookup(json!({
            "kind": "summary",
            "projectId": reference.project_id,
            "repository": reference.repository,
            "number": reference.number,
            "bypassCache": bypass_cache,
        })));
        let key = format!("{}#{}", reference.repository, reference.number);
        let answer = &self.summaries[key];
        if !answer.is_object() {
            return Err(cause("made up failure"));
        }
        Ok(PullRequestSummary {
            state: outcome(&answer["state"]),
            closed_at: text(&answer["closedAt"]),
            merged_at: text(&answer["mergedAt"]),
            updated_at: text(&answer["updatedAt"]).unwrap_or_default(),
        })
    }

    async fn branch_pull_request(
        &self,
        cwd: &str,
        branch: &str,
        options: BranchLookup,
    ) -> Result<Option<CheckoutPullRequest>, Cause> {
        lock(&self.asked).push(lookup(json!({
            "kind": "branch",
            "cwd": cwd,
            "branch": branch,
            "refresh": options.refresh,
            "confirmTerminal": options.confirm_terminal,
            "freshGitState": options.fresh_git_state,
        })));
        let key = format!("{cwd} {branch}");
        let mut answer = &self.branches[&key];
        if let Some(turns) = answer.as_array() {
            let mut reads = lock(&self.reads);
            let at = reads.entry(key).or_default();
            answer = &turns[(*at).min(turns.len() - 1)];
            *at += 1;
        }
        if answer == "fail" {
            return Err(cause("made up failure"));
        }
        Ok(answer.is_object().then(|| CheckoutPullRequest {
            state: outcome(&answer["state"]),
            number: answer["number"].as_u64().unwrap_or_default(),
            url: text(&answer["url"]).unwrap_or_default(),
            repository_key: text(&answer["repositoryKey"]),
            closed_at: text(&answer["closedAt"]),
            merged_at: text(&answer["mergedAt"]),
        }))
    }

    async fn invalidate_status(&self, cwd: &str) {
        lock(&self.asked).push(lookup(json!({ "kind": "invalidate", "cwd": cwd })));
    }

    async fn repository_key(&self, workspace_root: &str) -> Option<String> {
        lock(&self.asked).push(lookup(
            json!({ "kind": "identity", "root": workspace_root }),
        ));
        Some(self.repository_key.clone())
    }

    fn merges(&self) -> BoxStream<'static, PullRequestMerge> {
        received(&self.merged)
    }

    fn refreshes(&self) -> BoxStream<'static, ()> {
        received(&self.refreshed)
    }
}

/// [`FakeReads`], and the stored effects, which it has none of.
#[derive(Default)]
pub struct WithEffects {
    pub reads: FakeReads,
    pub effects: HashMap<String, StoredEffect>,
}

#[async_trait]
impl Reads for WithEffects {
    async fn find_thread(&self, thread_id: &ThreadId) -> Result<Option<Thread>, ReadError> {
        self.reads.find_thread(thread_id).await
    }

    async fn thread_records(
        &self,
        thread_id: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        self.reads.thread_records(thread_id, fields, filter).await
    }

    async fn turn_item(
        &self,
        thread_id: &ThreadId,
        item_id: &TurnItemId,
    ) -> Result<Option<TurnItem>, ReadError> {
        self.reads.turn_item(thread_id, item_id).await
    }

    async fn stored_effect(&self, effect_id: &str) -> Result<Option<StoredEffect>, ReadError> {
        Ok(self.effects.get(effect_id).cloned())
    }
}
