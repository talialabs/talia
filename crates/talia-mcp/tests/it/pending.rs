//! `t3_pending_request`, over the questions upstream was recorded on
//! (`tests/upstream/TaliaMcpPending.test.ts`), with the real log and engine.

use std::collections::HashMap;
use std::fs;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use talia_app::{Feature, Need, Registry};
use talia_cmd_control::CmdControl;
use talia_fold::Fold;
use talia_kernel::{EventSink, Write};
use talia_log::LogFeature;
use talia_model::Event;
use talia_reads::ReadsFeature;
use talia_store::{Options, StateDir, Store};

use crate::links::said;
use crate::support::{World, fixture, told};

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
        LogFeature.register(app);
        ReadsFeature.register(app);
        Fold.register(app);
        talia_engine::EngineFeature.register(app);
        CmdControl.register(app);
        *self.sink.lock().unwrap() = Some(app.needs());
    }
}

/// What was said, but for the place in the log an answer got: talia's log
/// holds the seed too, upstream's does not.
fn comparable(answer: &Value) -> Value {
    let mut said = said(answer);
    if said["text"]["sequence"].is_u64() {
        said["text"]["sequence"] = json!("a place in the log");
    }
    said
}

#[tokio::test]
async fn questions_are_read_and_answered_as_upstream_does() {
    let recorded = fixture("wire/pending-tools.json");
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

    let mut signed_in = HashMap::new();
    let mut wrong = Vec::new();
    for call in recorded["calls"].as_array().unwrap() {
        let caller = call["caller"].as_str().unwrap();
        let thread = recorded["callers"][caller]["thread"].as_str().unwrap();
        if !signed_in.contains_key(thread) {
            signed_in.insert(thread.to_owned(), world.sign_in(thread).await);
        }
        let (session, _lease) = &signed_in[thread];
        let params = json!({ "name": call["tool"], "arguments": call["arguments"] });
        let answer = world.ask(session, "tools/call", params).await;
        let (seen, expected) = (comparable(&answer), told(&comparable(call)));
        if seen != expected {
            let label = &call["label"];
            wrong.push(format!(
                "{label}:\n  talia    {seen}\n  upstream {expected}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
