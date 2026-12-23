//! `T3.issues` and `T3.pullRequests` in a step, and `pullRequests.wait`, over a
//! tracker and a host a test answers for.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt as _;
use futures_util::stream::BoxStream;
use serde_json::{Value, json};
use talia_kernel::{Cause, IssueActions, PullRequestActions};
use talia_shell::{ProjectChange, ProjectShells};

use super::{World, world_of};
use crate::opened::Forge;
use crate::store;

/// Records each call; `checks` is what the pull request's one check says.
#[derive(Default)]
pub(super) struct Forged {
    calls: Mutex<Vec<(String, Value)>>,
    checks: Mutex<&'static str>,
}

impl Forged {
    fn record(&self, method: &str, input: &Value) {
        self.calls
            .lock()
            .unwrap()
            .push((method.to_owned(), input.clone()));
    }

    fn calls(&self, method: &str) -> Vec<Value> {
        let calls = self.calls.lock().unwrap();
        calls
            .iter()
            .filter(|(name, _)| name == method)
            .map(|(_, input)| input.clone())
            .collect()
    }
}

#[async_trait]
impl IssueActions for Forged {
    async fn issues(&self, method: &str, input: Value) -> Result<Value, Value> {
        self.record(method, &input);
        let found = json!({
            "projectId": "p", "tracker": "github", "host": "github.com",
            "scope": "acme/app", "key": "1",
        });
        Ok(match method {
            "list" => json!({ "entries": [found], "errors": [] }),
            "detail" if input["key"] == "404" => return Err(json!({ "no": true })),
            "detail" => json!({
                "projectId": "p", "tracker": "github", "host": "github.com",
                "scope": "acme/app", "key": "1", "displayKey": "#1",
                "title": "Broken", "url": "https://github.com/acme/app/issues/1",
                "state": { "category": "open" },
            }),
            "resolveUrl" => found,
            "projectScope" => json!({
                "projectId": "p", "tracker": "github", "host": "github.com", "scope": "acme/app",
            }),
            "create" => json!({ "key": "2", "url": "https://github.com/acme/app/issues/2" }),
            "setState" if input["state"] == "refused" => return Err(json!({ "no": true })),
            _ => json!({}),
        })
    }
}

#[async_trait]
impl PullRequestActions for Forged {
    async fn pull_requests(&self, method: &str, input: Value) -> Result<Value, Value> {
        self.record(method, &input);
        Ok(match method {
            "detail" => json!({
                "state": "open", "mergeability": "mergeable",
                "url": "https://github.com/acme/app/pull/7",
                "checks": [{ "name": "ci", "status": *self.checks.lock().unwrap() }],
            }),
            "list" => json!({
                "entries": [{ "number": 7 }], "errors": [], "nextCursors": {},
            }),
            "runAction" if input["number"] == 13 => return Err(json!({ "no": true })),
            _ => json!({}),
        })
    }
}

#[async_trait]
impl ProjectShells for Forged {
    fn changes(&self, _after_sequence: i64) -> BoxStream<'static, Result<ProjectChange, Cause>> {
        futures_util::stream::pending().boxed()
    }

    async fn list(&self) -> Result<Vec<talia_contracts::OrchestrationProjectShell>, Cause> {
        Ok(Vec::new())
    }
}

const SOURCE: &str = r#"import { appendFileSync } from "node:fs";
const { workflow, step, issues, pullRequests, subject, runs } = T3;
const url = "https://github.com/acme/app/pull/7";
const change = { projectId: "p", host: "github.com", repository: "acme/app", number: 7 };
export default workflow(
  "t",
  { version: 1, payload: Schema.Struct({ dir: Schema.String }) },
  Effect.fn(function* ({ dir }) {
    yield* subject(change);
    yield* step("report", { returns: Schema.String }, Effect.gen(function* () {
      const [issue] = yield* issues.list({ project: "p", labels: ["bug"] });
      const detail = yield* issues.read(issue);
      yield* issues.comment({ project: "p", url: "https://github.com/acme/app/issues/1" }, detail.title);
      yield* issues.setState(issue, "closed");
      const filed = yield* issues.create({ project: "p", title: "Next" });
      const refused = yield* issues.setState(issue, "refused").pipe(
        Effect.as("taken"),
        Effect.catchTag("WorkflowForgeError", (error) => Effect.succeed(error.message)),
      );
      yield* pullRequests.comment({ project: "p", url }, filed.url);
      yield* pullRequests.act(change, "ready");
      appendFileSync(dir + "/log", "r");
      return refused;
    }));
    const standing = yield* pullRequests.wait("checks", { project: "p", url }, { until: "checks" });
    yield* step("after", { returns: Schema.Void }, Effect.gen(function* () {
      const about = yield* runs({ subject: change });
      const checks = Option.map(standing, (s) => s.checks).pipe(Option.getOrElse(() => "gone"));
      appendFileSync(dir + "/log", checks + about.length);
    }));
  }),
);
"#;

