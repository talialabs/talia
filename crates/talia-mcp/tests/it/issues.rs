//! The issue tools against the cases of upstream's
//! `toolkits/issues/handlers.test.ts`, over the threads of the link tools, with
//! the real log, engine and link commands and trackers that answer as told.

use std::fs;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Feature, Need, Registry};
use talia_fold::Fold;
use talia_issues::IssueCommands;
use talia_kernel::{EventSink, IssueActions, OrchestrationRegistry as _, Write};
use talia_log::LogFeature;
use talia_model::Event;
use talia_reads::ReadsFeature;
use talia_shell::ProjectShells;
use talia_store::{Options, StateDir, Store};

use crate::links::{Projects, said};
use crate::support::{World, fixture};

const URL: &str = "https://github.com/Acme/App/issues/7";

/// The answers of upstream's test: the caller's repository, but for `acme/api`,
/// which no project has.
struct Tracker(Arc<Mutex<Vec<(String, Value)>>>);

#[async_trait]
impl IssueActions for Tracker {
    async fn issues(&self, method: &str, input: Value) -> Result<Value, Value> {
        self.0
            .lock()
            .unwrap()
            .push((method.to_owned(), input.clone()));
        let at = json!({
            "projectId": "project:one", "tracker": "github", "host": "github.com",
            "scope": "acme/app",
        });
        let detail = json!({
            "displayKey": "#7", "title": "Seven", "url": URL, "writable": true,
            "state": { "category": "open", "name": "open" }, "states": [],
            "capabilities": {}, "author": null, "assignees": [{ "login": "octo" }],
            "labels": [{ "name": "bug" }], "createdAt": "2026-08-01T00:00:00.000Z",
            "updatedAt": "2026-08-02T00:00:00.000Z", "closedAt": null, "body": "Steps",
            "comments": [], "commentsCursor": null, "linkedPullRequests": [],
        });
        Ok(match method {
            "projectScope" => at,
            "detail" | "linkMetadata" => detail,
            "resolveUrl" => {
                let url = input["url"].as_str().unwrap();
                let lent = url.contains("acme/api");
                let mut found = at;
                found["key"] = url.rsplit('/').next().unwrap().into();
                found["writable"] = (!lent).into();
                if lent {
                    found["projectId"] = "project:other".into();
                    found["scope"] = "acme/api".into();
                }
                found
            }
            "create" => json!({ "key": "8", "url": URL, "displayKey": "#8" }),
            _ => Value::Null,
        })
    }
}

struct Stack {
    store: Arc<Store>,
    projects: Arc<Projects>,
    tracker: Arc<Tracker>,
    sink: Mutex<Option<Need<dyn EventSink>>>,
}

impl Feature for Stack {
    fn name(&self) -> &'static str {
        "stack"
    }
    fn register(&self, app: &mut Registry) {
        app.provides::<Store>(Arc::clone(&self.store));
        app.provides::<dyn ProjectShells>(self.projects.clone());
        app.provides::<dyn IssueActions>(self.tracker.clone());
        LogFeature.register(app);
        ReadsFeature.register(app);
        Fold.register(app);
        talia_engine::EngineFeature.register(app);
        let commands = Arc::new(IssueCommands);
        for kind in ["thread.issue.link", "thread.issue.unlink"] {
            app.command(kind, commands.clone());
        }
        *self.sink.lock().unwrap() = Some(app.needs());
    }
}

#[tokio::test]
async fn issues_are_read_changed_and_linked_as_upstream_does() {
    let recorded = fixture("wire/link-tools.json");
    let directory = tempfile::tempdir().unwrap();
    let environment = recorded["environmentId"].as_str().unwrap();
    fs::write(directory.path().join("environment-id"), environment).unwrap();
    let store = Store::open(Options::new(StateDir::new(directory.path())));
    let projects = recorded["projects"].as_object().unwrap().values();
    let projects = projects.map(|it| serde_json::from_value(it.clone()).expect("a project"));
    let asked = Arc::new(Mutex::new(Vec::new()));
    let stack = Stack {
        store: Arc::new(store.await.unwrap()),
        projects: Arc::new(Projects(projects.collect())),
        tracker: Arc::new(Tracker(Arc::clone(&asked))),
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
    let ask = async |tool: &str, arguments: Value| {
        let params = json!({ "name": tool, "arguments": arguments });
        said(&world.ask(&full, "tools/call", params).await)
    };
    let identity = json!({
        "projectId": "project:one", "tracker": "github", "host": "github.com",
        "scope": "acme/app", "key": "7", "url": URL,
    });
    let with = |key: &str, value: Value| {
        let mut answer = identity.clone();
        answer[key] = value;
        answer
    };

    let linked = ask("link_issue", json!({ "url": URL })).await;
    assert_eq!(
        linked["text"],
        with("alreadyLinked", false.into()),
        "{linked}"
    );
    let again = ask("link_issue", json!({ "url": URL })).await;
    assert_eq!(again["text"], with("alreadyLinked", true.into()), "{again}");

    let listed = ask("list_thread_issues", json!({})).await;
    let issue = &listed["text"]["issues"][0];
    assert_eq!(
        (
            &issue["key"],
            &issue["title"],
            &issue["displayKey"],
            &issue["source"]
        ),
        (&json!("7"), &json!("Seven"), &json!("#7"), &json!("agent")),
        "{listed}"
    );
    let unlinked = ask("unlink_issue", json!({ "url": URL })).await;
    assert_eq!(
        unlinked["text"],
        with("wasLinked", true.into()),
        "{unlinked}"
    );
    let listed = ask("list_thread_issues", json!({})).await;
    assert_eq!(listed["text"], json!({ "issues": [] }), "{listed}");

    let read = ask("read_issue", json!({ "key": "7" })).await;
    assert_eq!(read["text"]["assignees"], json!(["octo"]), "{read}");
    assert_eq!(read["text"]["labels"], json!(["bug"]));
    assert_eq!(read["text"]["url"], URL);

    // Another project only lends its checkout: it can be read, not linked.
    let lent = "https://github.com/acme/api/issues/5";
    for arguments in [
        json!({ "url": lent }),
        json!({ "url": lent, "projectId": "project:one" }),
    ] {
        let refused = ask("link_issue", arguments).await;
        assert_eq!(refused["isError"], true, "{refused}");
        assert_eq!(
            refused["failure"]["tag"], "IssueOperationError",
            "{refused}"
        );
    }

    asked.lock().unwrap().clear();
    let made = ask("create_issue", json!({ "title": "Label typo" })).await;
    assert_eq!(made["text"]["key"], "8", "{made}");
    assert_eq!(
        asked.lock().unwrap().last().unwrap().1,
        json!({
            "projectId": "project:one", "tracker": "github", "host": "github.com",
            "scope": "acme/app", "title": "Label typo", "body": "", "labels": [],
            "assignees": [],
        })
    );
    let state = ask(
        "set_issue_state",
        json!({ "key": "eng-7", "state": "closed" }),
    )
    .await;
    assert_eq!(state["text"]["key"], "ENG-7", "{state}");
    assert!(state["text"].get("url").is_none(), "{state}");
}
