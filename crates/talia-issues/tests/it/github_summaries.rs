//! `issues.summaries` on GitHub, which upstream has not: one request for all, the same state as the
//! issue read whole, and what is not there left out.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_issues::{IssueError, IssueService, github_issues};

use crate::fake::{Answer, Fake, Seen};
use crate::projects::Projects;
use crate::replay::client;

/// A project whose checkout is of `Acme/App` on github.com.
fn projects() -> Projects {
    let recorded: Value =
        serde_json::from_str(include_str!("../upstream/expected/comments.json")).unwrap();
    Projects {
        listed: serde_json::from_value(recorded[0]["projects"].clone()).unwrap(),
        ..Projects::default()
    }
}

fn issue(number: i64, state: &str, status: Option<&str>) -> Value {
    let mut issue = json!({
        "number": number, "title": format!("Number {number}"),
        "url": format!("https://github.com/Acme/App/issues/{number}"),
        "state": state, "stateReason": (state == "CLOSED").then_some("COMPLETED"),
        "createdAt": "2026-01-01T00:00:00Z", "updatedAt": "2026-01-02T00:00:00Z",
        "closedAt": null, "author": null, "assignees": {"nodes": []},
        "labels": {"nodes": [{"name": "bug", "color": "ff0000"}]}, "comments": {"totalCount": 3},
    });
    if let Some(name) = status {
        let category = json!({"key": "started", "state": "OPEN", "stateReason": null});
        issue["status"] = json!({"id": "S1", "name": name, "category": category});
    }
    issue
}

async fn asked(
    keys: &[&str],
    answer: impl FnMut(&Seen) -> Option<Answer> + Send + 'static,
) -> (Result<Value, IssueError>, Vec<Seen>) {
    let fake = Fake::start().await.expect("a fake GitHub");
    fake.server.handle(answer);
    let service = IssueService::new(
        Arc::new(projects()),
        vec![github_issues(Arc::new(client(&fake)))],
        Arc::new(fake.clock.clone()),
    );
    let input = json!({
        "projectId": "app", "tracker": "github", "host": "github.com", "scope": "Acme/App",
        "keys": keys,
    });
    let input = serde_json::from_value(input).unwrap();
    (service.summaries(input).await, fake.server.seen())
}

#[tokio::test]
async fn several_issues_are_read_in_one_request_and_a_missing_one_is_left_out() {
    let (read, seen) = asked(&["7", "404", "8", "7", "x", "0", "9"], |_| {
        Some(Answer::ok(&json!({
            "data": {"repository": {
                "i0": issue(7, "OPEN", Some("In review")), "i1": null,
                "i2": issue(8, "CLOSED", None),
                // It was moved, and is another one there.
                "i3": issue(12, "OPEN", None),
            }},
            "errors": [{
                "type": "NOT_FOUND", "path": ["repository", "i1"], "message": "Could not resolve",
            }],
        })))
    })
    .await;
    let read = read.ok().unwrap();
    let said: Vec<_> = { read.as_array().unwrap().iter() }
        .map(|one| {
            (
                &one["key"],
                &one["state"]["category"],
                &one["state"]["name"],
            )
        })
        .collect();
    assert_eq!(
        said,
        [
            (&json!("7"), &json!("open"), &json!("In review")),
            (&json!("8"), &json!("closed"), &json!("Completed")),
        ]
    );
    assert_eq!(read[0]["scope"], "Acme/App");
    assert_eq!(read[0]["updatedAt"], "2026-01-02T00:00:00Z");
    assert_eq!(seen.len(), 1);
    let variables = json!({"owner": "Acme", "name": "App", "n0": 7, "n1": 404, "n2": 8, "n3": 9});
    assert_eq!(seen[0].body["variables"], variables);
}

#[tokio::test]
async fn without_statuses_it_is_asked_again_without_them() {
    let (read, seen) = asked(&["7"], |seen| {
        let query = seen.body["query"].as_str().unwrap_or_default();
        Some(Answer::ok(&if query.contains("status{") {
            json!({"errors": [{"message": "Field 'status' doesn't exist on type 'Issue'"}]})
        } else {
            json!({"data": {"repository": {"i0": issue(7, "OPEN", None)}}})
        }))
    })
    .await;
    assert_eq!(read.ok().unwrap()[0]["state"]["category"], "open");
    assert_eq!(seen.len(), 2);
}

#[tokio::test]
async fn a_limit_says_until_when() {
    let (read, _) = asked(&["7"], |_| {
        let mut answer = Answer::ok(&json!({
            "errors": [{"type": "RATE_LIMITED", "message": "API rate limit exceeded"}],
        }));
        let reset = (crate::fake::NOW / 1000 + 600).to_string();
        answer.headers = vec![
            ("x-ratelimit-remaining".into(), "0".into()),
            ("x-ratelimit-reset".into(), reset),
        ];
        Some(answer)
    })
    .await;
    let error = read.err().unwrap().to_value();
    assert_eq!(error["reason"], "rate-limited", "{error}");
    assert!(error["retryAt"].is_number(), "{error}");
}
