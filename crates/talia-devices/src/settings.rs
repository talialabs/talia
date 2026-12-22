//! The three device switches of the server settings, as the service reads and
//! writes them.

use async_trait::async_trait;
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Flags {
    pub enabled: bool,
    pub agent_access_enabled: bool,
    pub onboarding_completed: bool,
}

#[async_trait]
pub trait Settings: Send + Sync {
    fn flags(&self) -> Flags;
    /// Merges a patch into the server settings.
    async fn update(&self, patch: Value) -> Result<(), String>;
}
