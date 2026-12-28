//! The scheduled task tools against what upstream asked its service and
//! answered (`tests/upstream/TaliaMcpSchedules.test.ts`): the same threads and
//! git repositories here, and a service that must be asked the same.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use futures_util::stream::BoxStream;
use serde_json::{Value, json};
use talia_app::{Feature, Need, Registry};
use talia_contracts::OrchestrationProjectShell;
use talia_fold::Fold;
use talia_kernel::{Cause, EventSink, ScheduledTaskRan, ScheduledTaskTools, Write};
use talia_log::LogFeature;
use talia_model::{Event, ThreadId};
use talia_reads::ReadsFeature;
use talia_shell::{ProjectChange, ProjectShells};
use talia_store::{Options, StateDir, Store};

use crate::support::{World, fixture};

struct Projects(Vec<(String, PathBuf)>);

#[async_trait]
impl ProjectShells for Projects {
    async fn list(&self) -> Result<Vec<OrchestrationProjectShell>, Cause> {
        let at = "2026-01-01T00:00:00.000Z";
        let project = |(id, folder): &(String, PathBuf)| {
            serde_json::from_value(json!({
                "id": id, "title": id, "workspaceRoot": folder, "repositoryIdentity": null,
                "defaultModelSelection": null, "scripts": [], "createdAt": at, "updatedAt": at,
            }))
            .expect("a project")
        };
        Ok(self.0.iter().map(project).collect())
    }

    fn changes(&self, _after: i64) -> BoxStream<'static, Result<ProjectChange, Cause>> {
        Box::pin(futures_util::stream::empty())
    }
}

/// The service: asked what upstream's was, it answers what that one did.
#[derive(Default)]
struct Service {
    stored: Vec<Value>,
    /// What this call may still ask, and what it asked otherwise.
    expected: Mutex<VecDeque<Value>>,
    wrong: Mutex<Vec<String>>,
    /// The asking credential, where upstream's ids name `namespace-talia`.
    namespace: Mutex<String>,
}

impl Service {
    fn theirs(&self, value: &Value) -> Value {
        let ours = self.namespace.lock().unwrap().clone();
        let text = talia_json::stringify(value).replace(&ours, "namespace-talia");
        serde_json::from_str(&text).unwrap()
    }

    fn ours(&self, value: &Value) -> Value {
        let ours = self.namespace.lock().unwrap().clone();
        let text = talia_json::stringify(value).replace("namespace-talia", &ours);
        serde_json::from_str(&text).unwrap()
    }

    fn asked(&self, method: &str, input: Value) -> Result<Value, String> {
        let expected = self.expected.lock().unwrap().pop_front();
        let input = self.theirs(&input);
        let Some(expected) = expected.filter(|it| it["method"] == method && it["input"] == input)
        else {
            let asked = format!("asked {method} {input}");
            self.wrong.lock().unwrap().push(asked);
            return Err("not expected".to_owned());
        };
        match expected["error"].as_str() {
            Some(error) => Err(error.to_owned()),
            None => Ok(self.ours(&expected["answer"])),
        }
    }
}

#[async_trait]
impl ScheduledTaskTools for Service {
    async fn list_tasks(&self) -> Result<Vec<Value>, String> {
        self.asked("list", Value::Null)?;
        Ok(self.stored.iter().map(|task| self.ours(task)).collect())
    }

    async fn save_task(&self, input: Value) -> Result<Value, String> {
        self.asked("upsert", input)
    }

    async fn delete_task(&self, task_id: &str) -> Result<(), String> {
        self.asked("delete", task_id.into()).map(|_| ())
    }

    async fn run_task_now(&self, task_id: &str) -> Result<ScheduledTaskRan, String> {
        let ran = self.asked("runNow", task_id.into())?;
        let thread = ran["threadId"].as_str();
        Ok(ScheduledTaskRan {
            task: ran["task"].clone(),
            thread_id: thread.map(|id| ThreadId::try_from(id.to_owned()).unwrap()),
            dispatch_failed: false,
        })
    }
}

struct Stack {
    store: Arc<Store>,
    projects: Arc<Projects>,
    service: Arc<Service>,
    sink: Mutex<Option<Need<dyn EventSink>>>,
}

impl Feature for Stack {
    fn name(&self) -> &'static str {
        "stack"
    }
    fn register(&self, app: &mut Registry) {
        app.provides::<Store>(Arc::clone(&self.store));
        app.provides::<dyn ProjectShells>(self.projects.clone());
        app.provides::<dyn ScheduledTaskTools>(self.service.clone());
        LogFeature.register(app);
        ReadsFeature.register(app);
        Fold.register(app);
        talia_engine::EngineFeature.register(app);
        *self.sink.lock().unwrap() = Some(app.needs());
    }
}

/// The folder of each project, made by the recorder's own git commands.
fn repositories(root: &Path, recorded: &Value) -> Vec<(String, PathBuf)> {
    let repositories = recorded.as_object().unwrap().iter();
    let made = repositories.map(|(project, commands)| {
        let folder = root.join(project.replace(':', "-"));
        fs::create_dir(&folder).unwrap();
        for command in commands.as_array().unwrap() {
            let args = command.as_array().unwrap().iter();
            let done = Command::new("git")
                .args(args.map(|arg| arg.as_str().unwrap()))
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_SYSTEM", "/dev/null")
                .current_dir(&folder)
                .status()
                .unwrap();
            assert!(done.success(), "git {command} failed");
        }
        (project.clone(), folder)
    });
    made.collect()
}

