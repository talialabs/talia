//! `ServerSettingsError` as clients get it.

use std::fmt;
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::secret_store::SecretError;
use crate::service::SettingsError;

/// Why the settings could not be read or changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerSettingsError {
    /// Upstream's `ServerSettingsOperation`.
    pub operation: &'static str,
    pub settings_path: Box<str>,
    pub provider_instance_id: Option<Box<str>>,
    pub environment_variable: Option<Box<str>>,
    /// The name and message of what went wrong.
    pub cause: Option<(String, String)>,
}

impl ServerSettingsError {
    pub(crate) fn new(operation: &'static str, path: &Path) -> Self {
        Self {
            operation,
            settings_path: path.to_string_lossy().into(),
            provider_instance_id: None,
            environment_variable: None,
            cause: None,
        }
    }

    pub(crate) fn because(mut self, name: &str, message: impl fmt::Display) -> Self {
        self.cause = Some((name.to_owned(), message.to_string()));
        self
    }

    pub(crate) fn of(mut self, instance: Option<String>, variable: Option<String>) -> Self {
        self.provider_instance_id = instance.map(String::into_boxed_str);
        self.environment_variable = variable.map(String::into_boxed_str);
        self
    }

    /// The error of a failed load.
    pub(crate) fn loading(error: &SettingsError, path: &Path) -> Self {
        let operation = match error {
            SettingsError::Read { .. } | SettingsError::Database(_) => "read-file",
            SettingsError::Write { .. } | SettingsError::Task(_) => "write-file",
            SettingsError::Secret(SecretError::Read(..)) => "read-secret",
            SettingsError::Secret(SecretError::Remove(..)) => "remove-secret",
            SettingsError::Secret(_) => "write-secret",
            SettingsError::Schema(_) => "normalize",
        };
        Self::new(operation, path).because("Error", error)
    }

    /// The error in upstream's wire form.
    #[must_use]
    pub fn wire(&self) -> Value {
        let mut error = Map::new();
        error.insert("_tag".to_owned(), json!("ServerSettingsError"));
        error.insert("settingsPath".to_owned(), json!(self.settings_path));
        error.insert("operation".to_owned(), json!(self.operation));
        if let Some(instance) = &self.provider_instance_id {
            error.insert("providerInstanceId".to_owned(), json!(instance));
        }
        if let Some(variable) = &self.environment_variable {
            error.insert("environmentVariable".to_owned(), json!(variable));
        }
        if let Some((name, message)) = &self.cause {
            error.insert(
                "cause".to_owned(),
                json!({ "name": name, "message": message }),
            );
        }
        Value::Object(error)
    }
}

impl fmt::Display for ServerSettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Server settings {} failed", self.operation)?;
        if let Some(instance) = &self.provider_instance_id {
            write!(f, " for provider {instance}")?;
        }
        if let Some(variable) = &self.environment_variable {
            write!(f, " and environment variable {variable}")?;
        }
        write!(f, " at {}.", self.settings_path)
    }
}

impl std::error::Error for ServerSettingsError {}
