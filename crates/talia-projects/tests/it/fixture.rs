//! A server with the project feature, a made-up settings store and a made-up
//! thread dispatcher, over the folders of `upstream/scenario.mjs`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command as Process;
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Result, anyhow, ensure};
use async_trait::async_trait;
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value};
use talia_app::{
    App, ClientSession, Feature, Phase, Registry, RpcError, RpcRequest, ServerOptions, Want,
    assemble,
};
use talia_auth::{Connection, SessionCheck, TicketUse};
use talia_kernel::testing::CountingUuids;
use talia_kernel::{
    Cause, DispatchError, DispatchOptions, Dispatched, Dispatcher, Env, KeyedLocks, PendingUploads,
    ProjectClones, ProjectFolders, ProjectSettings, ProjectSettingsChange, RepositoryCloner,
    ThreadGuard,
};
use talia_model::{ClientCommand, Command, ProjectId, ThreadId};
use talia_prims::ManualClock;
use talia_projects::{Projects, ProjectsFeature};
use talia_shell::ProjectShells;
use talia_store::rusqlite::params;
use talia_store::{Options, StateDir, Store};

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The overrides of each project, merged as `talia-settings` has to.
#[derive(Default)]
pub struct Settings {
    pub entries: Mutex<BTreeMap<String, Map<String, Value>>>,
}

#[async_trait]
impl ProjectSettings for Settings {
    async fn update(&self, id: &ProjectId, change: ProjectSettingsChange) -> Result<(), Cause> {
        let mut entries = locked(&self.entries);
        let entry = entries.entry(id.as_str().to_owned()).or_default();
        let mut set = |key: &str, value: Option<Value>| match value {
            Some(Value::Null) => {
                entry.remove(key);
            }
            Some(value) => {
                entry.insert(key.to_owned(), value);
            }
            None => {}
        };
        let value = |value| serde_json::to_value(value).map_err(talia_kernel::cause);
        set(
            "defaultProjectScripts",
            change
                .scripts
                .map(|scripts| serde_json::to_value(scripts).map_err(talia_kernel::cause))
                .transpose()?,
        );
        set(
            "defaultModelSelection",
            change.default_model_selection.map(value).transpose()?,
        );
        set(
            "defaultThreadEnvMode",
            change
                .default_thread_env_mode
                .map(|mode| serde_json::to_value(mode).map_err(talia_kernel::cause))
                .transpose()?,
        );
        set("defaultAutoPull", change.auto_pull.map(Value::Bool));
        entries.retain(|_, entry| !entry.is_empty());
        Ok(())
    }

    async fn clear(&self, id: &ProjectId) -> Result<(), Cause> {
        locked(&self.entries).remove(id.as_str());
        Ok(())
    }
}

/// Deletes a thread's row and logs one event, as the engine does.
pub struct Threads {
    store: Store,
    locks: KeyedLocks<ThreadId>,
    pub deleted: Mutex<Vec<String>>,
}

#[async_trait]
impl Dispatcher for Threads {
    async fn dispatch(
        &self,
        command: Command,
        _options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        let Command::Client(command) = command else {
            panic!("projects only send client commands");
        };
        let ClientCommand::ThreadDelete(delete) = *command else {
            panic!("projects only delete threads");
        };
        let thread = delete.thread_id.as_str().to_owned();
        assert_eq!(
            delete.command_id.as_str().split(":delete-thread:").nth(1),
            Some(thread.as_str())
        );
        locked(&self.deleted).push(thread.clone());
        let sequence = self
            .store
            .write(move |tx| log_thread_event(tx, &thread, "thread.deleted"))
            .await
            .expect("the thread is deleted");
        Ok(Dispatched {
            sequence,
            events: Vec::new(),
            replayed: false,
        })
    }

    async fn lock_thread(&self, thread_id: &ThreadId) -> ThreadGuard {
        self.locks.thread(thread_id.clone()).await
    }
}

fn log_thread_event(
    conn: &talia_store::rusqlite::Connection,
    thread: &str,
    kind: &str,
) -> talia_store::Result<i64> {
    if kind == "thread.deleted" {
        conn.execute(
            "UPDATE orchestration_v2_projection_threads SET deleted_at = '2026-01-02' \
             WHERE thread_id = ?1",
            [thread],
        )?;
    }
    let sequence = conn.query_row(
        "INSERT INTO orchestration_events (
           event_id, aggregate_kind, stream_id, stream_version, event_type, occurred_at,
           actor_kind, payload_json, metadata_json, application_event_version)
         VALUES ('event:' || ?1 || ':' || ?2, 'thread', ?1,
           (SELECT COUNT(*) FROM orchestration_events WHERE stream_id = ?1),
           ?2, '2026-01-02', 'client', '{}', '{}', 2)
         RETURNING sequence",
        params![thread, kind],
        |row| row.get(0),
    )?;
    Ok(sequence)
}

