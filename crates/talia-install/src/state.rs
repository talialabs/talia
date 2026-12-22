//! `ProviderInstallState`: what the settings page is told of an installation.

use std::sync::{Mutex, PoisonError};

use serde::Serialize;
use tokio::sync::broadcast;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Idle,
    Downloading,
    Extracting,
    Verifying,
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallState {
    pub driver: &'static str,
    pub operation_id: Option<String>,
    pub phase: Phase,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub version: Option<String>,
    pub installed_version: Option<String>,
    /// Upstream leaves these two keys out until it has looked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub executable_path: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<Option<&'static str>>,
    pub can_remove: bool,
    pub message: Option<String>,
}

impl InstallState {
    #[must_use]
    pub fn idle(driver: &'static str) -> Self {
        Self {
            driver,
            operation_id: None,
            phase: Phase::Idle,
            downloaded_bytes: 0,
            total_bytes: None,
            version: None,
            installed_version: None,
            executable_path: None,
            source: None,
            can_remove: false,
            message: None,
        }
    }

    #[must_use]
    pub fn is_running(&self) -> bool {
        matches!(
            self.phase,
            Phase::Downloading | Phase::Extracting | Phase::Verifying
        )
    }
}

/// A state and those who follow it; each change reaches each of them.
pub struct Cell {
    current: Mutex<InstallState>,
    changes: broadcast::Sender<InstallState>,
}

impl Cell {
    #[must_use]
    pub fn new(state: InstallState) -> Self {
        Self {
            current: Mutex::new(state),
            changes: broadcast::Sender::new(64),
        }
    }

    pub fn get(&self) -> InstallState {
        self.current
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn watch(&self) -> (InstallState, broadcast::Receiver<InstallState>) {
        let current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        (current.clone(), self.changes.subscribe())
    }

    pub fn update_and_get(&self, change: impl FnOnce(&mut InstallState)) -> InstallState {
        let mut current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        let before = current.clone();
        change(&mut current);
        if *current != before {
            // Sent under the lock, so that the order is that of the changes.
            let _ = self.changes.send(current.clone());
        }
        current.clone()
    }

    pub fn update(&self, change: impl FnOnce(&mut InstallState)) {
        self.update_and_get(change);
    }
}
