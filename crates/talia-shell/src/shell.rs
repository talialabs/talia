//! One thread row as the client sees it: an `OrchestrationV2ThreadShell`
//! object. It is kept as JSON, so that the fields upstream leaves out stay out
//! and a patch can compare rows key by key.

use serde_json::{Map, Value};
use talia_contracts::DateTimeUtc;

#[derive(Clone, Debug, PartialEq)]
pub struct Shell(pub(crate) Map<String, Value>);

impl Shell {
    /// The wire object.
    pub fn into_value(self) -> Value {
        Value::Object(self.0)
    }

    pub fn to_value(&self) -> Value {
        Value::Object(self.0.clone())
    }

    pub(crate) fn text(&self, key: &str) -> Option<&str> {
        text(&self.0, key)
    }

    pub fn id(&self) -> &str {
        self.text("id").unwrap_or_default()
    }

    pub(crate) fn project_id(&self) -> &str {
        self.text("projectId").unwrap_or_default()
    }

    pub fn is_archived(&self) -> bool {
        self.text("archivedAt").is_some()
    }

    pub(crate) fn has(&self, key: &str) -> bool {
        has(&self.0, key)
    }

    pub(crate) fn millis(&self, key: &str) -> Option<i64> {
        self.text(key).and_then(millis)
    }

    pub(crate) fn lineage(&self) -> Lineage<'_> {
        Lineage::of(self.0.get("lineage"))
    }

    pub(crate) fn is_live_subagent(&self) -> bool {
        is_live_subagent(&self.0)
    }
}

fn text<'a>(row: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    row.get(key).and_then(Value::as_str)
}

fn has(row: &Map<String, Value>, key: &str) -> bool {
    row.get(key).is_some_and(|value| !value.is_null())
}

/// `isLiveSubagentShell`: a child that may still need the user or hold its
/// parent.
pub(crate) fn is_live_subagent(row: &Map<String, Value>) -> bool {
    has(row, "activityRunStatus")
        || matches!(
            text(row, "status"),
            Some("queued" | "preparing" | "starting" | "running" | "waiting")
        )
        || has(row, "pendingRuntimeRequest")
        || row
            .get("pendingBackgroundTasks")
            .and_then(Value::as_array)
            .is_some_and(|tasks| !tasks.is_empty())
}

pub(crate) fn millis(text: &str) -> Option<i64> {
    DateTimeUtc::parse(text)
        .ok()
        .map(|time| time.epoch_millis())
}

/// The part of a thread's lineage that decides where it is listed.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Lineage<'a> {
    pub parent: Option<&'a str>,
    pub relationship: Option<&'a str>,
    pub root: &'a str,
    pub side_chat: bool,
    pub workflow_step: bool,
}

impl<'a> Lineage<'a> {
    pub(crate) fn of(value: Option<&'a Value>) -> Self {
        let Some(value) = value else {
            return Self::default();
        };
        let text = |key| value.get(key).and_then(Value::as_str);
        let flag = |key| value.get(key).and_then(Value::as_bool) == Some(true);
        Self {
            parent: text("parentThreadId"),
            relationship: text("relationshipToParent"),
            root: text("rootThreadId").unwrap_or_default(),
            side_chat: flag("sideChat"),
            workflow_step: flag("workflowStep"),
        }
    }

    pub(crate) fn is_subagent(&self) -> bool {
        self.relationship == Some("subagent")
    }

    /// `isListedThreadLineage`: whether the sidebar gives the thread a row.
    pub(crate) fn is_listed(&self) -> bool {
        !self.is_subagent() && !self.side_chat && !self.workflow_step
    }
}
