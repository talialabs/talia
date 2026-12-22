//! `watch_pull_request` and `unwatch_pull_request` against the cases of
//! upstream's `PullRequestWatchService.test.ts`, over the threads of the link
//! tools, with the real log and engine and a host that answers as told.

use std::fs;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Feature, Need, Registry};
use talia_fold::Fold;
use talia_kernel::{EventSink, OrchestrationRegistry as _, PullRequestActions, Write};
use talia_log::LogFeature;
use talia_model::Event;
use talia_pull_requests::PullRequestCommands;
use talia_reads::ReadsFeature;
use talia_shell::ProjectShells;
use talia_store::{Options, StateDir, Store};

use crate::links::{Projects, said};
use crate::support::{World, fixture};

/// The host's summary of whichever pull request is asked for.
struct Summary(Arc<Mutex<Result<Value, Value>>>);

#[async_trait]
impl PullRequestActions for Summary {
    async fn pull_requests(&self, method: &str, _input: Value) -> Result<Value, Value> {
        assert_eq!(method, "summary");
        self.0.lock().unwrap().clone()
    }
}

struct Stack {
    store: Arc<Store>,
    projects: Arc<Projects>,
    host: Arc<Summary>,
    sink: Mutex<Option<Need<dyn EventSink>>>,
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
    };
    let world = World::stored(directory.path(), &stack);
    let sink = stack.sink.lock().unwrap().take().unwrap();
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