/// Names the scopes of a request's session; without it there is none.
pub const SCOPES: &str = "x-test-scopes";

pub struct Scopes;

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

/// The uploads that arrived: files of a folder, by their ids.
struct Uploads(PathBuf);

#[async_trait]
impl PendingUploads for Uploads {
    async fn create_url(&self, _: &Value) -> Result<Value, Cause> {
        Err(talia_kernel::cause("not asked for"))
    }

    fn is_pending(&self, id: &str) -> bool {
        id.starts_with("pending-")
    }

    async fn path(&self, id: &str) -> Option<PathBuf> {
        let path = self.0.join(id);
        (self.is_pending(id) && path.exists()).then_some(path)
    }

    async fn delete(&self, _: &str) {}
}

/// Provides what the project feature needs and takes what it provides.
struct Around {
    store: Store,
    env: Env,
    options: ServerOptions,
    settings: Arc<Settings>,
    threads: Arc<Threads>,
    cloner: Option<Arc<dyn RepositoryCloner>>,
    taken: Mutex<Option<Taken>>,
}

#[derive(Clone)]
struct Taken {
    projects: Want<Projects>,
    folders: Want<dyn ProjectFolders>,
    shells: Want<dyn ProjectShells>,
    clones: Want<dyn ProjectClones>,
}

impl Feature for Around {
    fn name(&self) -> &'static str {
        "around"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<Store>(Arc::new(self.store.clone()));
        app.provides::<Env>(Arc::new(self.env.clone()));
        app.provides::<ServerOptions>(Arc::new(self.options.clone()));
        app.provides::<dyn ProjectSettings>(Arc::clone(&self.settings) as _);
        app.provides::<dyn Dispatcher>(Arc::clone(&self.threads) as _);
        app.provides::<dyn SessionCheck>(Arc::new(Scopes));
        app.provides::<dyn PendingUploads>(Arc::new(Uploads(self.options.state_dir.clone())));
        if let Some(cloner) = &self.cloner {
            app.provides::<dyn RepositoryCloner>(Arc::clone(cloner));
        }
        *locked(&self.taken) = Some(Taken {
            projects: app.wants(),
            folders: app.wants(),
            shells: app.wants(),
            clones: app.wants(),
        });
    }
}

pub struct Server {
    /// Removed with the server.
    _directory: tempfile::TempDir,
    /// The data folder, where uploads arrive too.
    pub state: PathBuf,
    /// The directory that stands for `{root}`.
    pub root: String,
    pub store: Store,
    pub clock: ManualClock,
    pub settings: Arc<Settings>,
    pub threads: Arc<Threads>,
    pub app: App,
    pub projects: Arc<Projects>,
    pub folders: Arc<dyn ProjectFolders>,
    pub shells: Arc<dyn ProjectShells>,
    pub clones: Arc<dyn ProjectClones>,
}