/// What the agent reads.
fn said(answer: &Value) -> Value {
    if !answer["error"].is_null() {
        return answer["error"].clone();
    }
    let text = answer["result"]["content"][0]["text"].as_str();
    let text = text.map(|text| serde_json::from_str(text).unwrap_or_else(|_| json!(text)));
    json!({ "isError": answer["result"]["isError"], "text": text })
}

/// The recorded threads and repositories, and a service that has `stored`.
async fn recorded_world(
    recorded: &Value,
    stored: Vec<Value>,
) -> (tempfile::TempDir, World, Arc<Service>) {
    let directory = tempfile::tempdir().unwrap();
    let environment = recorded["environmentId"].as_str().unwrap();
    fs::write(directory.path().join("environment-id"), environment).unwrap();
    let store = Store::open(Options::new(StateDir::new(directory.path())));
    let service = Arc::new(Service {
        stored,
        ..Service::default()
    });
    let folders = repositories(directory.path(), &recorded["repositories"]);
    let stack = Stack {
        store: Arc::new(store.await.unwrap()),
        projects: Arc::new(Projects(folders)),
        service: Arc::clone(&service),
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
    (directory, world, service)
}

#[tokio::test]
async fn an_agent_cannot_move_the_folder_that_a_gate_script_runs_in() {
    let recorded = fixture("wire/schedule-tools.json");
    let mut stored = recorded["stored"].as_array().unwrap().clone();
    for task in &mut stored {
        task["gateScript"] = json!("./check.sh");
    }
    let (_directory, world, service) = recorded_world(&recorded, stored).await;
    let (session, _lease) = world.sign_in("t-full").await;
    *service.namespace.lock().unwrap() = session.credential_id.clone();
    let update = async |arguments: Value| {
        *service.expected.lock().unwrap() =
            VecDeque::from([json!({"method": "list", "input": null, "answer": null})]);
        let params = json!({ "name": "schedule_task", "arguments": arguments });
        let answer = world.ask(&session, "tools/call", params).await;
        let asked: Vec<String> = service.wrong.lock().unwrap().drain(..).collect();
        (said(&answer).to_string(), asked)
    };
    for arguments in [
        json!({"scheduledTaskId": "task:bound", "bindToCurrentThread": false}),
        json!({"scheduledTaskId": "task:new-thread", "bindToCurrentThread": true}),
        // Bound by its first run.
        json!({"scheduledTaskId": "task:new-thread", "freshSession": true}),
    ] {
        let (answer, asked) = update(arguments).await;
        assert!(answer.contains("has a gate script"), "{answer}");
        assert!(asked.is_empty(), "{asked:?}");
    }
    // What leaves the folder where it is still goes to the service.
    let arguments = json!({"scheduledTaskId": "task:bound", "prompt": "Look again."});
    let (_, asked) = update(arguments).await;
    assert!(
        asked.iter().any(|one| one.starts_with("asked upsert")),
        "{asked:?}"
    );
    // A second `create` with the first one's key saves over its task.
    let arguments = json!({
        "prompt": "Look.",
        "schedule": {"type": "interval", "everyMs": 3_600_000},
        "clientRequestId": "raised",
        "bindToCurrentThread": true,
    });
    let (answer, asked) = update(arguments).await;
    assert!(answer.contains("has a gate script"), "{answer}");
    assert!(asked.is_empty(), "{asked:?}");
}

#[tokio::test]
async fn schedules_are_asked_and_answered_as_upstream_does() {
    let recorded = fixture("wire/schedule-tools.json");
    let stored = recorded["stored"].as_array().unwrap().clone();
    let (_directory, world, service) = recorded_world(&recorded, stored).await;

    let mut signed_in = HashMap::new();
    let mut wrong = Vec::new();
    for call in recorded["calls"].as_array().unwrap() {
        let caller = call["caller"].as_str().unwrap();
        // Every talia credential may control threads, so none is without.
        if caller == "bare" {
            continue;
        }
        let thread = recorded["callers"][caller]["thread"].as_str().unwrap();
        if !signed_in.contains_key(thread) {
            signed_in.insert(thread.to_owned(), world.sign_in(thread).await);
        }
        let (session, _lease) = &signed_in[thread];
        *service.namespace.lock().unwrap() = session.credential_id.clone();
        *service.expected.lock().unwrap() =
            call["port"].as_array().unwrap().iter().cloned().collect();
        let params = json!({ "name": call["tool"], "arguments": call["arguments"] });
        let answer = world.ask(session, "tools/call", params).await;
        let seen = service.theirs(&said(&answer));
        let label = format!("{} {}", call["tool"], call["label"]);
        if seen != said(call) {
            let expected = said(call);
            wrong.push(format!(
                "{label}:\n  talia    {seen}\n  upstream {expected}"
            ));
        }
        let asked: Vec<String> = service.wrong.lock().unwrap().drain(..).collect();
        let left: Vec<Value> = service.expected.lock().unwrap().drain(..).collect();
        if !asked.is_empty() || !left.is_empty() {
            let expected = &call["port"];
            wrong.push(format!(
                "{label}: the service\n  talia    {asked:?}, left {}\n  upstream {expected}",
                left.len()
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
