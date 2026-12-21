//! The settings as the server holds them (`serverSettings.ts`,
//! `ServerSettingsService`).

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use serde_json::Value;
use talia_contracts::ServerSettings;

use crate::decode::{FileFailure, decode_settings_file};
use crate::instances::resolve_text_generation_provider;
use crate::migrate::{
    ProviderUse, migrate_legacy_provider_settings, migrate_provider_display_names,
    normalize_provider_instances, with_idle_compaction,
};
use crate::schema;
use crate::secret_store::{SecretError, SecretFiles};
use crate::slots::{Mapped, map_secrets};
use crate::value::object;

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("{}: {source}", path.display())]
    Read { path: PathBuf, source: io::Error },
    #[error(transparent)]
    Secret(#[from] SecretError),
    /// The settings do not fit their own schema, which the tests rule out.
    #[error("settings do not fit their schema: {0}")]
    Schema(String),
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
    #[expect(dead_code, reason = "for the update methods")]
    pub failure: Option<FileFailure>,
}

/// Reads the file and applies the migrations that need only the file.
pub(crate) fn load(path: &Path, history: &[ProviderUse]) -> Result<Loaded, SettingsError> {
    let raw = match fs::read(path) {
        Ok(bytes) => Some(String::from_utf8_lossy(&bytes).into_owned()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(source) => {
            return Err(SettingsError::Read {
                path: path.to_owned(),
                source,
            });
        }
    };
    let (mut settings, legacy, failure) = match raw {
        None => (schema::default_settings()?, None, None),
        Some(raw) => {
            let file = decode_settings_file(&raw)?;
            if let Some(failure) = &file.failure {
                tracing::warn!(
                    path = %path.display(),
                    issues = %failure.message,
                    "failed to parse settings.json, using defaults"
                );
            }
            (file.settings, file.legacy, file.failure)
        }
    };
    with_idle_compaction(&mut settings);
    if let Some(providers) = legacy.as_ref().and_then(|l| object(l, "providers")) {
        migrate_legacy_provider_settings(&mut settings, providers, history);
    }
    normalize_provider_instances(&mut settings);
    migrate_provider_display_names(&mut settings);
    Ok(Loaded { settings, failure })
}

/// Fills the redacted secrets in from the secret files.
pub(crate) fn materialize(settings: &Value, secrets: &SecretFiles) -> Result<Value, SettingsError> {
    let mut wanted = Vec::new();
    map_secrets(&mut settings.clone(), &mut |slot| {
        if slot.sensitive && slot.redacted {
            wanted.push(slot.secret_name.clone());
        }
        Mapped {
            value: slot.value,
            redacted: slot.redacted,
        }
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
    #[expect(dead_code, reason = "for the client form")]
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

/// The settings of one state folder.
pub struct SettingsService {
    path: PathBuf,
    secrets: SecretFiles,
    current: RwLock<Option<Snapshot>>,
}

impl SettingsService {
    #[must_use]
    pub fn new(state_dir: &Path) -> Self {
        Self {
            path: state_dir.join("settings.json"),
            secrets: SecretFiles::new(state_dir),
            current: RwLock::new(None),
        }
    }

    /// Reads the file again and keeps what it says. Blocks.
    ///
    /// # Errors
    ///
    /// A file or secret that is there and cannot be read. The settings held
    /// stay as they were.
    pub fn reload(&self) -> Result<(), SettingsError> {
        let snapshot = effective(&load(&self.path, &[])?, &self.secrets)?;
        *self
            .current
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(snapshot);
        Ok(())
    }

    fn held(&self) -> Option<Arc<ServerSettings>> {
        self.current
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map(|snapshot| snapshot.typed.clone())
    }

    /// The settings as they are now. Reads the file the first time.
    #[must_use]
    pub fn settings(&self) -> Arc<ServerSettings> {
        if let Some(settings) = self.held() {
            return settings;
        }
        if let Err(error) = self.reload() {
            tracing::error!(%error, "failed to load settings, using defaults");
        }
        self.held().unwrap_or_else(|| Arc::new(unreadable()))
    }
}

/// For a file that is there and cannot be read: the defaults with opt-in
/// behaviour off, as for a rejected one.
fn unreadable() -> ServerSettings {
    decode_settings_file("")
        .ok()
        .and_then(|file| typed(&file.settings).ok())
        // Every setting has a decoding default, which `tests` holds.
        .unwrap_or_else(|| serde_json::from_value(serde_json::json!({})).expect("defaults"))
}
