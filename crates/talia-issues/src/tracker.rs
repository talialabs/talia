//! What a tracker of issues can be asked (`IssueTracker.ts`). GitHub is one;
//! the issues it answers are upstream's shapes without what the service adds
//! (`tracker`, `host`, `scope` and the project).

use async_trait::async_trait;
use serde::Serialize;
use serde_json::{Map, Value};
use talia_contracts_rpc::{
    IssueCommentAudience, IssueInvolvement, IssueListSort, IssueListState, IssueReactionContent,
};

/// What a tracker can do, in upstream's order.
#[derive(Clone, Copy, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub create: bool,
    pub edit: bool,
    pub comment: bool,
    pub labels: bool,
    pub assignees: bool,
    pub reactions: bool,
    pub templates: bool,
    pub linked_pull_requests: bool,
    pub events: bool,
    pub search: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub internal_comments: bool,
}

pub use talia_pull_requests::HostReason as Reason;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{detail}")]
pub struct TrackerError {
    pub reason: Reason,
    pub detail: String,
    /// When a limited request may be tried again, in epoch milliseconds.
    pub retry_at: Option<i64>,
}

impl TrackerError {
    pub fn failed(detail: impl Into<String>) -> Self {
        Self {
            reason: Reason::Failed,
            detail: detail.into(),
            retry_at: None,
        }
    }

    /// `trackerDetail`: what a person reads.
    pub fn shown(&self) -> String {
        let detail = talia_prims::js::trim(&self.detail);
        if detail.is_empty() {
            "The issue tracker request failed.".to_owned()
        } else {
            detail.to_owned()
        }
    }
}

impl From<talia_pull_requests::ApiError> for TrackerError {
    fn from(error: talia_pull_requests::ApiError) -> Self {
        Self {
            reason: error.reason,
            detail: error.detail,
            retry_at: error.retry_at,
        }
    }
}

/// A container of issues on a host: a repository, a team, a project.
#[derive(Clone, Copy, Debug)]
pub struct Scope<'a> {
    /// The checkout of the project that reads it; a git host's tool is run there.
    pub cwd: &'a str,
    pub host: &'a str,
    pub scope: &'a str,
}

/// One issue of a scope.
#[derive(Clone, Copy, Debug)]
pub struct At<'a> {
    pub cwd: &'a str,
    pub host: &'a str,
    pub scope: &'a str,
    pub key: &'a str,
}

#[derive(Clone, Copy, Debug)]
pub struct ListQuery<'a> {
    pub at: Scope<'a>,
    pub state: IssueListState,
    pub involvement: IssueInvolvement,
    /// Who `involvement` compares against; `None` for `all`.
    pub viewer: Option<&'a str>,
    pub limit: u64,
    pub query: Option<&'a str>,
    pub labels: &'a [String],
    pub assignee: Option<&'a str>,
    pub sort: IssueListSort,
    pub cursor: Option<&'a str>,
    /// What a tracker keeps about the scope is to be read anew.
    pub refresh: bool,
}

#[derive(Clone, Debug)]
pub struct Page {
    /// `IssueSummary` without `tracker`, `host` and `scope`, in upstream's
    /// order.
    pub items: Vec<Map<String, Value>>,
    pub next_cursor: Option<String>,
}

/// `TrackerIssueDetail`, in the two parts the service puts the project's own
/// fields between.
#[derive(Clone, Debug)]
pub struct IssueDetail {
    pub summary: Map<String, Value>,
    pub rest: Map<String, Value>,
}

#[derive(Clone, Copy, Debug)]
pub struct NewIssue<'a> {
    pub at: Scope<'a>,
    pub title: &'a str,
    pub body: &'a str,
    pub labels: &'a [String],
    pub assignees: &'a [String],
}

/// The fields to write; absent ones stay as they are.
#[derive(Clone, Copy, Debug, Default)]
pub struct Changes<'a> {
    pub title: Option<&'a str>,
    pub body: Option<&'a str>,
    pub labels: Option<&'a [String]>,
    pub assignees: Option<&'a [String]>,
}

#[async_trait]
pub trait IssueTracker: Send + Sync + 'static {
    fn kind(&self) -> &'static str;
    fn capabilities(&self) -> Capabilities;
    /// A tracker with no way to edit an issue or change its state.
    fn read_only(&self) -> bool {
        false
    }

    async fn viewer(&self, cwd: &str, host: &str) -> Result<String, TrackerError>;
    async fn list(&self, query: ListQuery<'_>) -> Result<Page, TrackerError>;
    async fn issue(&self, at: At<'_>) -> Result<IssueDetail, TrackerError>;
    /// The `title`, `url` and `displayKey` of an issue, for a tracker that
    /// reads them without the rest of it (`getIssueLink`).
    async fn link(&self, _at: At<'_>) -> Option<Result<Value, TrackerError>> {
        None
    }
    /// Whether [`IssueTracker::summaries`] reads several issues at once.
    fn reads_summaries(&self) -> bool {
        false
    }
    /// The summaries of these issues, without `tracker`, `host` and `scope`.
    async fn summaries(
        &self,
        _at: Scope<'_>,
        _keys: &[&str],
    ) -> Result<Vec<Map<String, Value>>, TrackerError> {
        Err(TrackerError::failed("Issues are read one at a time here."))
    }
    /// Older comments, before `cursor`.
    async fn comments(&self, at: At<'_>, cursor: &str) -> Result<Value, TrackerError>;
    async fn templates(&self, at: Scope<'_>) -> Result<Value, TrackerError>;
    async fn candidates(&self, at: Scope<'_>, query: Option<&str>) -> Result<Value, TrackerError>;

    async fn create(&self, issue: NewIssue<'_>) -> Result<Value, TrackerError>;
    /// Only a tracker with internal notes is given an audience that matters.
    async fn comment(
        &self,
        at: At<'_>,
        body: &str,
        audience: Option<IssueCommentAudience>,
    ) -> Result<(), TrackerError>;
    async fn update(&self, at: At<'_>, changes: Changes<'_>) -> Result<(), TrackerError>;
    async fn set_state(&self, at: At<'_>, state: &str) -> Result<(), TrackerError>;
    /// Without a `subject` the reaction is on the issue itself.
    async fn react(
        &self,
        at: At<'_>,
        subject: Option<&str>,
        content: IssueReactionContent,
        reacted: bool,
    ) -> Result<(), TrackerError>;
}
