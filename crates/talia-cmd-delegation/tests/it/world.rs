//! A server with everything a decision needs, on the tables an answer starts
//! from, with its clock.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use talia_app::{App, Feature, Need, Phase, Registry, Want, assemble};
use talia_auth::SessionCheck;
use talia_cmd_control::CmdControl;
use talia_cmd_delegation::{CmdDelegation, Delegation};
use talia_cmd_message::CmdMessage;
use talia_cmd_queue::CmdQueue;
use talia_engine::EngineFeature;
use talia_fold::Fold;
use talia_kernel::{DelegationHooks, DispatchError, Dispatched, Dispatcher, Env, EventSink, Write};
use talia_kernel::{ImportedWork, LinkedEnvironments, ProjectFolders, RemoteTasks};
use talia_kernel::{PolicyResolver, Sessions};
use talia_kernel::{ProviderSnapshots, SettingsReader};
use talia_log::LogFeature;
use talia_model::*;
use talia_prims::{ManualClock, UuidSource};
use talia_provider::{AdapterCatalog, BackgroundCompactions};
use talia_reads::ReadsFeature;
use talia_recovery::CarryOn;
use talia_shell::ShellFeature;
use talia_store::rusqlite::types::Value as Sqlite;
use talia_store::rusqlite::{Row, params_from_iter};
use talia_store::{Options, StateDir, Store};
use tempfile::TempDir;

use crate::agents::{Agents, Alive, Folder};
use crate::callers::{Catalog, NoClients, Settings};
use crate::there::Linked;

pub fn answer(name: &str) -> Value {
    let path = format!(
        "{}/tests/upstream/expected/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"));
    let mut answer: Value = serde_json::from_str(&text).unwrap();
    // The tool's answer is put into talia's words where it goes out.
    let result = answer.get("result").cloned();
    talia_agent_names::told(&mut answer);
    if let Some(result) = result {
        answer["result"] = result;
    }
    for_people(&mut answer);
    answer
}

/// Within a stored row, which is JSON in a string, the line that people read.
fn for_people(value: &mut Value) {
    match value {
        Value::String(text) if text.contains("talia restarted and ") => {
            *text = text.replace("talia restarted and ", "T3 Code restarted and ");
        }
        Value::Array(values) => values.iter_mut().for_each(for_people),
        Value::Object(values) => values.values_mut().for_each(for_people),
        _ => {}
    }
}

/// Ids that look like UUIDs, one after the other.
#[derive(Default)]
struct Numbered(AtomicU64);

impl UuidSource for Numbered {
    fn v4(&self) -> String {
        let next = self.0.fetch_add(1, Ordering::Relaxed);
        format!("ffffffff-0000-4000-8000-{next:012x}")
    }
    fn v7(&self) -> String {
        let next = self.0.fetch_add(1, Ordering::Relaxed);
        format!("ffffffff-0000-7000-8000-{next:012x}")
    }
}

pub struct Services {
    pub dispatcher: Need<dyn Dispatcher>,
    pub delegation: Want<dyn DelegationHooks>,
    pub sink: Need<dyn EventSink>,
    /// The same handler again, for the events it reacts to.
    pub reactor: Delegation,
    /// What that handler was made of, for one that meets failures.
    pub own: talia_cmd_delegation::Services,
    /// Goes on with the turns that a restart cut off.
    pub carry_on: CarryOn,
}

/// What another server that the data came from still uses.
#[derive(Default)]
pub struct Shared {
    pub thread: AtomicBool,
    pub native_session: AtomicBool,
}

impl ImportedWork for Shared {
    fn has_thread(&self, _: &ThreadId) -> bool {
        self.thread.load(Ordering::Relaxed)
    }
    fn has_native_session(&self, _: &str) -> bool {
        self.native_session.load(Ordering::Relaxed)
    }
    fn has_folder(&self, _: &std::path::Path) -> bool {
        false
    }
}

/// What the rest of the server provides.
struct Rest {
    store: Arc<Store>,
    clock: ManualClock,
    agents: Arc<Agents>,
    sessions: Arc<Alive>,
    settings: Arc<Settings>,
    catalog: Arc<Catalog>,
    shared: Arc<Shared>,
    compactions: Arc<BackgroundCompactions>,
    /// The environments this one is linked to, if a case has any.
    linked: Option<Arc<Linked>>,
    services: Mutex<Option<Services>>,
}

