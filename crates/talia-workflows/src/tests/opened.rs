//! `issues.opened` and `pullRequests.opened` over listings a test writes.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt as _;
use futures_util::stream::BoxStream;
use serde_json::{Value, json};
use talia_kernel::Cause;
use talia_kernel::{IssueActions, PullRequestActions};
use talia_shell::{ProjectChange, ProjectShells};
use talia_store::Query as _;

use super::{World, world_of};
use crate::opened::Forge;
use crate::store::One;

/// Answers each `list` from `pages`: the one its cursor names, else `first`.
#[derive(Default)]
struct Tracker {
    first: Mutex<Value>,
    next: Mutex<Value>,
    asked: Mutex<Vec<Value>>,
}

impl Tracker {
    fn answer(&self, input: Value) -> Result<Value, Value> {
        let held = if input.get("cursors").is_some() {
            &self.next
        } else {
            &self.first
        };
        self.asked.lock().unwrap().push(input);
        Ok(held.lock().unwrap().clone())
    }

    fn says(&self, entries: &[Value]) {
        *self.first.lock().unwrap() =
            json!({ "entries": entries, "errors": [], "nextCursors": {} });
    }
}

#[async_trait]
impl IssueActions for Tracker {
    async fn issues(&self, method: &str, input: Value) -> Result<Value, Value> {
        assert_eq!(method, "list");
        self.answer(input)
    }
}

#[async_trait]
impl PullRequestActions for Tracker {
    async fn pull_requests(&self, method: &str, input: Value) -> Result<Value, Value> {
        assert_eq!(method, "list");
        self.answer(input)
    }
}

#[async_trait]
impl ProjectShells for Tracker {
    fn changes(&self, _after_sequence: i64) -> BoxStream<'static, Result<ProjectChange, Cause>> {
        futures_util::stream::pending().boxed()
    }

    async fn list(&self) -> Result<Vec<talia_contracts::OrchestrationProjectShell>, Cause> {
        Ok(Vec::new())
    }
}

fn workflow(trigger: &str) -> String {
    format!(
        r#"const {{ workflow, issues, pullRequests }} = T3;
export default workflow(
  "t",
  {{
    version: 1,
    payload: Schema.Struct({{ url: Schema.String, number: Schema.Number }}),
    triggers: [{trigger}],
  }},
  Effect.fn(function* () {{}}),
);
"#
    )
}

fn minute(minute: u32) -> String {
    format!("1970-01-01T00:{minute:02}:00Z")
}

fn issue(number: u64, created: u32) -> Value {
    json!({
        "projectId": "p", "tracker": "github", "scope": "Acme/App", "key": number.to_string(),
        "number": number, "title": format!("Issue {number}"), "state": { "category": "open" },
        "url": format!("https://github.com/acme/app/issues/{number}"),
        "createdAt": minute(created), "updatedAt": minute(created),
    })
}

impl World {
    /// The triggers are first looked at at minute 10.
    async fn tracked(&mut self, tracker: &Arc<Tracker>) {
        self.clock.advance(Duration::from_secs(10 * 60)).await;
        self.outside.forge = Some(Forge {
            issues: tracker.clone(),
            pull_requests: tracker.clone(),
            projects: tracker.clone(),
        });
        self.restart().await;
    }

