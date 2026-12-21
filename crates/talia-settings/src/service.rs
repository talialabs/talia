//! The settings as the server holds them (`serverSettings.ts`,
//! `ServerSettingsService`).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};

use serde_json::Value;
use talia_contracts::ServerSettings;
use talia_store::Store;
use tokio::sync::broadcast;

use crate::client::{SettingsClient, redact};
use crate::database::{self, Rows};
use crate::decode::{DecodedFile, FileFailure, decode_settings_file};
use crate::file;
use crate::instances::resolve_text_generation_provider;
use crate::migrate::{
    fold_legacy_project_settings, migrate_legacy_provider_settings, migrate_legacy_source_control,
    migrate_provider_display_names, normalize_provider_instances, with_idle_compaction,
};
use crate::schema;
use crate::secret_store::{SecretError, SecretFiles};
use crate::slots::{Mapped, SecretSlot, map_secrets};
use crate::value::object;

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
    if folded || inline || providers.is_some() || source_control {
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
    Ok(materialized)
}

pub(crate) fn typed(settings: &Value) -> Result<ServerSettings, SettingsError> {
    serde_json::from_value(settings.clone())
        .map_err(|error| SettingsError::Schema(error.to_string()))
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
    let mut value = materialize(&loaded.settings, secrets)?;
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
    writes: tokio::sync::Mutex<()>,
    /// The settings after each change, as [`Snapshot::value`].
    changes: broadcast::Sender<Arc<Value>>,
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
            writes: tokio::sync::Mutex::new(()),
            changes: broadcast::Sender::new(CHANGES_HELD),
        }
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
    /// write of a migrated file. The settings held stay as they were.
    pub async fn load(self: &Arc<Self>) -> Result<(), SettingsError> {
        let _writes = self.writes.lock().await;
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
    pub(crate) fn changes(&self) -> broadcast::Receiver<Arc<Value>> {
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
