//! The thread tools over the threads upstream was recorded on
//! (`tests/upstream/TaliaMcpThreads.test.ts`), with the real log and engine.

use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::stream::BoxStream;
use serde_json::{Value, json};
use talia_app::{Feature, Need, Registry};
use talia_contracts::OrchestrationProjectShell;
use talia_fold::Fold;
use talia_kernel::{Cause, EventSink, PolicyResolver, Write};
use talia_log::LogFeature;
use talia_model::{Event, ModelSelection, Thread};
use talia_provider::RuntimePolicy;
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

/// A thread's folder, which queueing a message asks for.
struct Folders;

#[async_trait]
impl PolicyResolver for Folders {
    async fn resolve(
        &self,
        thread: &Thread,
        _selection: &ModelSelection,
        _include_workspace: bool,
    ) -> Result<RuntimePolicy, Cause> {
        Ok(RuntimePolicy {
            runtime_mode: thread.runtime_mode,
            interaction_mode: thread.interaction_mode,
            cwd: Some("/work".to_owned()),
            approval_policy: None,
            sandbox_policy: None,
            max_runtime_mode: None,
            workspace: None,
            environment: Default::default(),
        })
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
        app.provides::<dyn PolicyResolver>(Arc::new(Folders));
        LogFeature.register(app);
        ReadsFeature.register(app);
        Fold.register(app);
        talia_engine::EngineFeature.register(app);
        talia_cmd_message::CmdMessage.register(app);
        *self.sink.lock().unwrap() = Some(app.needs());
    }
}

#[tokio::test]
async fn lists_reads_sends_and_waits_are_upstreams() {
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
    let namespace = session.credential_id.clone();

    let mut wrong = Vec::new();
    for call in recorded["calls"].as_array().unwrap() {
        let params = json!({ "name": call["tool"], "arguments": call["arguments"] });
        let asked = world.ask(&session, "tools/call", params);
        // Time passes for the call that waits for a run that goes on.
        let done = AtomicBool::new(false);
        let time = async {
            while !done.load(Ordering::SeqCst) {
                if world.clock.sleepers() > 0 {
                    world.clock.advance(Duration::from_millis(1)).await;
                }
                tokio::task::yield_now().await;
            }
        };
        let asked = async {
            let answer = asked.await;
            done.store(true, Ordering::SeqCst);
            answer
        };
        let answer = tokio::join!(asked, time).0;
        // The caller's part of the ids is its own on each side.
        let seen = talia_json::stringify(&said(&answer)).replace(&namespace, "namespace-talia");
        let seen: Value = serde_json::from_str(&seen).unwrap();
        let expected = said(call);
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