impl Feature for Rest {
    fn name(&self) -> &'static str {
        "test"
    }
    fn register(&self, app: &mut Registry) {
        app.provides::<Store>(self.store.clone());
        app.provides(Arc::new(Env {
            clock: Arc::new(self.clock.clone()),
            uuids: Arc::new(Numbered::default()),
        }));
        app.provides::<dyn AdapterCatalog>(self.agents.clone());
        app.provides::<dyn PolicyResolver>(Arc::new(Folder));
        app.provides::<dyn Sessions>(self.sessions.clone());
        app.provides::<dyn SettingsReader>(self.settings.clone());
        app.provides::<dyn ProviderSnapshots>(self.catalog.clone());
        app.provides::<dyn SessionCheck>(Arc::new(NoClients));
        app.provides::<dyn ImportedWork>(self.shared.clone());
        app.provides(self.compactions.clone());
        if let Some(linked) = &self.linked {
            app.provides::<dyn LinkedEnvironments>(linked.clone());
            app.provides::<dyn RemoteTasks>(linked.clone());
            app.provides::<dyn ProjectFolders>(linked.clone());
        }
        let own = talia_cmd_delegation::Services {
            env: app.needs(),
            reads: app.needs(),
            sink: app.needs(),
            dispatcher: app.needs(),
            adapters: app.wants(),
            sessions: app.wants(),
            settings: app.wants(),
            shells: app.wants(),
            providers: app.wants(),
            worktrees: app.wants(),
            preparations: app.wants(),
            linked: app.wants(),
            remote_tasks: app.wants(),
            projects: app.wants(),
            compactions: app.wants(),
        };
        *self.services.lock().unwrap() = Some(Services {
            dispatcher: app.needs(),
            delegation: app.wants(),
            sink: app.needs(),
            reactor: Delegation::new(own.clone()),
            own,
            carry_on: CarryOn {
                env: app.needs(),
                reads: app.needs(),
                settings: app.needs(),
                dispatcher: app.needs(),
                delegation: app.wants(),
                imported: app.wants(),
                sessions: Want::absent(),
            },
        });
    }
}

pub struct World {
    pub services: Services,
    pub clock: ManualClock,
    pub shared: Arc<Shared>,
    pub compactions: Arc<BackgroundCompactions>,
    store: Arc<Store>,
    app: App,
    _home: TempDir,
}

impl World {
    pub async fn of(answer: &Value) -> Self {
        Self::linked(answer, None).await
    }

    pub async fn linked(answer: &Value, linked: Option<Arc<Linked>>) -> Self {
        let home = tempfile::tempdir().unwrap();
        let store = Store::open(Options::new(StateDir::new(home.path()))).await;
        let store = Arc::new(store.unwrap());
        fill(&store, &answer["before"]["tables"]).await;
        let now: Timestamp = serde_json::from_value(answer["now"].clone()).unwrap();
        let clock = ManualClock::at(now.epoch_millis());
        let rest = Rest {
            store: store.clone(),
            clock: clock.clone(),
            agents: Arc::new(Agents::of(answer)),
            sessions: Arc::new(Alive::of(answer)),
            settings: Arc::new(Settings::of(answer)),
            catalog: Arc::new(Catalog::of(answer)),
            shared: Arc::default(),
            compactions: Arc::default(),
            linked,
            services: Mutex::default(),
        };
        let app = assemble(&[
            &rest,
            &Fold,
            &LogFeature,
            &ReadsFeature,
            &CmdMessage,
            &CmdControl,
            &CmdQueue,
            &CmdDelegation,
            &EngineFeature,
            &ShellFeature,
        ]);
        let app = app.unwrap_or_else(|problems| panic!("{problems:?}"));
        Self {
            services: rest.services.lock().unwrap().take().unwrap(),
            clock,
            shared: rest.shared.clone(),
            compactions: rest.compactions.clone(),
            store,
            app,
            _home: home,
        }
    }

    pub async fn dispatch(&self, command: Command) -> Result<Dispatched, DispatchError> {
        let dispatcher = self.services.dispatcher.get();
        dispatcher.dispatch(command, Default::default()).await
    }

    /// Starts what sends wakes, and nothing else that starts with the server.
    pub async fn send_wakes(&self) {
        self.start(Phase::StartWorkers).await;
    }

    /// Starts the reactors and workers, as the server does.
    pub async fn start_engine(&self) {
        for (_, feature, hook) in &self.app.start {
            if *feature == "engine" {
                hook(Default::default()).await.unwrap();
            }
        }
    }

