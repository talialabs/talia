//! Installing, updating and removing the agents' programs from the settings
//! page: upstream's `providerInstallation.ts` and `provider.install.*`.
//!
//! Built so far: the server's own Antigravity runtime and the vendors' install
//! scripts. The code that fetches, runs and deletes is in [`download`],
//! [`run`], [`tree`] and [`vendor`]; [`antigravity`] holds the order of the
//! steps.

pub mod antigravity;
pub mod codex;
pub mod download;
pub mod release;
mod run;
mod service;
pub mod state;
pub mod tree;
pub mod vendor;

pub use service::{InstallFeature, Installs, Parts};

/// Why something could not be done, in words for the user.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{detail}")]
pub struct Error {
    /// The step, as upstream names it.
    pub operation: &'static str,
    pub detail: String,
}

impl Error {
    #[must_use]
    pub fn new(operation: &'static str, detail: impl Into<String>) -> Self {
        Self {
            operation,
            detail: detail.into(),
        }
    }
}
