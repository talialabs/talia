//! The workflow runs about an issue or a pull request, as its page lists them (`workflows.about`;
//! `workflowRunsAboutIssue`, `workflowRunsAboutPullRequest` and the order of
//! `allWorkflowRunNodes(groupWorkflowRuns([], ...))` in `client-runtime`).

use std::collections::BTreeMap;

use serde_json::{Value, json};
use talia_prims::collate::locale_compare;

use super::list::{self, Node};

pub const ABOUT: &str = "workflows.about";

/// What asks about an issue. The host is the one the issue was read from when the reference has
/// none.
#[must_use]
pub fn issue(reference: &crate::issues::Reference, url: &str, host: &str) -> Value {
    let mut issue = json!({
        "projectId": reference.project_id,
        "tracker": reference.tracker,
        "scope": reference.scope,
        "key": reference.key,
    });
    let host = Some(reference.host.as_str())
        .filter(|one| !one.is_empty())
        .unwrap_or(host);
    if !host.is_empty() {
        issue["host"] = host.into();
    }
    json!({ "subject": url, "issue": issue })
}

/// What asks about a pull request. The host is the one its address names when the reference has
/// none, as the server keeps subjects by host.
#[must_use]
pub fn pull(project: &str, host: Option<&str>, repository: &str, number: u64, url: &str) -> Value {
    let mut pull = json!({ "projectId": project, "repository": repository, "number": number });
    let host = host.filter(|one| !one.is_empty()).map_or_else(
        || {
            let address = url::Url::parse(url).ok();
            address.and_then(|url| url.host_str().map(str::to_owned))
        },
        |one| Some(one.to_owned()),
    );
    if let Some(host) = host.filter(|one| !one.is_empty()) {
        pull["host"] = host.into();
    }
    json!({ "subject": url, "pullRequest": pull })
}

/// The answer's runs in the order they are listed: those that wait on a person, then each
/// workflow's, the busiest workflow first, under way before over. A run stands before the runs it
/// invoked.
#[must_use]
pub fn rows(answer: &Value) -> Vec<Node> {
    let runs = super::runs(&answer["runs"]);
    let questions = super::questions(&answer["questions"]);
    let mut listed = Vec::new();
    // Of each workflow: under way, and over.
    let mut sections: BTreeMap<String, (Vec<Node>, Vec<Node>)> = BTreeMap::new();
    for root in list::nodes(&runs, &questions) {
        if root.needs_person() {
            listed.push(root);
            continue;
        }
        let section = sections.entry(root.run.workflow.clone()).or_default();
        if root.run.ended.is_none() {
            section.0.push(root);
        } else {
            section.1.push(root);
        }
    }
    let mut sections: Vec<_> = sections.into_iter().collect();
    sections.sort_by(|(one, (active, _)), (other, (under_way, _))| {
        (active.is_empty().cmp(&under_way.is_empty())).then_with(|| locale_compare(one, other))
    });
    for (_, (active, finished)) in sections {
        listed.extend(active);
        listed.extend(finished);
    }
    let mut all = Vec::new();
    for node in listed {
        flatten(node, &mut all);
    }
    all
}

fn flatten(node: Node, into: &mut Vec<Node>) {
    let children = node.children.clone();
    into.push(node);
    for child in children {
        flatten(child, into);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_asked_and_the_order_are_the_web_apps() {
        let said: Value = serde_json::from_str(include_str!(
            "../../tests/upstream/expected/workflow_about.json"
        ))
        .unwrap();
        for one in said["issues"].as_array().unwrap() {
            let text = |key: &str| {
                one["reference"][key]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            };
            let reference = crate::issues::Reference {
                project_id: text("projectId"),
                tracker: text("tracker"),
                host: text("host"),
                scope: text("scope"),
                key: text("key"),
            };
            let detail = |key: &str| one["detail"][key].as_str().unwrap();
            assert_eq!(
                issue(&reference, detail("url"), detail("host")),
                one["input"]
            );
        }
        for one in said["pulls"].as_array().unwrap() {
            let reference = &one["reference"];
            let input = pull(
                reference["projectId"].as_str().unwrap(),
                reference["host"].as_str(),
                reference["repository"].as_str().unwrap(),
                reference["number"].as_u64().unwrap(),
                one["url"].as_str().unwrap(),
            );
            assert_eq!(input, one["input"]);
        }
        let listed: Vec<String> = rows(&said["about"])
            .iter()
            .map(|node| node.run.id.clone())
            .collect();
        assert_eq!(json!(listed), said["order"]);
    }
}
