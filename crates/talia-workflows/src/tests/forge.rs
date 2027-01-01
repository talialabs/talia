//! `T3.issues` and `T3.pullRequests` in a step, and `pullRequests.wait`, over a
//! tracker and a host a test answers for.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt as _;
use futures_util::stream::BoxStream;
use serde_json::{Value, json};
use talia_kernel::{Cause, IssueActions, PullRequestActions, WATCHED_DETAIL};
use talia_shell::{ProjectChange, ProjectShells};
use tokio::sync::watch;

use super::{World, world_of};
use crate::opened::Forge;
use crate::store;

/// Records each call; `checks` is what the pull request's one check says.
#[derive(Default)]
pub(super) struct Forged {
    calls: Mutex<Vec<(String, Value)>>,
    checks: Mutex<&'static str>,
    /// Whether the branch requires a check that is not listed yet.
    missing: AtomicBool,
    /// Whether which checks the branch requires cannot be read.
    unread: AtomicBool,
    /// What a check that is not required says, if there is one.
    optional: Mutex<Option<&'static str>>,
    /// The commit the pull request is at.
    head: Mutex<&'static str>,
    /// While set, a pull request comment is not answered until `free` says.
    held: AtomicBool,
    free: watch::Sender<bool>,
}

impl Forged {
    fn record(&self, method: &str, input: &Value) {
        self.calls
            .lock()
            .unwrap()
            .push((method.to_owned(), input.clone()));
    }

    pub(super) fn calls(&self, method: &str) -> Vec<Value> {
        let calls = self.calls.lock().unwrap();
        calls
            .iter()
            .filter(|(name, _)| name == method)
            .map(|(_, input)| input.clone())
            .collect()
    }
}

/// A listing's word on what it could not read.
fn unread() -> Value {
    json!({ "projectId": "p", "projectTitle": "App", "message": "app could not be read." })
}

#[async_trait]
impl IssueActions for Forged {
    async fn issues(&self, method: &str, input: Value) -> Result<Value, Value> {
        self.record(method, &input);
        let found = json!({
            "projectId": "p", "tracker": "github", "host": "github.com",
            "scope": "acme/app", "key": "1",
        });
        let refused = |operation: &str| json!({ "_tag": "IssueOperationError", "operation": operation, "detail": "refused" });
        Ok(match method {
            "list" if input["labels"][0] == "none" => {
                json!({ "entries": [], "errors": [unread()] })
            }
            "list" => json!({ "entries": [found], "errors": [] }),
            "detail" if input["key"] == "404" => return Err(refused("detail")),
            "detail" if input["key"] == "401" => {
                return Err(json!({
                    "_tag": "IssueUnavailableError", "reason": "unauthenticated",
                }));
            }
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
            "setState" if input["state"] == "refused" => return Err(refused("setState")),
            _ => json!({}),
        })
    }
}

