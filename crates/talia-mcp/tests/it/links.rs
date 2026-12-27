//! The tools that link pull requests, over the threads upstream was recorded
//! on (`tests/upstream/TaliaMcpLinks.test.ts`), with the real log and engine.

use std::collections::HashMap;
use std::fs;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::stream::BoxStream;
use serde_json::{Value, json};
use talia_app::{Feature, Need, Registry};
use talia_contracts::OrchestrationProjectShell;
use talia_fold::Fold;
use talia_kernel::{Cause, EventSink, OrchestrationRegistry as _, Write};
use talia_log::LogFeature;
use talia_model::Event;
use talia_pull_requests::PullRequestCommands;
use talia_reads::ReadsFeature;
use talia_shell::{ProjectChange, ProjectShells};
use talia_store::{Options, StateDir, Store};
use tempfile::TempDir;

use crate::support::{World, fixture, told};

pub(crate) struct Projects(pub Vec<OrchestrationProjectShell>);

#[async_trait]
impl ProjectShells for Projects {
    async fn list(&self) -> Result<Vec<OrchestrationProjectShell>, Cause> {
        Ok(self.0.clone())
    }

    fn changes(&self, _after: i64) -> BoxStream<'static, Result<ProjectChange, Cause>> {
        Box::pin(futures_util::stream::empty())
    }
}

struct Stack {
    store: Arc<Store>,
    projects: Arc<Projects>,
    sink: Mutex<Option<Need<dyn EventSink>>>,
}

impl Feature for Stack {
    fn name(&self) -> &'static str {
        "stack"
    }
    fn register(&self, app: &mut Registry) {
        app.provides::<Store>(Arc::clone(&self.store));
        app.provides::<dyn ProjectShells>(self.projects.clone());
        LogFeature.register(app);
        ReadsFeature.register(app);
        Fold.register(app);
        talia_engine::EngineFeature.register(app);
        // The link commands, which are the pull request crate's.
        let commands = Arc::new(PullRequestCommands::new(app.wants(), app.wants()));
        for kind in ["thread.pull-request.link", "thread.pull-request.unlink"] {
            app.command(kind, commands.clone());
        }
        *self.sink.lock().unwrap() = Some(app.needs());
    }
}

/// What the agent reads, and how a failure is filed.
pub(crate) fn said(answer: &Value) -> Value {
    if !answer["error"].is_null() {
        return answer["error"].clone();
    }
    let text = answer["result"]["content"][0]["text"].as_str();
    let text = text.map(|text| serde_json::from_str(text).unwrap_or_else(|_| json!(text)));
    json!({
        "isError": answer["result"]["isError"],
        "text": text,
        "failure": answer["result"]["_meta"]["website.effect/toolError"],
    })
}

/// The recorded threads, on these projects.
async fn seeded(recorded: &Value, projects: impl Iterator<Item = Value>) -> (TempDir, World) {
    let directory = tempfile::tempdir().unwrap();
    let environment = recorded["environmentId"].as_str().unwrap();
    fs::write(directory.path().join("environment-id"), environment).unwrap();
    let store = Store::open(Options::new(StateDir::new(directory.path())));
    let projects = projects.map(|it| serde_json::from_value(it).expect("a project"));
    let stack = Stack {
        store: Arc::new(store.await.unwrap()),
        projects: Arc::new(Projects(projects.collect())),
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
    (directory, world)
}

#[tokio::test]
async fn pull_requests_are_linked_and_listed_as_upstream_does() {
    let recorded = fixture("wire/link-tools.json");
    let projects = recorded["projects"].as_object().unwrap().values();
    let (_directory, world) = seeded(&recorded, projects.cloned()).await;

    let mut signed_in = HashMap::new();
    let mut wrong = Vec::new();
    for call in recorded["calls"].as_array().unwrap() {
        let caller = call["caller"].as_str().unwrap();
        let thread = recorded["callers"][caller]["thread"].as_str().unwrap();
        if !signed_in.contains_key(thread) {
            signed_in.insert(thread.to_owned(), world.sign_in(thread).await);
        }
        let (session, _lease) = &signed_in[thread];
        // Links are listed by when they were made.
        world.clock.advance(Duration::from_secs(1)).await;
        let params = json!({ "name": call["tool"], "arguments": call["arguments"] });
        let answer = world.ask(session, "tools/call", params).await;
        let (seen, expected) = (said(&answer), told(&said(call)));
        if seen != expected {
            let label = format!("{} {}", call["tool"], call["label"]);
            wrong.push(format!(
                "{label}:\n  talia    {seen}\n  upstream {expected}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The forges whose pull request addresses are written from their parts.
#[tokio::test]
async fn a_number_alone_names_the_pull_request_its_full_address_does() {
    let recorded = fixture("wire/link-tools.json");
    let remotes = fixture("pull_request_urls.json");
    for (remote, address) in [
        (
            "git@ssh.dev.azure.com:v3/Acme/Shop/api",
            "https://acme.visualstudio.com/Shop/_git/api/pullrequest/4",
        ),
        (
            "https://source.tanstack.com/@Acme/Web",
            "https://source.tanstack.com/@Acme/Web/pull/4",
        ),
        ("git@git.cafe:acme/web", "https://git.cafe/Acme/Web/pull/4"),
    ] {
        let case = remotes.as_array().unwrap().iter();
        let identity = case
            .map(|case| &case["repositoryIdentity"])
            .find(|identity| identity["locator"]["remoteUrl"] == remote)
            .expect("a recorded remote");
        let mut project = recorded["projects"]["project:one"].clone();
        project["repositoryIdentity"] = identity.clone();
        let (_directory, world) = seeded(&recorded, [project].into_iter()).await;
        let (session, _lease) = world.sign_in("t-full").await;
        let link = async |arguments: Value| {
            let params = json!({ "name": "link_pull_request", "arguments": arguments });
            said(&world.ask(&session, "tools/call", params).await)["text"].clone()
        };

        let numbered = link(json!({ "number": 4 })).await;
        assert_eq!(numbered["alreadyLinked"], false, "{remote}: {numbered}");
        let addressed = link(json!({ "url": address })).await;
        assert_eq!(addressed["alreadyLinked"], true, "{remote}: {addressed}");
    }
}
