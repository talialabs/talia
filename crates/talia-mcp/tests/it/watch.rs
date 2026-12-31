//! `watch_pull_request` and `unwatch_pull_request` against the cases of
//! upstream's `PullRequestWatchService.test.ts`, over the threads of the link
//! tools, with the real log and engine and a host that answers as told.

use std::fs;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Feature, Need, Registry};
use talia_fold::Fold;
use talia_kernel::testing::id;
use talia_kernel::{
    EventSink, OrchestrationRegistry as _, PullRequestActions, Reads, WATCHED_DETAIL, Write,
};
use talia_log::LogFeature;
use talia_model::Event;
use talia_pull_requests::PullRequestCommands;
use talia_reads::ReadsFeature;
use talia_shell::ProjectShells;
use talia_store::{Options, StateDir, Store};

use crate::links::{Projects, said};
use crate::support::{World, fixture};

/// The host's summary of whichever pull request is asked for. `missing` in it
/// is what the read for who waits for checks says is not listed yet, `checks`
/// what it lists, and `null` for `missing` that this read fails.
struct Summary(Arc<Mutex<Result<Value, Value>>>);

#[async_trait]
impl PullRequestActions for Summary {
    async fn pull_requests(&self, method: &str, _input: Value) -> Result<Value, Value> {
        let mut answer = self.0.lock().unwrap().clone();
        let mut take = |name| answer.as_mut().ok()?.as_object_mut()?.remove(name);
        let (missing, checks) = (take("missing"), take("checks"));
        if method == WATCHED_DETAIL {
            return match missing {
                Some(Value::Null) => Err(json!({ "_tag": "PullRequestOperationError" })),
                Some(Value::Bool(true)) => {
                    Ok(json!({ "state": "open", "requiredChecksUnread": true }))
                }
                Some(names) => Ok(json!({
                    "state": "open", "missingRequiredChecks": names, "checks": checks,
                })),
                None => Ok(json!({ "state": "open" })),
            };
        }
        assert_eq!(method, "summary");
        answer
    }
}

struct Stack {
    store: Arc<Store>,
    projects: Arc<Projects>,
    host: Arc<Summary>,
    sink: Mutex<Option<Need<dyn EventSink>>>,
    reads: Mutex<Option<Need<dyn Reads>>>,
}

impl Feature for Stack {
    fn name(&self) -> &'static str {
        "stack"
    }
    fn register(&self, app: &mut Registry) {
        app.provides::<Store>(Arc::clone(&self.store));
        app.provides::<dyn ProjectShells>(self.projects.clone());
        app.provides::<dyn PullRequestActions>(self.host.clone());
        LogFeature.register(app);
        ReadsFeature.register(app);
        Fold.register(app);
        talia_engine::EngineFeature.register(app);
        let commands = Arc::new(PullRequestCommands::new(app.wants(), app.wants()));
        for kind in ["thread.pull-request.watch", "thread.pull-request.link"] {
            app.command(kind, commands.clone());
        }
        *self.sink.lock().unwrap() = Some(app.needs());
        *self.reads.lock().unwrap() = Some(app.needs());
    }
}