    /// The server stops, `minutes` pass, another takes over and looks.
    async fn looked(&mut self, minutes: u64) -> Vec<String> {
        self.clock.advance(Duration::from_secs(minutes * 60)).await;
        self.restart().await;
        self.engine.sweep().await.unwrap();
        self.store
            .read(|conn| -> talia_store::Result<_> {
                let rows: Vec<One> = conn.all(
                    "SELECT idempotency_key FROM workflow_runs ORDER BY rowid",
                    [],
                )?;
                Ok(rows.into_iter().map(|row| row.0).collect())
            })
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn an_issue_opened_while_the_server_was_down_starts_one_run_and_none_before_it() {
    let source = workflow(r#"issues.opened({ project: "p", labels: ["bug"] })"#);
    let Some(mut world) = world_of(&source).await else {
        return;
    };
    let tracker = Arc::new(Tracker::default());
    tracker.says(&[issue(1, 0)]);
    world.tracked(&tracker).await;
    // The first look only notes the time.
    assert!(tracker.asked.lock().unwrap().is_empty());
    // What was there before it starts nothing.
    assert!(world.looked(1).await.is_empty());
    // Opened at minute 13 and at minute 15; the server looks at minute 40.
    tracker.says(&[issue(3, 15), issue(2, 13), issue(1, 0)]);
    let ran = world.looked(29).await;
    assert_eq!(ran.len(), 2, "{ran:?}");
    assert!(ran[0].ends_with("/issues/2"), "{ran:?}");
    assert!(ran[1].ends_with("/issues/3"), "{ran:?}");
    // The mark is at the newest item, which the next look reads again.
    assert_eq!(world.looked(2).await, ran);
    let asked = tracker.asked.lock().unwrap()[0].clone();
    assert_eq!(
        asked,
        json!({ "projectId": "p", "state": "all", "labels": ["bug"], "sort": "created", "limit": 100 })
    );
}

#[tokio::test]
async fn a_look_that_could_not_read_everything_keeps_its_mark_and_a_refused_item_is_passed() {
    let Some(mut world) = world_of(&workflow(r#"issues.opened({ project: "p" })"#)).await else {
        return;
    };
    let tracker = Arc::new(Tracker::default());
    world.tracked(&tracker).await;
    assert!(world.looked(1).await.is_empty());
    let mut refused = issue(4, 14);
    refused.as_object_mut().unwrap().remove("number");
    *tracker.first.lock().unwrap() = json!({
        "entries": [refused, issue(6, 16)], "errors": [{ "message": "one is down" }],
    });
    assert_eq!(world.looked(9).await.len(), 1);
    // The one that was hidden is older than the one that started a run.
    tracker.says(&[issue(5, 15), issue(6, 16)]);
    assert_eq!(world.looked(2).await.len(), 2);
}

#[tokio::test]
async fn pull_requests_are_read_until_every_repository_reaches_back_to_the_mark() {
    let source = workflow(r#"pullRequests.opened({ project: "p", query: "label:x" })"#);
    let Some(mut world) = world_of(&source).await else {
        return;
    };
    let tracker = Arc::new(Tracker::default());
    world.tracked(&tracker).await;
    assert!(world.looked(10).await.is_empty());
    let pull_request = |number: u64, created: u32, updated: u32| {
        json!({
            "projectId": "p", "host": "github.com", "repository": "acme/app", "number": number,
            "title": "A change", "state": "open",
            "url": format!("https://github.com/acme/app/pull/{number}"),
            "createdAt": minute(created), "updatedAt": minute(updated),
        })
    };
    // Updated since, so the new one is on the page behind it.
    *tracker.first.lock().unwrap() = json!({
        "entries": [pull_request(1, 1, 40)], "errors": [], "nextCursors": { "acme/app": "2" },
    });
    *tracker.next.lock().unwrap() = json!({
        "entries": [pull_request(2, 20, 20), pull_request(3, 2, 3)], "errors": [],
        "nextCursors": { "acme/app": "3" },
    });
    let ran = world.looked(30).await;
    assert_eq!(ran.len(), 1, "{ran:?}");
    assert!(ran[0].ends_with("/pull/2"), "{ran:?}");
    let asked = tracker.asked.lock().unwrap().clone();
    // One ask at minute 20, then two pages.
    assert_eq!(asked.len(), 3, "{asked:?}");
    assert_eq!(asked[2]["cursors"], json!({ "acme/app": "2" }));
    let noted: (String, String) = world
        .store
        .read(|conn| -> talia_store::Result<_> {
            let rows: Vec<One> = conn.all(
                "SELECT key || ' ' || origin FROM workflow_run_references WHERE kind = 'pullRequest'",
                [],
            )?;
            Ok((rows[0].0.clone(), rows.len().to_string()))
        })
        .await
        .unwrap();
    assert_eq!(noted.0, r#"["github.com","acme/app",2] trigger"#);
}
