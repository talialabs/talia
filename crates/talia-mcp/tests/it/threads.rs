//! The thread tools over the threads upstream was recorded on
//! (`tests/upstream/TaliaMcpThreads.test.ts`), with the real log and engine.

use std::fs;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use futures_util::stream::BoxStream;
use serde_json::{Value, json};
use talia_app::{Feature, Need, Registry};
use talia_contracts::OrchestrationProjectShell;
use talia_fold::Fold;
use talia_kernel::{Cause, EventSink, Write};
use talia_log::LogFeature;
use talia_model::Event;
use talia_reads::ReadsFeature;
use talia_shell::{ProjectChange, ProjectShells};
use talia_store::{Options, StateDir, Store};

use crate::support::{World, fixture};

struct Projects;

#[async_trait]
impl ProjectShells for Projects {
    async fn list(&self) -> Result<Vec<OrchestrationProjectShell>, Cause> {
        let project = |id: &str| {
            let at = "2026-01-01T00:00:00.000Z";
            serde_json::from_value(json!({
                "id": id, "title": id, "workspaceRoot": "/work", "repositoryIdentity": null,
                "defaultModelSelection": null, "scripts": [], "createdAt": at, "updatedAt": at,
            }))
            .expect("a project")
        };
        Ok(vec![project("project:one"), project("project:two")])
    }

    fn changes(&self, _after: i64) -> BoxStream<'static, Result<ProjectChange, Cause>> {
        Box::pin(futures_util::stream::empty())
    }
}

struct Stack {
    store: Arc<Store>,
    sink: Mutex<Option<Need<dyn EventSink>>>,
}

impl Feature for Stack {
    fn name(&self) -> &'static str {
        "stack"
    }
    fn register(&self, app: &mut Registry) {
        app.provides::<Store>(Arc::clone(&self.store));
        app.provides::<dyn ProjectShells>(Arc::new(Projects));
        LogFeature.register(app);
        ReadsFeature.register(app);
        Fold.register(app);
        talia_engine::EngineFeature.register(app);
        *self.sink.lock().unwrap() = Some(app.needs());
    }
}

#[tokio::test]
async fn lists_and_reads_are_upstreams() {
    let recorded = fixture("wire/thread-tools.json");
    let directory = tempfile::tempdir().unwrap();
    let environment = recorded["environmentId"].as_str().unwrap();
    fs::write(directory.path().join("environment-id"), environment).unwrap();
    let store = Store::open(Options::new(StateDir::new(directory.path())));
    let stack = Stack {
        store: Arc::new(store.await.unwrap()),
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
    let (session, _lease) = world.sign_in("t-running").await;

    let mut wrong = Vec::new();
    for call in recorded["calls"].as_array().unwrap() {
        let params = json!({ "name": call["tool"], "arguments": call["arguments"] });
        let answer = world.ask(&session, "tools/call", params).await;
        let (seen, expected) = (said(&answer), said(call));
        if seen != expected {
            wrong.push(format!(
                "{}:\n  talia    {seen}\n  upstream {expected}",
                call["label"]
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// What the agent reads: the refusal of the call, or the text of its result and
/// whether it failed.
fn said(answer: &Value) -> Value {
    if !answer["error"].is_null() {
        return answer["error"].clone();
    }
    let text = answer["result"]["content"][0]["text"].as_str();
    let text = text.map(|text| serde_json::from_str(text).unwrap_or_else(|_| json!(text)));
    json!({ "isError": answer["result"]["isError"], "text": text })
}
