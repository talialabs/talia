//! The settings as the server holds them (`serverSettings.ts`,
//! `ServerSettingsService`).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};
use std::task::Poll;

use futures_util::stream::{self, BoxStream};
use serde_json::{Value, json};
use talia_app::RpcError;
use talia_contracts::ServerSettings;
use talia_kernel::{
    ProjectSettingsChange, SettingsReader, encode_update_secrets, encode_variable_secrets,
};
use talia_store::Store;
use tokio::sync::broadcast::{self, error::RecvError};

use crate::client::{SettingsClient, redact};
use crate::database::{self, Rows};
use crate::decode::{DecodedFile, FileFailure, decode_settings_file};
use crate::error::ServerSettingsError;
use crate::file;
use crate::instances::resolve_text_generation_provider;
use crate::mcp;
use crate::migrate::{
    fold_legacy_project_settings, migrate_legacy_provider_settings, migrate_legacy_source_control,
    migrate_provider_display_names, normalize_provider_instances, with_idle_compaction,
};
use crate::patch;
use crate::schema;
use crate::secret_store::{SecretError, SecretFiles};
use crate::slots::{self, Mapped, SecretSlot, map_secrets};
use crate::sparse;
use crate::value::{Object, object, object_mut, str_at};
use crate::write::persist;

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("{}: {source}", path.display())]
    Read { path: PathBuf, source: io::Error },
    #[error("{}: {source}", path.display())]
    Write { path: PathBuf, source: io::Error },
    #[error(transparent)]
    Secret(#[from] SecretError),
    #[error(transparent)]
    Database(#[from] talia_store::Error),
    /// The settings do not fit their own schema.
    #[error("settings do not fit their schema: {0}")]
    Schema(String),
    #[error("reading the settings did not finish: {0}")]
    Task(#[from] tokio::task::JoinError),
}

impl From<schema::Failed> for SettingsError {
    fn from(error: schema::Failed) -> Self {
        Self::Schema(error.to_string())
    }
}

/// The settings file as it was last read.
#[derive(Clone, Debug)]
pub(crate) struct Loaded {
    /// As the file holds them after migration: secrets redacted or inline.
    pub settings: Value,
    /// The file was rejected; it stays on disk for the user to repair.
    pub failure: Option<FileFailure>,
}

fn read_file(path: &Path) -> Result<DecodedFile, SettingsError> {
    match fs::read(path) {
        Ok(bytes) => Ok(decode_settings_file(&String::from_utf8_lossy(&bytes))?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(DecodedFile {
            settings: schema::default_settings()?,
            legacy: None,
            failure: None,
        }),
        Err(source) => Err(SettingsError::Read {
            path: path.to_owned(),
            source,
        }),
    }
}

/// Why a server would reject the settings file at `path`, if it would. Reads
/// only (`talia doctor`).
///
/// # Errors
///
/// The file cannot be read.
pub fn file_failure(path: &Path) -> Result<Option<FileFailure>, SettingsError> {
    Ok(read_file(path)?.failure)
}

/// The settings the file at `path` says, or the defaults without one. Reads
/// only (`talia feedback list`).
///
/// # Errors
///
/// The file cannot be read.
pub fn file_settings(path: &Path) -> Result<Value, SettingsError> {
    Ok(read_file(path)?.settings)
}

/// Values written into the file beside their field move to the secret store.
/// Environment variables stay as written.
fn move_inline_secrets(settings: &mut Value, secrets: &SecretFiles) -> bool {
    let mut pending = Vec::new();
    map_secrets(&mut settings.clone(), &mut |slot| {
        if !slot.environment && !slot.redacted && !slot.value.is_empty() {
            pending.push((slot.secret_name.clone(), slot.value.clone()));
        }
        keep(slot)
    });
    let mut moved = HashSet::new();
    for (name, value) in pending {
        match secrets.set(&name, value.as_bytes()) {
            Ok(()) => {
                moved.insert(name);
            }
            Err(error) => {
                tracing::warn!(%error, "failed to move a settings secret into the secret store");
            }
        }
    }
    if moved.is_empty() {
        return false;
    }
    map_secrets(settings, &mut |slot| {
        if moved.contains(&slot.secret_name) {
            Mapped {
                value: String::new(),
                redacted: true,
            }
        } else {
            keep(slot)
        }
    });
    true
}

fn keep(slot: SecretSlot) -> Mapped {
    Mapped {
        value: slot.value,
        redacted: slot.redacted,
    }
}

/// `loadSettingsFromDisk`. With the old database's `rows`, what a migration
/// changes is written back, as upstream does; without them nothing on disk is
/// touched.
pub(crate) fn load(
    path: &Path,
    secrets: &SecretFiles,
    rows: Option<&Rows>,
) -> Result<Loaded, SettingsError> {
    let DecodedFile {
        mut settings,
        legacy,
        failure,
    } = read_file(path)?;
    if let Some(failure) = &failure {
        tracing::warn!(
            path = %path.display(),
            issues = %failure.message,
            "failed to parse settings.json, using defaults"
        );
    }
    with_idle_compaction(&mut settings);
    let providers = legacy.as_ref().and_then(|l| object(l, "providers"));
    if let Some(providers) = providers {
        let history = rows.map_or(&[][..], |rows| &rows.history);
        migrate_legacy_provider_settings(&mut settings, providers, history);
    }
    normalize_provider_instances(&mut settings);
    migrate_provider_display_names(&mut settings);
    // A rejected file stays on disk for the user to repair.
    let Some(rows) = rows.filter(|_| failure.is_none()) else {
        forget_missing_mcp_secrets(&mut settings, secrets);
        return Ok(Loaded { settings, failure });
    };

    let folded = fold_legacy_project_settings(&mut settings, &rows.projects);
    let mut migrated = settings.clone();
    let moves = legacy
        .as_ref()
        .map(|legacy| migrate_legacy_source_control(&mut migrated, legacy))
        .unwrap_or_default();
    // Retired keys go only once their secrets are copied; a failure tries again
    // on the next load.
    let mut copied = true;
    for secret in &moves {
        let copy = secrets.get(&secret.from).and_then(|value| match value {
            Some(value) => secrets.set(&secret.to, &value),
            None => Ok(()),
        });
        if let Err(error) = copy {
            tracing::warn!(%error, "failed to copy a source control secret to its new name");
            copied = false;
        }
    }
    let source_control = copied
        && legacy.as_ref().is_some_and(|legacy| {
            legacy.get("bitbucket").is_some() || legacy.get("github").is_some()
        });
    if source_control {
        settings = migrated;
    }
    let inline = move_inline_secrets(&mut settings, secrets);
    let forgotten = forget_missing_mcp_secrets(&mut settings, secrets);
    if folded || inline || forgotten || providers.is_some() || source_control {
        file::write(path, &settings)?;
        if source_control {
            for secret in &moves {
                if let Err(error) = secrets.remove(&secret.from) {
                    tracing::warn!(%error, "failed to remove a moved secret");
                }
            }
        }
    }
    Ok(Loaded { settings, failure })
}

/// A redacted value of an MCP server with nothing stored shows as empty, so the
/// file stops claiming a secret the server cannot be sent. Values written into
/// the file stay as written. A failed read counts as stored.
fn forget_missing_mcp_secrets(settings: &mut Value, secrets: &SecretFiles) -> bool {
    let stored: HashSet<String> = mcp::names(settings)
        .into_iter()
        .filter(|name| !matches!(secrets.get(name), Ok(None)))
        .collect();
    let missing = mcp::forget_missing(settings, &stored);
    if !missing.is_empty() {
        tracing::warn!(variables = ?missing, "MCP server secrets missing from the secret store");
    }
    !missing.is_empty()
}

/// Fills the redacted secrets in from the secret files.
pub(crate) fn materialize(settings: &Value, secrets: &SecretFiles) -> Result<Value, SettingsError> {
    let mut wanted = Vec::new();
    map_secrets(&mut settings.clone(), &mut |slot| {
        if slot.sensitive && slot.redacted {
            wanted.push(slot.secret_name.clone());
        }
        keep(slot)
    });
    let mut stored = HashMap::new();
    for name in wanted {
        let value = secrets
            .get(&name)?
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_default();
        stored.insert(name, value);
    }
    let mut materialized = settings.clone();
    map_secrets(&mut materialized, &mut |slot| Mapped {
        value: if slot.sensitive && slot.redacted {
            stored.get(&slot.secret_name).cloned().unwrap_or_default()
        } else {
            slot.value
        },
        redacted: slot.sensitive && slot.environment && slot.redacted,
    });
    let mut stored = HashMap::new();
    for name in mcp::names(settings) {
        if let Some(value) = secrets.get(&name)? {
            stored.insert(name, String::from_utf8_lossy(&value).into_owned());
        }
    }
    mcp::materialize(&mut materialized, &stored);
    Ok(materialized)
}

pub(crate) fn typed(settings: &Value) -> Result<ServerSettings, SettingsError> {
    let mut settings = settings.clone();
    let instances = object_mut(&mut settings, "providerInstances");
    for instance in instances.into_iter().flat_map(Object::values_mut) {
        encode_variable_secrets(instance);
    }
    serde_json::from_value(settings).map_err(|error| SettingsError::Schema(error.to_string()))
}

/// What a reader sees.
#[derive(Clone)]
pub(crate) struct Snapshot {
    /// Secrets filled in, the text generator resolved.
    pub value: Value,
    pub typed: Arc<ServerSettings>,
}

/// `serverSettings.ts`'s effective settings of one loaded file.
pub(crate) fn effective(loaded: &Loaded, secrets: &SecretFiles) -> Result<Snapshot, SettingsError> {
    snapshot(materialize(&loaded.settings, secrets)?)
}

fn snapshot(mut value: Value) -> Result<Snapshot, SettingsError> {
    resolve_text_generation_provider(&mut value);
    let typed = Arc::new(typed(&value)?);
    Ok(Snapshot { value, typed })
}

#[derive(Clone)]
pub(crate) struct State {
    pub loaded: Loaded,
    pub snapshot: Snapshot,
}

/// The settings of one state folder.
pub struct SettingsService {
    path: PathBuf,
    secrets: SecretFiles,
    database: Option<Arc<Store>>,
    state: RwLock<Option<State>>,
    /// Held while the file is read for good or written.
    writes: Arc<tokio::sync::Mutex<()>>,
    /// The settings after each change, as [`Snapshot::value`].
    changes: broadcast::Sender<Arc<Value>>,
    /// Told after each write of its own, which the watcher reads again as it
    /// does everybody's.
    pub(crate) wrote: tokio::sync::Notify,
}

/// Changes a slow subscriber may be behind; each holds all the settings, so it
/// only needs the latest.
const CHANGES_HELD: usize = 16;

impl SettingsService {
    #[must_use]
    pub fn new(state_dir: &Path) -> Self {
        Self {
            path: state_dir.join("settings.json"),
            secrets: SecretFiles::new(state_dir),
            database: None,
            state: RwLock::new(None),
            writes: Arc::default(),
            changes: broadcast::Sender::new(CHANGES_HELD),
            wrote: tokio::sync::Notify::new(),
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// The database whose old tables two migrations read.
    #[must_use]
    pub fn with_database(mut self, database: Arc<Store>) -> Self {
        self.database = Some(database);
        self
    }

    fn state(&self) -> Option<State> {
        self.state
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn set_state(&self, state: State) {
        *self.state.write().unwrap_or_else(PoisonError::into_inner) = Some(state);
    }

    /// Reads the file, migrates it and keeps what it says.
    ///
    /// # Errors
    ///
    /// A file, secret or database that is there and cannot be read, or a failed
    /// write of a migrated file. The settings held stay as they were, but old
    /// tool calls are no longer deleted.
    pub async fn load(self: &Arc<Self>) -> Result<(), SettingsError> {
        let _writes = self.writes.lock().await;
        self.reload().await
    }

    /// [`Self::load`] for whoever holds `writes`.
    async fn reload(self: &Arc<Self>) -> Result<(), SettingsError> {
        let read = self.read_file().await;
        if read.is_err()
            && let Some(state) = &mut *self.state.write().unwrap_or_else(PoisonError::into_inner)
        {
            // What it deletes does not come back: only what the file says now counts.
            Arc::make_mut(&mut state.snapshot.typed).delete_old_tool_calls = None;
        }
        read
    }

    async fn read_file(self: &Arc<Self>) -> Result<(), SettingsError> {
        let rows = match &self.database {
            Some(database) => database::read(database).await?,
            None => Rows::default(),
        };
        let service = self.clone();
        tokio::task::spawn_blocking(move || {
            let loaded = load(&service.path, &service.secrets, Some(&rows))?;
            let snapshot = effective(&loaded, &service.secrets)?;
            service.set_state(State { loaded, snapshot });
            Ok(())
        })
        .await?
    }

    /// Reads the file after it changed on disk and tells the subscribers; the
    /// server does this by itself once started.
    ///
    /// # Errors
    ///
    /// As [`Self::load`].
    pub async fn revalidate(self: &Arc<Self>) -> Result<(), SettingsError> {
        let _writes = self.writes.lock().await;
        self.reload().await?;
        self.announce();
        Ok(())
    }

    fn announce(&self) {
        if let Some(state) = self.state() {
            // Nobody listening is not a failure.
            let _ = self.changes.send(Arc::new(state.snapshot.value));
        }
    }

    /// Makes `edit` of the stored settings the settings, and gives what a
    /// reader now sees. Changes are written in the order in which they were
    /// first polled, as upstream's are.
    pub(crate) async fn change(
        self: &Arc<Self>,
        edit: impl FnOnce(&Value) -> Result<Value, ServerSettingsError> + Send + 'static,
    ) -> Result<Value, ServerSettingsError> {
        let service = self.clone();
        // The place in the queue is taken here and not in the task: tasks do not
        // start in the order they were spawned, and an older value would then
        // be written over a newer one. A spent budget must not cost the place.
        let mut turn = Box::pin(tokio::task::unconstrained(self.writes.clone().lock_owned()));
        let first = std::future::poll_fn(|cx| Poll::Ready(turn.as_mut().poll(cx))).await;
        // It goes through even when whoever asked for it goes away.
        let task = tokio::spawn(async move {
            let _writes = match first {
                Poll::Ready(writes) => writes,
                Poll::Pending => turn.await,
            };
            service
                .reload()
                .await
                .map_err(|error| ServerSettingsError::loading(&error, &service.path))?;
            let writer = service.clone();
            let written = tokio::task::spawn_blocking(move || writer.commit(edit)).await;
            written.map_err(|error| {
                ServerSettingsError::new("write-file", &service.path).because("Error", error)
            })?
        });
        match task.await {
            Ok(changed) => changed,
            Err(error) => {
                Err(ServerSettingsError::new("write-file", &self.path).because("Error", error))
            }
        }
    }

    fn commit(
        &self,
        edit: impl FnOnce(&Value) -> Result<Value, ServerSettingsError>,
    ) -> Result<Value, ServerSettingsError> {
        let failed = |error| ServerSettingsError::loading(&error, &self.path);
        let current = self.held().map_err(failed)?.loaded;
        // A rejected file is not written over.
        if let Some(failure) = &current.failure {
            return Err(ServerSettingsError::new("read-file", &self.path)
                .because(&failure.name, &failure.message));
        }
        let updated = edit(&current.settings)?;
        let persisted = persist(&self.path, &self.secrets, &current.settings, updated)?;
        let snapshot = snapshot(persisted.materialized).map_err(failed)?;
        let value = snapshot.value.clone();
        self.set_state(State {
            loaded: Loaded {
                settings: persisted.settings,
                failure: None,
            },
            snapshot,
        });
        self.announce();
        self.wrote.notify_one();
        Ok(value)
    }

    /// `server.updateSettings`: takes the payload as a client sent it and
    /// answers with the settings as `client` may see them.
    ///
    /// # Errors
    ///
    /// `Die` for a payload that does not decode, `Fail` with upstream's
    /// `ServerSettingsError` otherwise.
    pub async fn update(
        self: &Arc<Self>,
        payload: &Value,
        client: SettingsClient,
    ) -> Result<Value, RpcError> {
        // The server hands it over decoded, and a decoded variable that names a
        // secret does not decode again.
        let mut payload = payload.clone();
        encode_update_secrets(&mut payload);
        let payload = schema::decode("rpc:server.updateSettings:payload", &payload)
            .map_err(|error| RpcError::Die(error.to_string()))?;
        let change = payload.get("patch").cloned().unwrap_or_else(|| json!({}));
        let mutation = payload.get("providerInstanceMutation").cloned();
        let changed = self
            .patched(change, mutation)
            .await
            .map_err(|error| RpcError::Fail(error.wire()))?;
        let answer =
            client_form(&changed, client).map_err(|error| RpcError::Die(error.to_string()))?;
        Ok(if sparse::asked(&payload, "sparseResult") {
            json!({ "_tag": "SparseServerSettings", "settings": sparse::sparse(&answer) })
        } else {
            answer
        })
    }

    /// `updateSettings` of the service: a patch of the server itself may also
    /// remember a tool that is always allowed, which no client can send.
    ///
    /// # Errors
    ///
    /// As [`Self::update`].
    pub(crate) async fn patch(
        self: &Arc<Self>,
        patch: &Value,
    ) -> Result<Value, ServerSettingsError> {
        let patch = schema::decode("ServerSettingsPatch", patch).map_err(|error| {
            ServerSettingsError::new("normalize", &self.path).because("SchemaError", error)
        })?;
        self.patched(patch, None).await
    }

    async fn patched(
        self: &Arc<Self>,
        change: Value,
        mutation: Option<Value>,
    ) -> Result<Value, ServerSettingsError> {
        let path = self.path.clone();
        self.change(move |current| {
            ensure_secret_provider_writes(&change, &path)?;
            if let Some(mutation) = &mutation {
                refuse_taken_instance(current, mutation, &path)?;
            }
            let mut next = patch::apply(current, &change);
            if let Some(mutation) = &mutation {
                let defaults = schema::default_settings().map_err(|error| {
                    ServerSettingsError::new("normalize", &path).because("Error", error)
                })?;
                patch::mutate_provider_instance(&mut next, mutation, &defaults);
            }
            Ok(next)
        })
        .await
    }

    /// [`talia_kernel::SignInStore::save_sign_in`].
    ///
    /// # Errors
    ///
    /// As [`Self::update`].
    pub async fn save_sign_in(
        self: &Arc<Self>,
        kind: &str,
        host: &str,
        session: Option<String>,
        replacing: Option<String>,
    ) -> Result<Option<String>, ServerSettingsError> {
        let secrets = self.secrets.clone();
        let path = self.path.clone();
        let (kind, host) = (kind.to_owned(), slots::host_key(host));
        let saved = {
            let (kind, host) = (kind.clone(), host.clone());
            move |settings: &Value| {
                settings["sourceControlHosts"][&kind]["signIns"][&host]
                    .as_str()
                    .map(str::to_owned)
            }
        };
        let was = saved.clone();
        let changed = self
            .change(move |current| {
                if let Some(replacing) = &replacing {
                    let filled = materialize(current, &secrets).map_err(|error| {
                        ServerSettingsError::new("read-secret", &path).because("Error", error)
                    })?;
                    if was(&filled).as_ref() != Some(replacing) {
                        return Ok(current.clone());
                    }
                }
                let mut sign_ins = current["sourceControlHosts"][&kind]["signIns"]
                    .as_object()
                    .cloned()
                    .unwrap_or_default();
                match session {
                    Some(session) => sign_ins.insert(host, Value::String(session)),
                    None => sign_ins.remove(&host),
                };
                let change = json!({ "sourceControlHosts": { kind: { "signIns": sign_ins } } });
                Ok(patch::apply(current, &change))
            })
            .await?;
        Ok(saved(&changed))
    }

    /// Merges a change of a project into its entry of
    /// `projectSettingsOverrides`.
    ///
    /// # Errors
    ///
    /// As [`Self::update`].
    pub async fn update_project(
        self: &Arc<Self>,
        project: &str,
        change: ProjectSettingsChange,
    ) -> Result<(), ServerSettingsError> {
        let mut values = Object::new();
        let mut removed = Vec::new();
        let path = self.path.clone();
        let unreadable =
            |error| ServerSettingsError::new("normalize", &path).because("Error", error);
        let mut put = |key: &'static str, value: Option<Option<serde_json::Result<Value>>>| {
            match value {
                Some(Some(value)) => {
                    values.insert(key.to_owned(), value.map_err(unreadable)?);
                }
                Some(None) => removed.push(key),
                None => {}
            }
            Ok::<_, ServerSettingsError>(())
        };
        put(
            "defaultProjectScripts",
            change.scripts.map(|v| Some(serde_json::to_value(v))),
        )?;
        put(
            "defaultModelSelection",
            change
                .default_model_selection
                .map(|v| v.map(serde_json::to_value)),
        )?;
        put(
            "defaultThreadEnvMode",
            change
                .default_thread_env_mode
                .map(|v| v.map(serde_json::to_value)),
        )?;
        put(
            "defaultAutoPull",
            change.auto_pull.map(|v| Some(Ok(Value::Bool(v)))),
        )?;
        let project = project.to_owned();
        self.change(move |current| {
            let mut next = current.clone();
            patch::update_project(&mut next, &project, &values, &removed);
            Ok(next)
        })
        .await?;
        Ok(())
    }

    /// Adds, replaces or removes (`None`) one server of a project's own
    /// (`updateProjectMcpServer`), on the settings as they are then.
    ///
    /// # Errors
    ///
    /// As [`Self::update`].
    pub async fn update_project_mcp_server(
        self: &Arc<Self>,
        project: &str,
        name: &str,
        server: Option<Value>,
    ) -> Result<(), ServerSettingsError> {
        let (project, name) = (project.to_owned(), name.to_owned());
        self.change(move |current| {
            let change = patch::project_mcp_server(current, &project, &name, server);
            Ok(patch::apply(current, &change))
        })
        .await?;
        Ok(())
    }

    /// Drops the entry of a deleted project, keeping what says how its
    /// worktrees are cleaned up.
    ///
    /// # Errors
    ///
    /// As [`Self::update`].
    pub async fn clear_project(self: &Arc<Self>, project: &str) -> Result<(), ServerSettingsError> {
        let project = project.to_owned();
        self.change(move |current| {
            Ok(patch::apply(
                current,
                &patch::deleted_project(current, &project),
            ))
        })
        .await?;
        Ok(())
    }

    /// Removes the settings of projects that are gone
    /// (`ProjectSettingsOverrideSweep.ts`), as upstream does at start. A
    /// failure is only logged, and without a database nothing is known to be
    /// gone.
    pub async fn sweep_project_settings(self: &Arc<Self>) {
        let Some(database) = &self.database else {
            return;
        };
        // The entries are read before the projects, so that one of a project
        // made in between is left alone.
        let settings = match self.held() {
            Ok(state) => state.loaded.settings,
            Err(error) => {
                tracing::warn!(%error, "failed to sweep the settings of deleted projects");
                return;
            }
        };
        let projects = match database::projects(database).await {
            Ok(projects) => projects,
            Err(error) => {
                tracing::warn!(%error, "failed to sweep the settings of deleted projects");
                return;
            }
        };
        let Some(change) = patch::sweep(&settings, &projects) else {
            return;
        };
        let swept = self
            .change(move |current| Ok(patch::apply(current, &change)))
            .await;
        if let Err(error) = swept {
            tracing::warn!(%error, "failed to sweep the settings of deleted projects");
        }
    }

    /// The state held, reading the file (and writing nothing) when there is
    /// none yet.
    fn held(&self) -> Result<State, SettingsError> {
        if let Some(state) = self.state() {
            return Ok(state);
        }
        let loaded = load(&self.path, &self.secrets, None)?;
        let snapshot = effective(&loaded, &self.secrets)?;
        let state = State { loaded, snapshot };
        self.set_state(state.clone());
        Ok(state)
    }

    /// The settings as the file holds them: secrets redacted, nothing resolved.
    ///
    /// # Errors
    ///
    /// As [`Self::load`].
    pub(crate) fn stored(&self) -> Result<Value, SettingsError> {
        Ok(self.held()?.loaded.settings)
    }

    /// The settings as they are now.
    #[must_use]
    pub fn settings(&self) -> Arc<ServerSettings> {
        match self.held() {
            Ok(state) => state.snapshot.typed,
            Err(error) => {
                tracing::error!(%error, "failed to load settings, using defaults");
                Arc::new(unreadable())
            }
        }
    }

    /// The settings as they are now in upstream's wire form, secrets included.
    ///
    /// # Errors
    ///
    /// As [`Self::load`].
    pub fn wire(&self) -> Result<Value, SettingsError> {
        Ok(schema::encode(
            "ServerSettings",
            &self.held()?.snapshot.value,
        )?)
    }

    /// The settings as `client` may see them, in upstream's wire form.
    ///
    /// # Errors
    ///
    /// As [`Self::load`].
    pub fn client_settings(&self, client: SettingsClient) -> Result<Value, SettingsError> {
        client_form(&self.held()?.snapshot.value, client)
    }

    /// The settings after each later change, to be given to [`client_form`].
    pub(crate) fn changed(&self) -> broadcast::Receiver<Arc<Value>> {
        self.changes.subscribe()
    }

    /// Why the file on disk is rejected, if it is.
    ///
    /// # Errors
    ///
    /// As [`Self::load`].
    pub fn failure(&self) -> Result<Option<FileFailure>, SettingsError> {
        Ok(self.held()?.loaded.failure)
    }
}

/// `ensureSecretProviderWritesAllowed`: a kind this server does not know is
/// rejected rather than storing a config it cannot check.
fn ensure_secret_provider_writes(change: &Value, path: &Path) -> Result<(), ServerSettingsError> {
    let providers = object(change, "secretProviders").into_iter().flatten();
    for (id, entry) in providers.filter(|(_, entry)| !entry.is_null()) {
        let kind = str_at(entry, "kind").unwrap_or_default();
        let config = entry.get("config").unwrap_or(&Value::Null);
        let problem = match talia_secrets::definition::is_config(kind, config) {
            None => format!("Unsupported secret provider kind: {kind}."),
            Some(false) => format!("Invalid {kind} config for secret provider {id}."),
            Some(true) => continue,
        };
        return Err(
            ServerSettingsError::new("write-secret-provider", path).because("Error", problem)
        );
    }
    Ok(())
}

/// `ensureProviderInstanceMutationAllowed`: `create` does not replace.
fn refuse_taken_instance(
    current: &Value,
    mutation: &Value,
    path: &Path,
) -> Result<(), ServerSettingsError> {
    let id = str_at(mutation, "instanceId").unwrap_or_default();
    let taken = object(current, "providerInstances").is_some_and(|all| all.contains_key(id));
    if str_at(mutation, "operation") == Some("create") && taken {
        return Err(ServerSettingsError::new("create-provider-instance", path)
            .of(Some(id.to_owned()), None));
    }
    Ok(())
}

impl SettingsReader for SettingsService {
    fn current(&self) -> Arc<ServerSettings> {
        self.settings()
    }

    fn changes(&self) -> BoxStream<'static, ()> {
        ticks(self.changes.subscribe())
    }

    fn values(&self) -> BoxStream<'static, Arc<ServerSettings>> {
        each(self.changes.subscribe())
    }
}

fn each(changes: broadcast::Receiver<Arc<Value>>) -> BoxStream<'static, Arc<ServerSettings>> {
    Box::pin(stream::unfold(changes, |mut changes| async move {
        loop {
            match changes.recv().await {
                Ok(value) => match typed(&value) {
                    Ok(settings) => return Some((Arc::new(settings), changes)),
                    Err(error) => tracing::error!(%error, "a settings change does not read"),
                },
                // What was missed is older than what follows.
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return None,
            }
        }
    }))
}

fn ticks(changes: broadcast::Receiver<Arc<Value>>) -> BoxStream<'static, ()> {
    Box::pin(stream::unfold(changes, |mut changes| async move {
        match changes.recv().await {
            // Several missed changes are one reason to look.
            Ok(_) | Err(RecvError::Lagged(_)) => Some(((), changes)),
            Err(RecvError::Closed) => None,
        }
    }))
}

/// Settings as `client` may see them, encoded for the wire.
pub(crate) fn client_form(
    settings: &Value,
    client: SettingsClient,
) -> Result<Value, SettingsError> {
    Ok(schema::encode(
        "ServerSettings",
        &redact(settings.clone(), client),
    )?)
}

/// The client form when the file cannot be read.
pub(crate) fn unreadable_client_form(client: SettingsClient) -> Result<Value, SettingsError> {
    client_form(&decode_settings_file("")?.settings, client)
}

/// For a file that is there and cannot be read: the defaults with opt-in
/// behaviour off, as for a rejected one.
fn unreadable() -> ServerSettings {
    decode_settings_file("")
        .ok()
        .and_then(|file| typed(&file.settings).ok())
        // Every setting has a decoding default, which the tests hold.
        .unwrap_or_else(|| serde_json::from_value(serde_json::json!({})).expect("defaults"))
}
