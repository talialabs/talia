//! The record of every session this host may have started
//! (`<state>/device/eas/<host>.json`), written before Expo is asked, so that a
//! server that dies at any point finds the session on its next start and stops
//! it.

use std::io;
use std::io::Write as _;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::directory;
use crate::error::{DeviceError, defect};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Entry {
    /// The name the session has at Expo, which no other has.
    pub(super) name: String,
    pub(super) app_id: String,
    /// Milliseconds since the epoch.
    pub(super) recorded_at: f64,
    /// Expo refused the create: nothing should run, but it is still looked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) refused: Option<bool>,
}

pub(super) struct Ledger {
    state_dir: PathBuf,
    path: PathBuf,
    host_id: String,
    label: String,
    /// Set once the host is gone: the host that replaces it owns the record.
    closed: tokio::sync::Mutex<bool>,
}

impl Ledger {
    pub(super) fn new(state_dir: PathBuf, host_id: &str, label: &str) -> Self {
        let file = format!("{host_id}.json");
        Self {
            path: state_dir.join("device").join("eas").join(file),
            state_dir,
            host_id: host_id.to_owned(),
            label: label.to_owned(),
            closed: tokio::sync::Mutex::new(false),
        }
    }

    fn failed(&self, what: &str, cause: Value) -> DeviceError {
        DeviceError::HostUnavailable {
            host_id: self.host_id.clone(),
            host_label: Some(self.label.clone()),
            reason: format!(
                "The record of running Expo Simulators sessions at {} could not be {what}",
                self.path.display()
            ),
            cause: Some(cause),
        }
    }

    /// A missing record is empty; an unreadable one is an error, never an empty
    /// list.
    pub(super) fn read(&self) -> Result<Vec<Entry>, DeviceError> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => {
                let cause = defect("PlatformError", &error.to_string());
                return Err(self.failed("read. Fix or remove it.", cause));
            }
        };
        serde_json::from_str(&text).map_err(|error| {
            let cause = defect("SchemaError", &error.to_string());
            self.failed("read. Fix or remove it.", cause)
        })
    }

    fn save(&self, entries: &[Entry]) -> io::Result<()> {
        let parent = self
            .path
            .parent()
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        directory::ensure(&self.state_dir, parent)?;
        let text = talia_json::to_vec(entries).map_err(io::Error::other)?;
        let mut temporary = tempfile::Builder::new()
            .prefix(".ledger-")
            .tempfile_in(parent)?;
        temporary.write_all(&text)?;
        temporary.as_file().sync_all()?;
        temporary.persist(&self.path).map_err(|error| error.error)?;
        Ok(())
    }

    pub(super) async fn update(
        &self,
        change: impl FnOnce(Vec<Entry>) -> Vec<Entry>,
    ) -> Result<(), DeviceError> {
        let closed = self.closed.lock().await;
        if *closed {
            return Err(DeviceError::labelled(
                &self.host_id,
                &self.label,
                format!("{} was replaced or removed.", self.label),
            ));
        }
        let entries = change(self.read()?);
        self.save(&entries).map_err(|error| {
            let cause = defect("PlatformError", &error.to_string());
            self.failed("written.", cause)
        })
    }

    /// No write after this one, which waits for a write in progress.
    pub(super) async fn close(&self) {
        *self.closed.lock().await = true;
    }

    pub(super) async fn is_closed(&self) -> bool {
        *self.closed.lock().await
    }

    /// Drops the record of a session Expo no longer runs.
    pub(super) async fn forget(&self, name: &str) {
        let forgot = self.update(|mut entries| {
            entries.retain(|entry| entry.name != name);
            entries
        });
        if let Err(error) = forgot.await {
            tracing::warn!(%name, error = %error.message(), "could not update the Expo Simulators session record");
        }
    }

    pub(super) async fn mark_refused(&self, name: &str) {
        let marked = self.update(|mut entries| {
            for entry in entries.iter_mut().filter(|entry| entry.name == name) {
                entry.refused = Some(true);
            }
            entries
        });
        if let Err(error) = marked.await {
            tracing::warn!(%name, error = %error.message(), "could not update the Expo Simulators session record");
        }
    }
}
