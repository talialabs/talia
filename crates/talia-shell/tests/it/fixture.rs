//! A store holding the rows upstream wrote.

use std::sync::Arc;

use anyhow::{Context, Result};
use async_trait::async_trait;
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use futures_util::stream::BoxStream;
use serde::Deserialize;
use serde_json::Value;
use talia_app::{App, ClientSession, Feature, Registry, RpcError};
use talia_auth::{Connection, SessionCheck, TicketUse};
use talia_contracts::OrchestrationProjectShell;
use talia_kernel::testing::FakeSink;
use talia_kernel::{Cause, Env, EventSink, LogRuns};
use talia_prims::ManualClock;
use talia_shell::{ProjectChange, ProjectShells, ShellFeature, ShellReader};
use talia_store::rusqlite::params_from_iter;
use talia_store::rusqlite::types::Value as Sql;
use talia_store::{Options, StateDir, Store};
use tempfile::TempDir;

#[derive(Clone, Deserialize)]
pub struct Table {
    table: String,
    columns: Vec<String>,
    rows: Vec<Vec<Value>>,
}

pub fn shell_fixture() -> Result<Value> {
    Ok(serde_json::from_str(include_str!(
        "../fixtures/shell.json"
    ))?)
}

pub fn projects(value: &Value) -> Result<Vec<OrchestrationProjectShell>> {
    Ok(serde_json::from_value(value.clone())?)
}

pub struct Projects(pub Vec<OrchestrationProjectShell>);

#[async_trait]
impl ProjectShells for Projects {
    async fn list(&self) -> Result<Vec<OrchestrationProjectShell>, Cause> {
        Ok(self.0.clone())
    }

    fn changes(&self, _: i64) -> BoxStream<'static, Result<ProjectChange, Cause>> {
        Box::pin(futures_util::stream::pending())
    }
}

pub struct Filled {
    pub store: Store,
    /// The runs of the log, where the server has them.
    pub runs: Option<Arc<LogRuns>>,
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

/// Puts upstream's rows in place of what the database holds: every row, or
/// with `threads` the rows of those threads and new events.
pub async fn load(store: &Store, tables: &Value, threads: Option<Vec<String>>) -> Result<()> {
    let tables: Vec<Table> = serde_json::from_value(tables.clone())?;
    store
        .write(move |tx| {
            for table in &tables {
                let delete = format!("DELETE FROM {}", table.table);
                match &threads {
                    None => {
                        tx.execute(&delete, [])?;
                    }
                    Some(_) if table.table == "orchestration_events" => {}
                    Some(threads) => {
                        for thread in threads {
                            tx.execute(&format!("{delete} WHERE thread_id = ?"), [thread])?;
                        }
                    }
                }
            }
            for table in &tables {
                let marks = vec!["?"; table.columns.len()].join(", ");
                let columns = table.columns.join(", ");
                let insert = format!("INSERT INTO {} ({columns}) VALUES ({marks})", table.table);
                for row in &table.rows {
                    tx.execute(&insert, params_from_iter(row.iter().map(sql)))?;
                }
            }
            Ok::<_, talia_store::Error>(())
        })
        .await
        .context("inserting upstream's rows")
}

impl Filled {
    pub async fn new(tables: &Value) -> Result<Self> {
        let directory = tempfile::tempdir()?;
        let store = Store::open(Options::new(StateDir::new(directory.path()))).await?;
        load(&store, tables, None).await?;
        Ok(Self {
            store,
            runs: None,
            _directory: directory,
        })
    }

    pub fn reader(&self, listed: &Value) -> Result<ShellReader> {
        Ok(ShellReader::new(
            self.store.clone(),
            Some(Arc::new(Projects(projects(listed)?))),
            Arc::new(ManualClock::at(1_767_000_000_000)),
        ))
    }

