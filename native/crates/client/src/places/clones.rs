//! A project whose repository is still being cloned, or could not be: what the stream says of it,
//! and the words of the banner over its message field (`useProjectCloneBanner.tsx`).

use serde::Deserialize;
use serde_json::{Value, json};

use crate::client::Call;

pub const SUBSCRIBE: &str = "subscribeProjectClones";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Running,
    Done,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Repository {
    name_with_owner: String,
}

/// One clone the server knows of.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectClone {
    pub project_id: String,
    destination_path: String,
    #[serde(default)]
    repository: Option<Repository>,
    pub phase: Phase,
    stage: String,
    percent: Option<u8>,
    detail: Option<String>,
    /// Git has printed nothing for a while.
    #[serde(default)]
    stalled: bool,
    /// Why it failed.
    pub error: Option<String>,
    /// Which attempt this is.
    #[serde(default)]
    pub started_at: Value,
}

impl ProjectClone {
    /// What is being cloned (`projectCloneDisplayName`).
    #[must_use]
    pub fn name(&self) -> &str {
        if let Some(repository) = &self.repository {
            return &repository.name_with_owner;
        }
        let path = self.destination_path.as_str();
        let drive = path.as_bytes().get(..3).is_some_and(|start| {
            start[0].is_ascii_alphabetic() && start[1] == b':' && b"/\\".contains(&start[2])
        });
        // On POSIX a backslash is a sign of the name.
        let windows = drive || path.starts_with("\\\\");
        let mut parts = path.rsplit(|sign| sign == '/' || windows && sign == '\\');
        parts.find(|part| !part.is_empty()).unwrap_or(path)
    }

    /// Where it goes.
    #[must_use]
    pub fn destination(&self) -> &str {
        &self.destination_path
    }

    /// How far it is (`projectCloneProgressSummary`).
    #[must_use]
    pub fn progress(&self) -> String {
        let stage = match self.stage.as_str() {
            "counting" => "Counting objects",
            "receiving" => "Receiving objects",
            "resolving" => "Resolving deltas",
            "checkout" => "Checking out files",
            _ => "Connecting",
        };
        let mut said = vec![stage.to_owned()];
        said.extend(self.percent.map(|percent| format!("{percent}%")));
        // The detail has git's last transfer speed, which a stall makes untrue.
        if self.stalled {
            said.push("Stalled".to_owned());
        } else {
            said.extend(self.detail.clone().filter(|detail| !detail.is_empty()));
        }
        said.join(" · ")
    }

    /// Why nothing can be sent to the project yet.
    #[must_use]
    pub fn holds_back(&self) -> Option<&'static str> {
        match self.phase {
            Phase::Running => Some("Cloning repository"),
            Phase::Done => None,
            Phase::Failed | Phase::Cancelled => Some("Repository not cloned"),
        }
    }
}

/// The clones as the newest of the stream's lists has them. One that cannot be read is left out.
#[must_use]
pub fn read(lists: &[Value]) -> Option<Vec<ProjectClone>> {
    let newest = lists.iter().rev().find_map(Value::as_array)?;
    let read = newest
        .iter()
        .filter_map(|one| ProjectClone::deserialize(one).ok());
    Some(read.collect())
}

/// `projectClone.cancel`.
#[must_use]
pub fn cancel(project: &str) -> Call {
    Call::change("projectClone.cancel", json!({ "projectId": project }))
}

/// `projectClone.retry`.
#[must_use]
pub fn retry(project: &str) -> Call {
    Call::change("projectClone.retry", json!({ "projectId": project }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn upstream(cases: &str) -> Vec<Value> {
        let text = include_str!("../../tests/upstream/expected/places.json");
        let all: Value = serde_json::from_str(text).unwrap();
        all[cases].as_array().unwrap().clone()
    }

    fn clone(changed: &Value) -> ProjectClone {
        let mut one = json!({
            "projectId": "p", "destinationPath": "/w/beacon", "phase": "running",
            "stage": "connecting", "percent": null, "detail": null, "error": null,
        });
        let fields = one.as_object_mut().unwrap();
        fields.extend(changed.as_object().unwrap().clone());
        ProjectClone::deserialize(one).unwrap()
    }

    #[test]
    fn names_and_progress_are_the_web_apps() {
        for case in upstream("cloneNames") {
            let fields = json!({
                "destinationPath": case["destinationPath"], "repository": case["repository"],
            });
            assert_eq!(clone(&fields).name(), case["name"], "{case}");
        }
        for case in upstream("cloneProgress") {
            assert_eq!(clone(&case).progress(), case["summary"], "{case}");
        }
    }

    #[test]
    fn the_newest_list_counts_and_an_unfinished_clone_holds_messages_back() {
        let one = |phase: &str| {
            json!({
                "projectId": phase, "destinationPath": "/w/r", "phase": phase, "stage": "checkout",
                "percent": 3, "detail": null, "error": null,
            })
        };
        let lists = [
            json!([one("running")]),
            json!([one("failed"), {"projectId": "broken"}, one("done"), one("cancelled")]),
        ];
        let read = read(&lists).unwrap();
        let held: Vec<_> = read.iter().map(ProjectClone::holds_back).collect();
        let not_cloned = Some("Repository not cloned");
        assert_eq!(held, [not_cloned, None, not_cloned]);
        assert_eq!(cancel("p").payload, json!({"projectId": "p"}));
    }
}