#[async_trait]
impl PullRequestActions for Forged {
    async fn pull_requests(&self, method: &str, input: Value) -> Result<Value, Value> {
        self.record(method, &input);
        if method == "comment" && self.held.load(Ordering::Relaxed) {
            let mut free = self.free.subscribe();
            let _ = free.wait_for(|free| *free).await;
        }
        Ok(match method {
            "detail" | WATCHED_DETAIL => {
                let status = *self.checks.lock().unwrap();
                let mut detail = json!({
                    "state": "open", "mergeability": "mergeable",
                    "url": "https://github.com/acme/app/pull/7",
                    "headSha": *self.head.lock().unwrap(),
                    "checks": [{ "name": "ci", "status": status, "required": true }],
                });
                if status == "none" {
                    detail["checks"] = json!([]);
                }
                // As the service: a page's answer never names them.
                if method == WATCHED_DETAIL && self.missing.load(Ordering::Relaxed) {
                    detail["missingRequiredChecks"] = json!(["late"]);
                }
                if method == WATCHED_DETAIL && self.unread.load(Ordering::Relaxed) {
                    detail["requiredChecksUnread"] = json!(true);
                }
                if let Some(status) = *self.optional.lock().unwrap() {
                    let optional = json!({ "name": "lint", "status": status, "required": false });
                    detail["checks"].as_array_mut().unwrap().push(optional);
                }
                detail
            }
            "list" if input["query"] == "none" => json!({
                "entries": [], "errors": [unread()], "nextCursors": {},
            }),
            "list" => json!({
                "entries": [{ "number": 7 }], "errors": [], "nextCursors": {},
            }),
            "runAction" if input["number"] == 13 => {
                return Err(json!({
                    "_tag": "PullRequestOperationError", "operation": "runAction",
                    "detail": "refused",
                }));
            }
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
        Effect.catchTag("WorkflowForgeError", (error) =>
          Effect.succeed(`${error.message}, ${error.cause._tag}, ${error.cause.message}`)),
      );
      yield* pullRequests.comment({ project: "p", url }, filed.url);
      yield* pullRequests.act(change, "ready");
      appendFileSync(dir + "/log", "r(" + refused + ")");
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
    let refused = "r(Could not change the issue's state, IssueOperationError, \
                   Issue operation setState failed: refused)";
    assert_eq!(world.log(), refused);

    world.looked_after(60).await;
    world.reaches(&run, "waiting").await;
    // Not asked again within the minute by one server.
    let looks = forge.calls(WATCHED_DETAIL).len();
    world.engine.sweep().await.unwrap();
    assert_eq!(
        forge.calls(WATCHED_DETAIL).len(),
        looks,
        "asked again within a minute"
    );

    *forge.checks.lock().unwrap() = "success";
    world.looked_after(61).await;
    world.reaches(&run, "completed").await;
    assert_eq!(world.log(), format!("{refused}passing1"));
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

const WAITS: &str = r#"import { appendFileSync } from "node:fs";
const { workflow, step, pullRequests } = T3;
const change = { projectId: "p", host: "github.com", repository: "acme/app", number: 7 };
export default workflow(
  "t",
  { version: 1, payload: Schema.Struct({ dir: Schema.String }) },
  Effect.fn(function* ({ dir }) {
    const standing = yield* pullRequests.wait("checks", change, { until: "checks" });
    yield* step("after", { returns: Schema.Void }, Effect.sync(() =>
      appendFileSync(dir + "/log", Option.getOrThrow(standing).checks)));
  }),
);
"#;

impl World {
    /// `seconds` pass and the same server looks again.
    async fn looks_after(&self, seconds: u64) {
        self.clock.advance(Duration::from_secs(seconds)).await;
        self.engine.sweep().await.unwrap();
    }
}

/// A run that waits for the checks of a pull request whose branch requires a
/// check that has not begun, the listed one being as `checks` says.
async fn waits_for_a_missing_one(checks: &'static str) -> Option<(World, Arc<Forged>, String)> {
    let mut world = world_of(WAITS).await?;
    let forge = Arc::new(Forged::default());
    *forge.checks.lock().unwrap() = checks;
    forge.missing.store(true, Ordering::Relaxed);
    world.outside.forge = Some(Forge {
        issues: forge.clone(),
        pull_requests: forge.clone(),
        projects: forge.clone(),
    });
    world.restart().await;
    let run = world.start("k").await;
    world.reaches(&run, "waiting").await;
    Some((world, forge, run))
}

#[tokio::test]
async fn a_wait_on_checks_does_not_pass_before_a_required_one_has_begun() {
    for listed in ["success", "none"] {
        let Some((world, forge, run)) = waits_for_a_missing_one(listed).await else {
            return;
        };
        for _ in 0..3 {
            world.looks_after(61).await;
        }
        assert_eq!(world.status(&run).await, "waiting", "{listed}");
        // It begins, and then has passed.
        forge.missing.store(false, Ordering::Relaxed);
        *forge.checks.lock().unwrap() = "pending";
        world.looks_after(61).await;
        assert_eq!(world.status(&run).await, "waiting", "{listed}");
        *forge.checks.lock().unwrap() = "success";
        world.looks_after(61).await;
        world.ends(&run, "completed").await;
        assert_eq!(world.log(), "passing", "{listed}");
    }
}

#[tokio::test]
async fn a_failed_check_ends_a_wait_while_a_required_one_is_missing() {
    let Some((world, _, run)) = waits_for_a_missing_one("failure").await else {
        return;
    };
    world.looks_after(61).await;
    world.ends(&run, "completed").await;
    assert_eq!(world.log(), "failing");
}

#[tokio::test]
async fn a_failed_check_that_is_not_required_does_not_end_a_wait_for_a_missing_one() {
    for listed in ["success", "none"] {
        let Some((world, forge, run)) = waits_for_a_missing_one(listed).await else {
            return;
        };
        *forge.optional.lock().unwrap() = Some("failure");
        world.looks_after(61).await;
        assert_eq!(world.status(&run).await, "waiting", "{listed}");
        forge.missing.store(false, Ordering::Relaxed);
        *forge.checks.lock().unwrap() = "success";
        world.looks_after(61).await;
        world.ends(&run, "completed").await;
        assert_eq!(world.log(), "passing", "{listed}");
    }
}

#[tokio::test]
async fn a_wait_does_not_pass_while_what_is_required_cannot_be_read() {
    for read_in_time in [true, false] {
        let Some((world, forge, run)) = waits_for_a_missing_one("success").await else {
            return;
        };
        forge.missing.store(false, Ordering::Relaxed);
        forge.unread.store(true, Ordering::Relaxed);
        world.looks_after(61).await;
        world.looks_after(13 * 60).await;
        assert_eq!(world.status(&run).await, "waiting");
        forge.unread.store(!read_in_time, Ordering::Relaxed);
        world.looks_after(121).await;
        world.ends(&run, "completed").await;
        let told = if read_in_time { "passing" } else { "pending" };
        assert_eq!(world.log(), told);
    }
}

#[tokio::test]
async fn waits_on_one_pull_request_share_a_read() {
    let Some((world, forge, run)) = waits_for_a_missing_one("success").await else {
        return;
    };
    let other = world.start("other").await;
    world.reaches(&other, "waiting").await;
    // Past the looks each wait may already have had.
    let before = forge.calls(WATCHED_DETAIL).len();
    world.looks_after(61).await;
    assert_eq!(forge.calls(WATCHED_DETAIL).len(), before + 1);
    forge.missing.store(false, Ordering::Relaxed);
    world.looks_after(61).await;
    world.ends(&run, "completed").await;
    world.ends(&other, "completed").await;
}

#[tokio::test]
async fn a_required_check_that_never_comes_ends_the_wait_but_not_as_passed() {
    let Some((world, forge, run)) = waits_for_a_missing_one("pending").await else {
        return;
    };
    // The time counts from when nothing else runs, and anew after a push.
    world.looks_after(20 * 60).await;
    *forge.checks.lock().unwrap() = "success";
    world.looks_after(61).await;
    world.looks_after(14 * 60).await;
    *forge.head.lock().unwrap() = "pushed";
    world.looks_after(61).await;
    world.looks_after(14 * 60).await;
    assert_eq!(world.status(&run).await, "waiting");
    world.looks_after(61).await;
    world.ends(&run, "completed").await;
    assert_eq!(world.log(), "pending");
}

const WRITES: &str = r#"import { appendFileSync } from "node:fs";
const { workflow, step, pullRequests } = T3;
const change = { projectId: "p", host: "github.com", repository: "acme/app", number: 7 };
export default workflow(
  "t",
  { version: 1, payload: Schema.Struct({ dir: Schema.String }) },
  Effect.fn(function* ({ dir }) {
    yield* step("write", { returns: Schema.Void }, Effect.gen(function* () {
      yield* pullRequests.comment(change, "hi").pipe(Effect.timeout("1 hour"), Effect.orDie);
      appendFileSync(dir + "/log", "w");
    }));
    yield* step("after", { returns: Schema.Void },
      Effect.sync(() => appendFileSync(dir + "/log", "old")));
  }),
);
"#;

#[tokio::test]
async fn a_definition_saved_while_a_step_writes_does_not_write_twice() {
    let Some(mut world) = world_of(WRITES).await else {
        return;
    };
    let forge = Arc::new(Forged::default());
    forge.held.store(true, Ordering::Relaxed);
    world.outside.forge = Some(Forge {
        issues: forge.clone(),
        pull_requests: forge.clone(),
        projects: forge.clone(),
    });
    world.restart().await;
    let run = world.start("k").await;
    world
        .watched("the comment", || !forge.calls("comment").is_empty())
        .await;

    let file = world.home.path().join("workflows/t.ts");
    std::fs::write(file, WRITES.replace(r#""old""#, r#""new""#)).unwrap();
    world.definitions.reload().await;
    // It does not wait for the step, which goes on.
    world.engine.reloaded().await.unwrap();
    // Long enough for an interrupt that wrongly cut the step off to show.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(world.status(&run).await, "running");
    forge.free.send_replace(true);
    world.ends(&run, "completed").await;
    assert_eq!(world.log(), "wnew");
    assert_eq!(forge.calls("comment").len(), 1);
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
            done.err().map(|refused| Value::from(refused.to_string())),
            case.get("problem").cloned(),
            "{name} {}",
            case["args"]
        );
    }
}
