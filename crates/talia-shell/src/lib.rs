//! The thread list of the sidebar: one row per thread, the snapshot of all of
//! them and the stream that follows it (`v2/ProjectionStore.ts`,
//! `v2/ShellStream.ts` and the shell parts of `ws.ts` and `v2/http.ts`).

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;

use base64::Engine as _;
use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};
use talia_kernel::{Cause, LogRuns, SinkError};
use talia_model::ThreadId;
use talia_prims::Clock;
use talia_store::Store;
use talia_store::rusqlite::Connection;
use tokio::sync::oneshot;

mod ahead;
mod background;
mod feature;
mod http;
mod identified;
mod listings;
mod missed;
mod projects;
mod read;
mod reply;
mod shell;
mod state;
mod stream;
mod trim;
mod view;
mod wire;

pub use feature::ShellFeature;
pub use projects::{ProjectChange, ProjectShells, project_names};
pub use shell::Shell;
pub use trim::Trims;
pub use wire::Form;

use read::Select;

/// `ORCHESTRATION_V2_PROJECTION_SCHEMA_VERSION`.
const SCHEMA_VERSION: u64 = 2;

#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    #[error(transparent)]
    Store(#[from] talia_store::Error),
    #[error(transparent)]
    Sqlite(#[from] talia_store::rusqlite::Error),
    #[error(transparent)]
    Json(#[from] talia_json::Error),
    #[error(transparent)]
    Encode(#[from] serde_json::Error),
    #[error("{0} is not as expected")]
    Statement(&'static str),
    #[error("failed to list the projects")]
    Projects(#[source] Cause),
    #[error(transparent)]
    Events(#[from] SinkError),
}

/// A snapshot as one subscriber sees it.
struct Snapshot {
    body: Map<String, Value>,
    /// The workspace roots whose repository identity has been looked up.
    resolved_roots: Vec<String>,
    /// Every active subagent thread, the ones left out included.
    subagent_ids: HashSet<String>,
}

impl Snapshot {
    fn sequence(&self) -> i64 {
        self.body
            .get("snapshotSequence")
            .and_then(Value::as_i64)
            .unwrap_or(0)
    }
}

/// Reads the shell from the store.
#[derive(Clone)]
pub struct ShellReader {
    store: Store,
    projects: Option<Arc<dyn ProjectShells>>,
    clock: Arc<dyn Clock>,
    runs: Option<Arc<LogRuns>>,
}

fn values(shells: Vec<Shell>) -> Value {
    shells.into_iter().map(Shell::into_value).collect()
}

/// An object of these keys in this order. `json!` would copy the values it is
/// given, which here can be the whole list.
fn object<const N: usize>(fields: [(&str, Value); N]) -> Map<String, Value> {
    fields
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
}

/// `projectIdentitiesDigest`.
fn identities_digest(projects: &[Value]) -> Result<String, ReadError> {
    let mut hash = Sha256::new();
    for project in projects {
        let pair = [
            project.get("id").unwrap_or(&Value::Null),
            project.get("repositoryIdentity").unwrap_or(&Value::Null),
        ];
        hash.update(talia_json::to_string(&pair)?);
    }
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(hash.finalize()))
}

impl ShellReader {
    /// Without `projects` the sidebar lists none.
    pub fn new(
        store: Store,
        projects: Option<Arc<dyn ProjectShells>>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            store,
            projects,
            clock,
            runs: None,
        }
    }

    /// With the runs of the log that clients are told of. Without them they go by the number alone.
    #[must_use]
    pub fn with_runs(mut self, runs: Option<Arc<LogRuns>>) -> Self {
        self.runs = runs;
        self
    }

    /// The name of this run, which goes with each number that a client keeps.
    fn run(&self) -> Option<&str> {
        self.runs.as_ref()?.name()
    }

    /// Whether the log has what a client saw that is at `after`, as `run` told it.
    fn holds(&self, after: i64, run: Option<&str>) -> bool {
        self.runs.as_ref().is_none_or(|runs| runs.holds(after, run))
    }

    /// The sidebar's projects, and the roots whose identity is looked up.
    async fn projects(&self) -> Result<(Vec<Value>, Vec<String>), ReadError> {
        let Some(projects) = &self.projects else {
            return Ok((Vec::new(), Vec::new()));
        };
        let (listed, resolved) = projects.enriched().await.map_err(ReadError::Projects)?;
        let listed = listed
            .iter()
            .map(|project| Ok(serde_json::to_value(project)?))
            .collect::<Result<_, ReadError>>()?;
        Ok((listed, resolved))
    }

    /// `work` on one connection, which reads a whole list of threads and tells
    /// their order ([`read::whole`]). Where that takes long, others read ahead.
    async fn whole_list<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Connection, oneshot::Sender<Vec<String>>) -> Result<T, ReadError>
        + Send
        + 'static,
    ) -> Result<T, ReadError> {
        let (tell, order) = oneshot::channel();
        let list = self.store.read(move |conn| work(conn, tell));
        ahead::read(list, order, |part| {
            let part = Select {
                ids: Some(part),
                ..Select::default()
            };
            let read = self.store.read(move |conn| {
                let begun = Instant::now();
                read::shells(conn, &part).map(|_| begun.elapsed())
            });
            async move { read.await.ok() }
        })
        .await
    }

    /// `loadSubscriberShellSnapshot`: the active threads and the projects.
    async fn subscriber_snapshot(&self, trims: Trims) -> Result<Snapshot, ReadError> {
        let now = self.clock.now_millis();
        let (shells, sequence, facts) = self
            .whole_list(move |conn, order| {
                // The index decides which shells to build.
                let mut select = Select::active();
                let mut facts = None;
                if trims.any() {
                    let index = trim::index(conn)?;
                    let found = trim::Facts::of(&index);
                    select.ids = Some(trims.select(&index, &found));
                    facts = Some(found);
                }
                let shells = read::whole(conn, &select, order)?;
                Ok((shells, read::latest_sequence(conn)?, facts))
            })
            .await?;
        // Read after the sequence: a change in between is delivered again.
        let (projects, resolved_roots) = self.projects().await?;
        let facts = facts.unwrap_or_else(|| trim::Facts::of_shells(&shells));
        let (shells, older) = trims.apply(shells, &facts, sequence, now);
        let mut body = Map::new();
        body.insert("schemaVersion".to_owned(), SCHEMA_VERSION.into());
        body.insert("snapshotSequence".to_owned(), sequence.into());
        body.insert("projects".to_owned(), projects.into());
        body.insert("threads".to_owned(), values(shells));
        body.insert("archivedThreads".to_owned(), Value::Array(Vec::new()));
        if let Some(older) = older {
            body.insert("olderSettled".to_owned(), older);
        }
        if let Some(run) = self.run() {
            body.insert("eventLogId".to_owned(), run.into());
        }
        Ok(Snapshot {
            body,
            resolved_roots,
            subagent_ids: facts.subagent_ids,
        })
    }

    /// Whether a subscriber that has `after` is sent only what it missed.
    pub(crate) async fn can_resume(
        &self,
        after: i64,
        run: Option<&str>,
    ) -> Result<bool, ReadError> {
        if !self.holds(after, run) {
            return Ok(false);
        }
        let missed = self.store.read(move |conn| missed::since(conn, after));
        Ok(missed.await?.is_some())
    }

    /// The body of `GET /api/orchestration/shell`.
    pub async fn http_snapshot(&self, trims: Trims, form: Form) -> Result<Value, ReadError> {
        let mut body = self.subscriber_snapshot(trims).await?.body;
        let projects = body.get("projects").and_then(Value::as_array);
        let digest = identities_digest(projects.map_or(&[], Vec::as_slice))?;
        body.insert("projectIdentities".to_owned(), digest.into());
        Ok(form.snapshot(body))
    }

    /// Every thread that is not deleted, active and archived
    /// (`getShellSnapshot`).
    pub async fn thread_snapshot(&self) -> Result<Value, ReadError> {
        let (shells, sequence) = self
            .whole_list(|conn, order| {
                let shells = read::whole(conn, &Select::default(), order)?;
                Ok((shells, read::snapshot_sequence(conn)?))
            })
            .await?;
        let (archived, active): (Vec<_>, Vec<_>) = shells.into_iter().partition(Shell::is_archived);
        Ok(Value::Object(object([
            ("schemaVersion", SCHEMA_VERSION.into()),
            ("snapshotSequence", sequence.into()),
            ("threads", values(active)),
            ("archivedThreads", values(archived)),
        ])))
    }

    /// The row of one thread; `None` once it is deleted.
    pub async fn thread_shell(&self, thread_id: &str) -> Result<Option<Shell>, ReadError> {
        let select = Select::one(thread_id);
        let shells = self
            .store
            .read(move |conn| read::shells(conn, &select))
            .await?;
        Ok(shells.into_iter().next())
    }

    /// The active rows of these threads in the order listed, and the sequence
    /// they were read at (`loadOlderSettledThreadsPage`).
    pub async fn listed_rows(&self, ids: &[ThreadId]) -> Result<(Vec<Value>, i64), ReadError> {
        let ids: Vec<String> = ids.iter().map(ToString::to_string).collect();
        self.store
            .read(move |conn| {
                let mut shells = Vec::new();
                if !ids.is_empty() {
                    let select = Select {
                        ids: Some(ids.clone()),
                        ..Select::active()
                    };
                    shells = read::shells(conn, &select)?;
                    shells.sort_by_key(|shell| ids.iter().position(|id| id == shell.id()));
                }
                let shells = shells.into_iter().map(Shell::into_value).collect();
                Ok((shells, read::latest_sequence(conn)?))
            })
            .await
    }

    /// The rows of these threads, without deleted ones.
    pub async fn thread_shells(&self, ids: &[ThreadId]) -> Result<Vec<Shell>, ReadError> {
        let select = Select {
            ids: Some(ids.iter().map(ToString::to_string).collect()),
            ..Select::default()
        };
        self.store
            .read(move |conn| read::shells(conn, &select))
            .await
    }
}