    /// What this crate does in one phase of the server's start.
    pub async fn start(&self, phase: Phase) {
        for (at, feature, hook) in &self.app.start {
            if *feature == "cmd-delegation" && *at == phase {
                hook(Default::default()).await.unwrap();
            }
        }
    }

    pub async fn last_sequence(&self) -> i64 {
        let rows = self.rows("SELECT max(sequence) AS last FROM orchestration_events");
        rows.await[0]["last"].as_i64().unwrap_or(0)
    }

    /// Waits until this many events have followed. What does not come fails the
    /// comparison after it.
    pub async fn wait_for(&self, from: i64, events: usize) {
        let all = async {
            while self.last_sequence().await < from + i64::try_from(events).unwrap() {
                tokio::task::yield_now().await;
            }
        };
        let _ = tokio::time::timeout(Duration::from_secs(5), all).await;
    }

    /// Waits until nothing follows any more. Every read lets the rest of the
    /// server go on.
    pub async fn quiet(&self) {
        let (mut last, mut same) = (self.last_sequence().await, 0);
        while same < 40 {
            let now = self.last_sequence().await;
            same = if now == last { same + 1 } else { 0 };
            last = now;
        }
    }

    /// Stores events that another part of the server reports.
    pub async fn store(&self, events: Vec<Event>) -> Vec<Arc<StoredEvent>> {
        let write = Write {
            events,
            ..Write::default()
        };
        self.services.sink.get().write(write).await.unwrap().events
    }

    pub async fn events_after(&self, sequence: i64) -> Vec<Value> {
        let query = format!(
            "SELECT * FROM orchestration_events WHERE sequence > {sequence} ORDER BY sequence"
        );
        self.rows(&query).await
    }

    /// The rows of a table, as upstream's tool writes them.
    pub async fn rows(&self, query: &str) -> Vec<Value> {
        let query = query.to_owned();
        let rows = self.store.read(move |connection| {
            let mut statement = connection.prepare(&query)?;
            let names = statement.column_names();
            let names: Vec<String> = names.map(str::to_owned).collect();
            let rows = statement.query_map([], |row| read_row(&names, row))?;
            Ok::<_, talia_store::Error>(rows.collect::<Result<Vec<_>, _>>()?)
        });
        rows.await.unwrap()
    }
}

fn read_row(names: &[String], row: &Row<'_>) -> Result<Value, talia_store::rusqlite::Error> {
    let mut out = serde_json::Map::new();
    for (index, name) in names.iter().enumerate() {
        let value = match row.get::<_, Sqlite>(index)? {
            Sqlite::Null => Value::Null,
            Sqlite::Integer(number) => json!(number),
            Sqlite::Real(number) => json!(number),
            Sqlite::Text(text) => json!(text),
            Sqlite::Blob(_) => json!("blob"),
        };
        out.insert(name.clone(), value);
    }
    Ok(Value::Object(out))
}

/// Puts the rows into a database this server's migrations made. Its triggers
/// have already run where the rows come from.
async fn fill(store: &Store, tables: &Value) {
    let tables = tables.as_object().unwrap().clone();
    let done = store.write(move |tx| -> Result<(), talia_store::Error> {
        let triggers = "SELECT name, sql FROM sqlite_master WHERE type = 'trigger'";
        let triggers = { tx.prepare(triggers)? }
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<(String, String)>, _>>()?;
        for (name, _) in &triggers {
            tx.execute_batch(&format!("DROP TRIGGER \"{name}\""))?;
        }
        for (name, rows) in &tables {
            tx.execute_batch(&format!("DELETE FROM \"{name}\""))?;
            for row in rows.as_array().unwrap() {
                let row = row.as_object().unwrap();
                let columns: Vec<&str> = row.keys().map(String::as_str).collect();
                let places = vec!["?"; columns.len()].join(", ");
                let columns = columns.join(", ");
                let sql = format!("INSERT INTO \"{name}\" ({columns}) VALUES ({places})");
                tx.execute(&sql, params_from_iter(row.values().map(column)))?;
            }
        }
        for (_, sql) in &triggers {
            tx.execute_batch(sql)?;
        }
        Ok(())
    });
    done.await.unwrap();
}

fn column(value: &Value) -> Sqlite {
    match value {
        Value::Null => Sqlite::Null,
        Value::Number(number) if number.is_i64() => Sqlite::Integer(number.as_i64().unwrap()),
        Value::Number(number) => Sqlite::Real(number.as_f64().unwrap()),
        Value::String(text) => Sqlite::Text(text.clone()),
        other => panic!("unexpected column value {other}"),
    }
}
