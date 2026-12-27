//! `write_pull_request_guides` and `read_pull_request_guide`, against what
//! upstream answered (`tests/upstream/TaliaMcpGuides.test.ts`), with a guide
//! service that answers as the recorder's did. The calling thread is the
//! running one of the link tools' recording.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Feature, Need, Registry};
use talia_contracts::OrchestrationProjectShell;

use talia_fold::Fold;
use talia_kernel::{EventSink, PullRequestActions, Write};
use talia_log::LogFeature;
use talia_model::Event;
use talia_pull_requests::project_for_repository;
use talia_reads::ReadsFeature;
use talia_shell::ProjectShells;
use talia_store::{Options, StateDir, Store};

use crate::links::{Projects, said};
use crate::support::{World, fixture, told};

struct Guides {
    projects: Vec<OrchestrationProjectShell>,
    answers: Value,
    asked: Mutex<Vec<Value>>,
}

impl Guides {
    /// What `talia-pull-requests` answers to `guideProject`.
    fn holding(&self, input: &Value) -> Value {
        let text = |key: &str| input[key].as_str().unwrap_or_default();
        let projects: Vec<(String, Value)> = self
            .projects
            .iter()
            .filter_map(|project| {
                let identity = serde_json::to_value(&project.repository_identity).unwrap();
                (!identity.is_null()).then(|| (project.id.as_str().to_owned(), identity))
            })
            .collect();
        let preferred = input["preferred"].as_str();
        let found = project_for_repository(&projects, text("host"), text("repository"), preferred);
        json!({ "projectId": found })
    }
}

#[async_trait]
impl PullRequestActions for Guides {
    async fn pull_requests(&self, method: &str, input: Value) -> Result<Value, Value> {
        let asked = match method {
            "guideProject" => return Ok(self.holding(&input)),
            "writeReviewGuide" => "generate",
            "reviewGuide" => "get",
            other => panic!("not asked of guides: {other}"),
        };
        let number = input["number"].to_string();
        self.asked
            .lock()
            .unwrap()
            .push(json!({ "method": asked, "reference": input }));
        let known = &self.answers[&number];
        if !known["error"].is_null() && (asked == "generate" || known["get"].is_null()) {
            let mut error = known["error"].clone();
            if let (Some(operation), Some(detail)) =
                (error["operation"].as_str(), error["detail"].as_str())
            {
                let message = format!("{operation}: {detail}");
                error["message"] = message.into();
            }
            return Err(error);
        }
        let mut answer = known["get"].clone();
        if asked == "generate" {
            answer["started"] = known["started"].clone();
        }
        Ok(answer)
    }
}

struct Stack {
    projects: Arc<Projects>,
    guides: Arc<Guides>,
    store: Arc<Store>,
    sink: Mutex<Option<Need<dyn EventSink>>>,
}

impl Feature for Stack {
    fn name(&self) -> &'static str {
        "stack"
    }
    fn register(&self, app: &mut Registry) {
        app.provides::<dyn ProjectShells>(self.projects.clone());
        app.provides::<dyn PullRequestActions>(self.guides.clone());
        app.provides::<Store>(Arc::clone(&self.store));
        LogFeature.register(app);
        ReadsFeature.register(app);
        Fold.register(app);
        talia_engine::EngineFeature.register(app);
        *self.sink.lock().unwrap() = Some(app.needs());
    }
}

/// The recorder's project of the calling thread is this one's here.
fn here(value: &Value) -> Value {
    let text = value
        .to_string()
        .replace("project:talia-mcp\"", "project:one\"");
    serde_json::from_str(&text).unwrap()
}

#[tokio::test]
async fn guides_are_started_and_read_as_upstream_does() {
    let recorded = here(&fixture("wire/guide-tools.json"));
    let projects: Vec<OrchestrationProjectShell> =
        serde_json::from_value(recorded["projects"].clone()).unwrap();
    let guides = Arc::new(Guides {
        projects: projects.clone(),
        answers: recorded["answers"].clone(),
        asked: Mutex::default(),
    });
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Options::new(StateDir::new(directory.path())));
    let stack = Stack {
        projects: Arc::new(Projects(projects)),
        guides: Arc::clone(&guides),
        store: Arc::new(store.await.unwrap()),
        sink: Mutex::default(),
    };
    let world = World::stored(directory.path(), &stack);
    let sink = stack.sink.lock().unwrap().take().unwrap();
    for event in fixture("wire/link-tools.json")["seed"].as_array().unwrap() {
        let event: Event = serde_json::from_value(event.clone()).unwrap();
        let write = Write {
            events: vec![event],
            ..Write::default()
        };
        sink.get().write(write).await.unwrap();
    }
    let agent = world.sign_in("t-full").await;

    let mut wrong = Vec::new();
    for call in recorded["calls"].as_array().unwrap() {
        // Here every agent may read pull requests: the check has its own test.
        if call["caller"] != "agent" {
            continue;
        }
        let asked = json!({ "name": call["tool"], "arguments": call["arguments"] });
        let answer = world.ask(&agent.0, "tools/call", asked).await;
        let (answered, expected) = (said(&answer), told(&said(call)));
        let mut questions = std::mem::take(&mut *guides.asked.lock().unwrap());
        let mut upstream = call["asked"].as_array().cloned().unwrap_or_default();
        // Both start several at once.
        questions.sort_by_key(Value::to_string);
        upstream.sort_by_key(Value::to_string);
        if answered != expected || questions != upstream {
            wrong.push(json!({
                "label": call["label"],
                "talia": [answered, questions],
                "upstream": [expected, upstream],
            }));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