#[tokio::test]
async fn a_watch_is_started_and_stopped_as_upstream_does() {
    let recorded = fixture("wire/link-tools.json");
    let directory = tempfile::tempdir().unwrap();
    let environment = recorded["environmentId"].as_str().unwrap();
    fs::write(directory.path().join("environment-id"), environment).unwrap();
    let store = Store::open(Options::new(StateDir::new(directory.path())));
    let projects = recorded["projects"].as_object().unwrap().values();
    let projects = projects.map(|it| serde_json::from_value(it.clone()).expect("a project"));
    let answer = Arc::new(Mutex::new(Ok(json!({}))));
    let stack = Stack {
        store: Arc::new(store.await.unwrap()),
        projects: Arc::new(Projects(projects.collect())),
        host: Arc::new(Summary(Arc::clone(&answer))),
        sink: Mutex::default(),
        reads: Mutex::default(),
    };
    let world = World::stored(directory.path(), &stack);
    let sink = stack.sink.lock().unwrap().take().unwrap();
    let reads = stack.reads.lock().unwrap().take().unwrap();
    for event in recorded["seed"].as_array().unwrap() {
        let event: Event = serde_json::from_value(event.clone()).unwrap();
        let write = Write {
            events: vec![event],
            ..Write::default()
        };
        sink.get().write(write).await.unwrap();
    }
    let (full, _full) = world.sign_in("t-full").await;
    let (child, _child) = world.sign_in("t-child").await;

    let open = |checks: &str| Ok(json!({ "state": "open", "checksState": checks }));
    let ask = async |session, tool: &str, number: u64| {
        let params = json!({ "name": tool, "arguments": { "number": number } });
        said(&world.ask(session, "tools/call", params).await)
    };

    *answer.lock().unwrap() = open("pending");
    let started = ask(&full, "watch_pull_request", 9).await;
    assert_eq!(
        started["text"],
        json!({
            "host": "github.com", "repository": "acme/app", "number": 9,
            "url": "https://github.com/acme/app/pull/9",
            "watching": true, "wasWatching": false, "checksState": "pending",
        }),
        "{started}"
    );
    let again = ask(&full, "watch_pull_request", 9).await;
    assert_eq!(again["text"]["wasWatching"], true, "{again}");
    let stopped = ask(&full, "unwatch_pull_request", 9).await;
    assert_eq!(stopped["text"]["wasWatching"], true, "{stopped}");
    assert_eq!(stopped["text"]["watching"], false, "{stopped}");

    *answer.lock().unwrap() = open("passing");
    let passed = ask(&full, "watch_pull_request", 10).await;
    assert_eq!(passed["text"]["checksState"], "passing", "{passed}");
    assert_eq!(
        passed["text"]["next"],
        "Checks already pass on this head, so no wake will come for them. Act on that now; the watch still wakes you on later changes."
    );

    // Unlike upstream: a required check that has not begun is still to come,
    // whether the host lists others that passed or none yet.
    for (number, checks) in [(20, json!("passing")), (21, Value::Null)] {
        *answer.lock().unwrap() = Ok(json!({
            "state": "open", "checksState": checks, "missing": ["Check", "Late"],
        }));
        let early = ask(&full, "watch_pull_request", number).await;
        let told = &early["text"];
        assert_eq!(told["watching"], true, "{early}");
        assert_eq!(told["checksState"], "pending", "{early}");
        assert_eq!(
            told["next"],
            "Not every required check has begun on this head, so do not take it as passed. Still to come: Check, Late. End your turn; the watch wakes you when the checks have passed, when one fails, or when one does not come."
        );
        // The watch starts as one of running checks, so it holds the thread.
        let thread = reads.get().find_thread(&id("t-full")).await.unwrap();
        let thread = serde_json::to_value(thread.unwrap()).unwrap();
        let links = thread["pullRequests"].as_array().unwrap();
        let link = links.iter().find(|link| link["number"] == number).unwrap();
        assert_eq!(link["watch"]["checksPending"], true, "{link}");
    }
    // No wake is promised where a person must act first, or may have to, and
    // the thread does not count as working for it.
    for (number, check, said) in [
        (
            22,
            json!({ "name": "CI", "status": "action-required" }),
            "wait for a maintainer to approve them",
        ),
        (
            23,
            json!({ "name": "Workflow approval status", "status": "action-required", "placeholder": true }),
            "approval could not be read",
        ),
    ] {
        *answer.lock().unwrap() = Ok(json!({
            "state": "open", "checksState": "passing", "missing": ["Check"], "checks": [check],
        }));
        let held = ask(&full, "watch_pull_request", number).await;
        let next = held["text"]["next"].as_str().unwrap();
        assert!(next.contains("Still to come: Check. "), "{held}");
        assert!(next.contains(said), "{held}");
        assert!(!next.contains("the watch wakes you"), "{held}");
        assert_eq!(held["text"]["checksState"], "pending", "{held}");
        let thread = reads.get().find_thread(&id("t-full")).await.unwrap();
        let thread = serde_json::to_value(thread.unwrap()).unwrap();
        let links = thread["pullRequests"].as_array().unwrap();
        let link = links.iter().find(|link| link["number"] == number).unwrap();
        assert_ne!(link["watch"]["checksPending"], true, "{link}");
    }
    // Where what is required cannot be read, nothing is called passed.
    for (number, missing) in [(24, Value::Null), (25, json!(true))] {
        *answer.lock().unwrap() =
            Ok(json!({ "state": "open", "checksState": "passing", "missing": missing }));
        let unread = ask(&full, "watch_pull_request", number).await;
        let told = &unread["text"];
        assert_eq!(told["watching"], true, "{unread}");
        assert_eq!(told.get("checksState"), None, "{unread}");
        let next = told["next"].as_str().unwrap();
        assert!(next.contains("could not be confirmed"), "{unread}");
    }

    *answer.lock().unwrap() = Ok(json!({ "state": "merged" }));
    let merged = ask(&full, "watch_pull_request", 11).await;
    assert_eq!(merged["text"]["watching"], false, "{merged}");
    assert_eq!(merged["text"]["state"], "merged");
    assert_eq!(
        merged["text"]["next"],
        "This PR is already merged, so there is nothing to watch. Report that and end your turn."
    );

    // A host error can recover while the watch is on; a missing tool cannot.
    *answer.lock().unwrap() = Err(json!({ "_tag": "PullRequestOperationError" }));
    let offline = ask(&full, "watch_pull_request", 12).await;
    assert_eq!(offline["text"]["watching"], true, "{offline}");
    *answer.lock().unwrap() = Err(json!({
        "_tag": "PullRequestUnavailableError", "reason": "cli-missing",
        "detail": "gh is not installed.",
    }));
    let unusable = ask(&full, "watch_pull_request", 13).await;
    assert_eq!(unusable["isError"], true, "{unusable}");
    assert_eq!(
        unusable["failure"]["tag"], "PullRequestUnavailableError",
        "{unusable}"
    );

    // A subagent is not offered the tool at all.
    let refused = ask(&child, "watch_pull_request", 14).await;
    assert_eq!(refused["message"], "Tool 'watch_pull_request' not found");
}