    /// The crate as a server holds it.
    pub fn app(&self, sink: &FakeSink, projects: Arc<dyn ProjectShells>) -> Result<App> {
        let host = Host {
            store: self.store.clone(),
            sink: sink.clone(),
            projects,
            runs: self.runs.clone(),
        };
        Ok(talia_app::assemble(&[&ShellFeature, &host])?)
    }
}

/// The runs of a log that was put back: `kept` ended at `at`, where this one, `now`, began.
pub fn restored(at: i64) -> Arc<LogRuns> {
    let runs = LogRuns::default();
    runs.begin(vec![("kept".to_owned(), 0)], ("now".to_owned(), at));
    Arc::new(runs)
}

/// The header [`Scopes`] reads a client's scopes from.
pub const SCOPES: &str = "x-test-scopes";

/// Lets in whoever says what they may do.
struct Scopes;

#[async_trait]
impl SessionCheck for Scopes {
    async fn authenticate(&self, parts: &Parts) -> Result<ClientSession, Response> {
        let scopes = parts.headers.get(SCOPES).and_then(|v| v.to_str().ok());
        let Some(scopes) = scopes else {
            return Err(StatusCode::UNAUTHORIZED.into_response());
        };
        Ok(ClientSession {
            scopes: scopes.split(' ').map(str::to_owned).collect(),
            ..ClientSession::default()
        })
    }

    async fn authenticate_for(
        &self,
        parts: &Parts,
        scope: talia_contracts::AuthEnvironmentScope,
    ) -> Result<ClientSession, Response> {
        let session = self.authenticate(parts).await?;
        if session.has_scope(scope.as_str()) {
            Ok(session)
        } else {
            Err(StatusCode::FORBIDDEN.into_response())
        }
    }

    async fn authenticate_upgrade(
        &self,
        parts: &Parts,
        _: TicketUse,
    ) -> Result<ClientSession, Response> {
        self.authenticate(parts).await
    }

    fn authorize(&self, _: &ClientSession, _: &str, _: &Value) -> Result<(), RpcError> {
        Ok(())
    }

    async fn connected(&self, _: &ClientSession) -> Connection {
        Connection::new(Default::default(), ())
    }
}

/// What the server and other features provide.
struct Host {
    store: Store,
    sink: FakeSink,
    projects: Arc<dyn ProjectShells>,
    runs: Option<Arc<LogRuns>>,
}

impl Feature for Host {
    fn name(&self) -> &'static str {
        "host"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<Store>(Arc::new(self.store.clone()));
        app.provides::<dyn EventSink>(Arc::new(self.sink.clone()));
        app.provides::<Env>(Arc::new(talia_kernel::testing::env()));
        app.provides::<dyn ProjectShells>(self.projects.clone());
        app.provides::<dyn SessionCheck>(Arc::new(Scopes));
        if let Some(runs) = &self.runs {
            app.provides::<LogRuns>(Arc::clone(runs));
        }
    }
}

/// Fails with the path of the first difference.
#[track_caller]
pub fn same(ours: &Value, theirs: &Value, label: &str) {
    if let Some(difference) = difference(ours, theirs, "$") {
        panic!("{label}: {difference}");
    }
}

fn difference(ours: &Value, theirs: &Value, path: &str) -> Option<String> {
    match (ours, theirs) {
        (Value::Object(a), Value::Object(b)) => {
            let missing = b.keys().find(|key| !a.contains_key(*key));
            if let Some(key) = missing {
                return Some(format!("{path}.{key} is missing, upstream has {}", b[key]));
            }
            a.iter().find_map(|(key, value)| match b.get(key) {
                None => Some(format!("{path}.{key} is extra: {value}")),
                Some(other) => difference(value, other, &format!("{path}.{key}")),
            })
        }
        (Value::Array(a), Value::Array(b)) => {
            let found = a.iter().zip(b).enumerate().find_map(|(at, (x, y))| {
                let name = x.get("id").and_then(Value::as_str).unwrap_or_default();
                difference(x, y, &format!("{path}[{at} {name}]"))
            });
            found.or_else(|| {
                (a.len() != b.len())
                    .then(|| format!("{path} has {} entries, upstream {}", a.len(), b.len()))
            })
        }
        _ => (ours != theirs).then(|| format!("{path}: {ours} against upstream's {theirs}")),
    }
}