impl World {
    /// The server stops, `seconds` pass, another takes over and looks.
    async fn looked_after(&mut self, seconds: u64) {
        self.clock.advance(Duration::from_secs(seconds)).await;
        self.restart().await;
        self.engine.sweep().await.unwrap();
    }
}

#[tokio::test]
async fn a_step_acts_once_and_a_wait_on_checks_goes_on_after_restarts() {
    let Some(mut world) = world_of(SOURCE).await else {
        return;
    };
    let forge = Arc::new(Forged::default());
    *forge.checks.lock().unwrap() = "pending";
    world.outside.forge = Some(Forge {
        issues: forge.clone(),
        pull_requests: forge.clone(),
        projects: forge.clone(),
    });
    world.restart().await;
    let run = world.start("k").await;
    world.reaches(&run, "waiting").await;
    assert_eq!(world.log(), "r");

    world.looked_after(60).await;
    world.reaches(&run, "waiting").await;
    // Not asked again within the minute by one server.
    let looks = forge.calls("detail").len();
    world.engine.sweep().await.unwrap();
    assert_eq!(
        forge.calls("detail").len(),
        looks,
        "asked again within a minute"
    );

    *forge.checks.lock().unwrap() = "success";
    world.looked_after(61).await;
    world.reaches(&run, "completed").await;
    assert_eq!(world.log(), "rpassing1");
    // What it touched, and from which step: the pull request the run is about
    // learns its address from the first look at it.
    let id = run.clone();
    let touched = world
        .store
        .read(move |conn| store::references(conn, &id))
        .await
        .unwrap();
    let touched: Vec<(&str, &str, &str)> = touched
        .iter()
        .map(|row| {
            (
                row.kind.as_str(),
                row.steps_json.as_str(),
                row.origin.as_str(),
            )
        })
        .collect();
    assert_eq!(
        touched,
        [
            ("pullRequest", r#"["report","checks"]"#, "trigger"),
            ("issue", r#"["report"]"#, "step"),
            ("issue", r#"["report"]"#, "step"),
        ]
    );
    let id = run.clone();
    let row = world
        .store
        .read(move |conn| store::run(conn, &id))
        .await
        .unwrap()
        .unwrap();
    let kept = talia_json::parse(&row.subject_json.unwrap()).unwrap();
    assert_eq!(kept["url"], "https://github.com/acme/app/pull/7");

    for (method, times) in [
        ("comment", 2),
        ("create", 1),
        ("runAction", 1),
        ("setState", 2),
    ] {
        assert_eq!(forge.calls(method).len(), times, "{method}");
    }
    assert_eq!(
        forge.calls("list")[0],
        json!({ "projectId": "p", "labels": ["bug"], "state": "open" })
    );
    assert_eq!(
        forge.calls("create")[0],
        json!({
            "projectId": "p", "tracker": "github", "host": "github.com", "scope": "acme/app",
            "title": "Next", "body": "", "labels": [], "assignees": [],
        })
    );
    assert_eq!(
        forge.calls("runAction")[0],
        json!({
            "projectId": "p", "host": "github.com", "repository": "acme/app", "number": 7,
            "action": "ready",
        })
    );
}

/// Upstream's `WorkflowForge` over services that answer as these do
/// (`tests/upstream/TaliaForge.test.ts`): what each call asks of the tracker or
/// host, and what it says when refused.
#[tokio::test]
async fn each_call_asks_what_upstream_asks() {
    let recorded = include_str!("../../tests/fixtures/forge-calls.json");
    let cases: Vec<Value> = serde_json::from_str(recorded).unwrap();
    for case in cases {
        let forged = Arc::new(Forged::default());
        *forged.checks.lock().unwrap() = "success";
        let forge = Forge {
            issues: forged.clone(),
            pull_requests: forged.clone(),
            projects: forged.clone(),
        };
        let name = case["name"].as_str().unwrap();
        let mut touched = None;
        let done = forge.call(name, &case["args"], &mut touched).await;
        let calls = forged.calls.lock().unwrap().clone();
        let calls: Vec<Value> = calls
            .into_iter()
            .map(|(method, input)| json!([method, input]))
            .collect();
        assert_eq!(json!(calls), case["calls"], "{name} {}", case["args"]);
        assert_eq!(
            touched.map(|touched| touched.as_upstream()),
            case.get("touched").cloned(),
            "{name} {}",
            case["args"]
        );
        assert_eq!(
            done.err().map(Value::from),
            case.get("problem").cloned(),
            "{name} {}",
            case["args"]
        );
    }
}
