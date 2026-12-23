//! A server with this crate over upstream's rows.

use std::sync::{Arc, OnceLock};

use anyhow::{Context, Result};
use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};
use talia_app::{App, Feature, Need, Registry};
use talia_kernel::{Cause, Env, ProviderSnapshot, ProviderSnapshots, ThreadSearch, ThreadShells};
use talia_model::{ProviderInstanceId, ThreadId, ThreadShell};
use talia_prims::ManualClock;
use talia_search::SearchFeature;
use talia_store::rusqlite::params_from_iter;
use talia_store::rusqlite::types::Value as Sql;
use talia_store::{Options, StateDir, Store};
use tempfile::TempDir;

/// The sequence the recording's shell was at.
const SEQUENCE: i64 = 7;

#[derive(Deserialize)]
struct Table {
    table: String,
    columns: Vec<String>,
    rows: Vec<Vec<Value>>,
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

/// Rows that are only their ids: what they hold is the shell's to test.
struct Shells;

#[async_trait]
impl ThreadShells for Shells {
    async fn thread_shells(&self, _: &[ThreadId]) -> Result<Vec<ThreadShell>, Cause> {
        Ok(Vec::new())
    }

    async fn listed_rows(&self, ids: &[ThreadId]) -> Result<(Vec<Value>, i64), Cause> {
        let rows = ids.iter().map(|id| json!({ "id": id })).collect();
        Ok((rows, SEQUENCE))
    }
}

/// The providers as the recording had them.
struct Snapshots(Vec<ProviderSnapshot>);

#[async_trait]
impl ProviderSnapshots for Snapshots {
    fn current(&self) -> Vec<ProviderSnapshot> {
        self.0.clone()
    }

    async fn refresh(&self, _: &ProviderInstanceId) -> Vec<ProviderSnapshot> {
        self.current()
    }
}

struct Host {
    store: Store,
    now: i64,
    providers: Vec<ProviderSnapshot>,
    search: Arc<OnceLock<Need<dyn ThreadSearch>>>,
}

impl Feature for Host {
    fn name(&self) -> &'static str {
        "host"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<Store>(Arc::new(self.store.clone()));
        app.provides::<Env>(Arc::new(Env {
            clock: Arc::new(ManualClock::at(self.now)),
            uuids: talia_kernel::testing::env().uuids,
        }));
        app.provides::<dyn ThreadShells>(Arc::new(Shells));
        app.provides::<dyn ProviderSnapshots>(Arc::new(Snapshots(self.providers.clone())));
        let _ = self.search.set(app.needs::<dyn ThreadSearch>());
    }
}

pub struct Server {
    pub app: App,
    search: Arc<OnceLock<Need<dyn ThreadSearch>>>,
    store: Store,
    _directory: TempDir,
}

impl Server {
    pub async fn new(tables: &Value, now: i64) -> Result<Self> {
        Self::with_providers(tables, now, Vec::new()).await
    }

    pub async fn with_providers(
        tables: &Value,
        now: i64,
        providers: Vec<ProviderSnapshot>,
    ) -> Result<Self> {
        let directory = tempfile::tempdir()?;
        let store = Store::open(Options::new(StateDir::new(directory.path()))).await?;
        let tables = Vec::<Table>::deserialize(tables)?;
        store
            .write(move |tx| {
                for table in &tables {
                    tx.execute(&format!("DELETE FROM {}", table.table), [])?;
                    let marks = vec!["?"; table.columns.len()].join(", ");
                    let columns = table.columns.join(", ");
                    let insert =
                        format!("INSERT INTO {} ({columns}) VALUES ({marks})", table.table);
                    for row in &table.rows {
                        tx.execute(&insert, params_from_iter(row.iter().map(sql)))?;
                    }
                }
                Ok::<_, talia_store::Error>(())
            })
            .await
            .context("inserting upstream's rows")?;
        let search = Arc::new(OnceLock::new());
        let host = Host {
            store: store.clone(),
            now,
            providers,
            search: search.clone(),
        };
        let app = talia_app::assemble(&[&SearchFeature, &host])?;
        Ok(Self {
            app,
            search,
            store,
            _directory: directory,
        })
    }

    /// Changes the database as a later event would.
    pub async fn write(&self, statements: &'static str) -> Result<()> {
        self.store
            .write(move |tx| {
                tx.execute_batch(statements)?;
                Ok::<_, talia_store::Error>(())
            })
            .await
            .context("changing the database")?;
        Ok(())
    }

    pub async fn copy_to(&self, path: String) -> Result<()> {
        self.store
            .read(move |conn| {
                conn.execute("VACUUM INTO ?1", [path])?;
                Ok::<_, talia_store::Error>(())
            })
            .await?;
        Ok(())
    }

    pub fn search(&self) -> Result<Arc<dyn ThreadSearch>> {
        Ok(self.search.get().context("registered")?.get().clone())
    }
}
