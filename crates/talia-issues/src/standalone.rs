//! A tracker that is not a git host: reached with its own key, and a project
//! opts into it by binding one of its scopes (`StandaloneIssueTrackerApi`).

use std::sync::Arc;

use async_trait::async_trait;
use serde::Serialize;

use crate::secrets::Credential;
use crate::tracker::{IssueTracker, TrackerError};

/// One thing the tracker must be told beside the key.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialForm {
    pub label: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub help_url: Option<&'static str>,
    #[serde(skip_serializing_if = "<[Field]>::is_empty")]
    pub fields: &'static [Field],
}

/// All a client needs to draw the connect form (`StandaloneIssueTrackerDescriptor`).
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Descriptor {
    pub tracker: &'static str,
    pub display_name: &'static str,
    /// What an issue of this tracker carries as its host.
    pub host: &'static str,
    /// "team" on Linear, "project" on Jira.
    pub scope_noun: &'static str,
    pub credential: CredentialForm,
}

/// A container the account can read, offered when a project is bound.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ScopeOption {
    pub key: String,
    pub name: String,
}

/// Who a key is and what it reaches.
#[derive(Clone, Debug)]
pub struct Probe {
    pub account: String,
    pub workspace: Option<String>,
    pub scopes: Vec<ScopeOption>,
}

/// Why a key was not accepted: the call that failed, and how.
#[derive(Clone, Debug)]
pub struct Refused {
    pub operation: &'static str,
    pub error: TrackerError,
}

#[async_trait]
pub trait StandaloneTracker: Send + Sync + 'static {
    fn descriptor(&self) -> &'static Descriptor;

    /// Asks the tracker about a key, stored or not yet.
    async fn probe(&self, credential: &Credential) -> Result<Probe, Refused>;

    /// The tracker with every call made as one account; `None` is its first.
    fn for_account(&self, account: Option<&str>) -> Arc<dyn IssueTracker>;
}