fn git(cwd: &Path, home: &Path, argv: &[&str]) -> Result<()> {
    let mut command = Process::new("git");
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    let output = command
        .args(argv)
        .current_dir(cwd)
        .env("HOME", home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()?;
    ensure!(
        output.status.success(),
        "git {argv:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

fn plant(root: &Path, home: &Path, tree: &Value) -> Result<()> {
    for entry in tree.as_array().ok_or_else(|| anyhow!("no tree"))? {
        let kind = entry[0].as_str().unwrap_or_default();
        let path = entry[1].as_str().unwrap_or_default();
        let target = root.join(path);
        match kind {
            "mkdir" => std::fs::create_dir_all(&target)?,
            "write" => std::fs::write(&target, entry[2].as_str().unwrap_or_default())?,
            "symlink" => {
                let link = root.join(entry[2].as_str().unwrap_or_default());
                std::os::unix::fs::symlink(&target, link)?;
            }
            _ => {
                let argv: Vec<&str> = entry[2]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                git(&target, home, &argv)?;
            }
        }
    }
    Ok(())
}

pub fn recorded() -> Result<Value> {
    Ok(serde_json::from_str(include_str!(
        "../fixtures/projects.json"
    ))?)
}

impl Server {
    /// Started in `{root}/<cwd>`.
    pub async fn new(cwd: &str, auto_bootstrap: bool) -> Result<Self> {
        Self::assembled(cwd, auto_bootstrap, None).await
    }

    /// One whose repositories are cloned by `cloner`.
    pub async fn cloning(cloner: Arc<dyn RepositoryCloner>) -> Result<Self> {
        Self::assembled("a", false, Some(cloner)).await
    }

    async fn assembled(
        cwd: &str,
        auto_bootstrap: bool,
        cloner: Option<Arc<dyn RepositoryCloner>>,
    ) -> Result<Self> {
        let directory = tempfile::tempdir()?;
        let base = directory.path().canonicalize()?;
        let root = base.join("root");
        let home = base.join("home");
        let state = base.join("state");
        for folder in [&root, &home, &state] {
            std::fs::create_dir(folder)?;
        }
        plant(&root, &home, &recorded()?["tree"])?;
        let store = Store::open(Options::new(StateDir::new(&state))).await?;
        let clock = ManualClock::at(0);
        let settings = Arc::new(Settings::default());
        let threads = Arc::new(Threads {
            store: store.clone(),
            locks: KeyedLocks::default(),
            deleted: Mutex::default(),
        });
        let around = Around {
            store: store.clone(),
            env: Env {
                clock: Arc::new(clock.clone()),
                uuids: Arc::new(CountingUuids::default()),
            },
            options: ServerOptions {
                host: None,
                port: 0,
                base_dir: base.clone(),
                state_dir: state.clone(),
                cwd: root.join(cwd),
                static_dir: None,
                no_browser: true,
                auto_bootstrap_project_from_cwd: auto_bootstrap,
            },
            settings: Arc::clone(&settings),
            threads: Arc::clone(&threads),
            cloner,
            taken: Mutex::default(),
        };
        let app = assemble(&[&around, &ProjectsFeature]).map_err(|error| anyhow!("{error}"))?;
        let taken = locked(&around.taken)
            .clone()
            .ok_or_else(|| anyhow!("not registered"))?;
        let provided = || anyhow!("the feature provides it");
        Ok(Self {
            root: root.to_string_lossy().into_owned(),
            _directory: directory,
            state,
            store,
            clock,
            settings,
            threads,
            app,
            projects: Arc::clone(taken.projects.get().ok_or_else(provided)?),
            folders: Arc::clone(taken.folders.get().ok_or_else(provided)?),
            shells: Arc::clone(taken.shells.get().ok_or_else(provided)?),
            clones: Arc::clone(taken.clones.get().ok_or_else(provided)?),
        })
    }

    /// Runs the start hooks of the phase the bootstrap project belongs to.
    pub async fn start(&self) -> Result<()> {
        for (phase, _, hook) in &self.app.start {
            if *phase == Phase::Welcome {
                hook(Default::default())
                    .await
                    .map_err(|error| anyhow!("{error}"))?;
            }
        }
        Ok(())
    }

    /// `value` with `{root}` filled in.
    pub fn filled(&self, value: &Value) -> Result<Value> {
        Ok(serde_json::from_str(
            &value.to_string().replace("{root}", &self.root),
        )?)
    }

    /// `value` with the temporary directory replaced by `{root}`.
    pub fn blanked(&self, value: &Value) -> Result<Value> {
        Ok(serde_json::from_str(
            &value.to_string().replace(&self.root, "{root}"),
        )?)
    }

    pub async fn mutate(&self, payload: Value) -> Result<Value, RpcError> {
        self.app
            .rpc
            .call(RpcRequest::local("projects.mutate", payload))
            .await
    }

    /// Writes the threads a scenario step names, with one event each.
    pub async fn seed(&self, threads: &Value) -> Result<()> {
        let threads = threads.clone();
        self.store
            .write(move |tx| {
                for thread in threads.as_array().into_iter().flatten() {
                    let id = thread["id"].as_str().unwrap_or_default();
                    let minute = thread["minute"].as_i64().unwrap_or_default();
                    let at = format!("2026-01-02T00:{minute:02}:00.000Z");
                    let side = thread["sideChat"] == true;
                    let lineage = serde_json::json!({
                        "lineage": {
                            "relationshipToParent": if side { Some("fork") } else { None },
                            "sideChat": side,
                        }
                    });
                    tx.execute(
                        "INSERT INTO orchestration_v2_projection_threads (
                           thread_id, project_id, title, default_provider, runtime_mode,
                           interaction_mode, created_at, updated_at, archived_at, deleted_at,
                           payload_json)
                         VALUES (?1, ?2, ?1, 'x', 'full-access', 'default', ?3, ?3, ?4, ?5, ?6)",
                        params![
                            id,
                            thread["projectId"].as_str(),
                            at,
                            (thread["archived"] == true).then_some(&at),
                            (thread["deleted"] == true).then_some(&at),
                            lineage.to_string(),
                        ],
                    )?;
                    log_thread_event(tx, id, "thread.created")?;
                }
                Ok::<_, talia_store::Error>(())
            })
            .await?;
        Ok(())
    }
}
