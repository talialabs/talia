//! The tools the crate brings, over the rows of `talia-shell`'s fixture, which
//! upstream wrote.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse as _, Response};
use serde_json::{Map, Value, json};
use talia_app::{ClientSession, Feature, Registry, RpcError};
use talia_auth::{Connection, SessionCheck, TicketUse};
use talia_kernel::{
    AgentCaller, AgentToolFailure, CloneProgress, CloneSource, DelegatedTasks, RepositoryCloner,
};
use talia_model::NodeId;
use talia_store::rusqlite::params_from_iter;
use talia_store::rusqlite::types::Value as Sql;
use talia_store::{Options, StateDir, Store};
use tempfile::TempDir;
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

use crate::support::World;

fn sql(value: &Value) -> Sql {
    match value {
        Value::Null => Sql::Null,
        Value::Bool(flag) => Sql::Integer(i64::from(*flag)),
        Value::Number(number) => Sql::Integer(number.as_i64().expect("a whole number")),
        Value::String(text) => Sql::Text(text.clone()),
        other => Sql::Text(other.to_string()),
    }
}

pub(crate) async fn filled(directory: &TempDir) -> Store {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../talia-shell/tests/fixtures/shell.json");
    let text = std::fs::read_to_string(path).expect("the file is part of the tests");
    let fixture: Value = serde_json::from_str(&text).unwrap();
    let store = Store::open(Options::new(StateDir::new(directory.path())));
    let store = store.await.unwrap();
    let write = store.write(move |tx| {
        for table in fixture["tables"].as_array().unwrap() {
            let name = table["table"].as_str().unwrap();
            let columns: Vec<&str> = table["columns"]
                .as_array()
                .unwrap()
                .iter()
                .map(|column| column.as_str().unwrap())
                .collect();
            tx.execute(&format!("DELETE FROM {name}"), [])?;
            let marks = vec!["?"; columns.len()].join(", ");
            let insert = format!(
                "INSERT INTO {name} ({}) VALUES ({marks})",
                columns.join(", ")
            );
            for row in table["rows"].as_array().unwrap() {
                let row = row.as_array().unwrap().iter().map(sql);
                tx.execute(&insert, params_from_iter(row))?;
            }
        }
        Ok::<_, talia_store::Error>(())
    });
    write.await.unwrap();
    store
}

/// Writes down what it is asked and answers with the same.
#[derive(Default)]
struct Tasks(Mutex<Vec<Value>>);

impl Tasks {
    fn note(&self, what: &str, caller: &AgentCaller, asked: &Value) {
        self.0.lock().unwrap().push(json!({
            "what": what, "thread": caller.thread_id, "instance": caller.instance_id,
            "environment": caller.environment_id, "orchestrates": caller.may_orchestrate,
            "asked": asked,
        }));
    }
}

#[async_trait]
impl DelegatedTasks for Tasks {
    async fn delegate(
        &self,
        caller: &AgentCaller,
        arguments: Map<String, Value>,
    ) -> Result<Value, AgentToolFailure> {
        self.note("delegate", caller, &Value::Object(arguments));
        Ok(json!({ "status": "running", "childThreadId": "t-child", "taskId": "task-1" }))
    }
    async fn status(
        &self,
        caller: &AgentCaller,
        task_id: &NodeId,
    ) -> Result<Value, AgentToolFailure> {
        self.note("status", caller, &json!(task_id));
        Err(AgentToolFailure {
            code: "task_not_found",
            message: format!("Task {task_id} was not found."),
        })
    }
    async fn cancel(
        &self,
        caller: &AgentCaller,
        arguments: Map<String, Value>,
    ) -> Result<Value, AgentToolFailure> {
        self.note("cancel", caller, &Value::Object(arguments));
        Ok(json!({ "taskId": "task-1" }))
    }
}

struct Around {
    store: Arc<Store>,
    tasks: Option<Arc<Tasks>>,
}

impl Feature for Around {
    fn name(&self) -> &'static str {
        "around"
    }
    fn register(&self, app: &mut Registry) {
        app.provides::<Store>(Arc::clone(&self.store));
        if let Some(tasks) = &self.tasks {
            app.provides::<dyn DelegatedTasks>(tasks.clone());
        }
    }
}

/// Writes down what it is asked to clone.
#[derive(Default)]
struct Cloner(Mutex<Vec<Value>>);

#[async_trait]
impl RepositoryCloner for Cloner {
    fn resolve_destination(&self, typed: &str) -> PathBuf {
        typed.into()
    }

    async fn prepare(&self, input: &Value) -> Result<CloneSource, Value> {
        Err(input.clone())
    }

    async fn clone_to(
        &self,
        _: &CloneSource,
        _: &Path,
        _: UnboundedSender<CloneProgress>,
        _: CancellationToken,
    ) -> Result<(), String> {
        Err("only clone_repository is scripted".to_owned())
    }

    async fn clone_repository(&self, input: &Value) -> Result<Value, Value> {
        self.0.lock().unwrap().push(input.clone());
        if input["repository"] == "owner/none" {
            return Err(json!({ "detail": "There is no such repository." }));
        }
        Ok(json!({
            "cwd": input["destinationPath"], "remoteUrl": "git@host:owner/shop.git",
            "repository": null,
        }))
    }
}

/// The projects' routes ask for one; no request reaches them here.
struct NoSessions;

#[async_trait]
impl SessionCheck for NoSessions {
    async fn authenticate(&self, _: &Parts) -> Result<ClientSession, Response> {
        unreachable!("no HTTP request is made")
    }
    async fn authenticate_for(
        &self,
        parts: &Parts,
        scope: talia_contracts::AuthEnvironmentScope,
    ) -> Result<ClientSession, Response> {
        let session = self.authenticate(parts).await?;
        if session.has_scope(scope.as_str()) {
            Ok(session)
        } else {
            Err(StatusCode::FORBIDDEN.into_response())
        }
    }

    async fn authenticate_upgrade(
        &self,
        _: &Parts,
        _: TicketUse,
    ) -> Result<ClientSession, Response> {
        unreachable!("no socket is opened")
    }
    fn authorize(&self, _: &ClientSession, _: &str, _: &Value) -> Result<(), RpcError> {
        Ok(())
    }
    async fn connected(&self, _: &ClientSession) -> Connection {
        unreachable!("no socket is opened")
    }
}

/// The same rows with the server's projects over them.
struct WithProjects(Around, Arc<Cloner>);

impl Feature for WithProjects {
    fn name(&self) -> &'static str {
        "around-with-projects"
    }
    fn register(&self, app: &mut Registry) {
        self.0.register(app);
        talia_projects::ProjectsFeature.register(app);
        app.provides::<dyn RepositoryCloner>(self.1.clone());
        app.provides::<dyn SessionCheck>(Arc::new(NoSessions));
    }
}

pub(crate) struct Server {
    pub world: World,
    tasks: Option<Arc<Tasks>>,
    pub directory: TempDir,
}

impl Server {
    pub async fn new(tasks: bool) -> Self {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("environment-id"), "here\n").unwrap();
        let around = Around {
            store: Arc::new(filled(&directory).await),
            tasks: tasks.then(Arc::default),
        };
        Self {
            world: World::with_tools(directory.path(), &around),
            tasks: around.tasks,
            directory,
        }
    }

    /// [`Self::new`] without tasks, with another feature of the server.
    pub async fn beside(more: &dyn Feature) -> Self {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("environment-id"), "here\n").unwrap();
        let around = Around {
            store: Arc::new(filled(&directory).await),
            tasks: None,
        };
        Self {
            world: World::with_more(directory.path(), &around, more),
            tasks: None,
            directory,
        }
    }

    async fn with_projects() -> (Self, Arc<Cloner>) {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("environment-id"), "here\n").unwrap();
        let around = Around {
            store: Arc::new(filled(&directory).await),
            tasks: None,
        };
        // The fixture's threads are of a project that it has no row for.
        let row = around.store.write(|tx| {
            tx.execute(
                "INSERT INTO projection_projects (project_id, title, workspace_root,
                    scripts_json, tracked_folders_json, created_at, updated_at)
                 VALUES ('project:one', 'One', '/one', '[]', '[]',
                    '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z')",
                [],
            )
            .map(drop)
            .map_err(talia_store::Error::from)
        });
        row.await.unwrap();
        let cloner = Arc::new(Cloner::default());
        let around = WithProjects(around, cloner.clone());
        let server = Self {
            world: World::with_tools(directory.path(), &around),
            tasks: None,
            directory,
        };
        (server, cloner)
    }

    /// The JSON the agent reads, and whether the tool failed.
    async fn call(&self, thread: &str, tool: &str, arguments: Value) -> (Value, bool) {
        let (session, _lease) = self.world.sign_in(thread).await;
        let params = json!({ "name": tool, "arguments": arguments });
        let answer = self.world.ask(&session, "tools/call", params).await;
        let result = &answer["result"];
        let text = result["content"][0]["text"].as_str().expect("text");
        let failed = result["isError"] == true;
        (serde_json::from_str(text).unwrap(), failed)
    }

    async fn listed(&self) -> Vec<String> {
        let (session, _lease) = self.world.sign_in("t-running").await;
        let answer = self.world.ask(&session, "tools/list", json!({})).await;
        let tools = answer["result"]["tools"].as_array().expect("tools");
        tools
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .collect()
    }
}

/// An agent that reports only a summary is given what its tool answered
/// (`tests/it/recovery.rs` of talia-antigravity), and no other thread is.
#[tokio::test]
async fn what_a_tool_answered_is_kept_for_the_adapter_of_its_thread() {
    let server = Server::new(false).await;
    let kept = |thread: &str, input: &Value| {
        let thread = thread.parse().unwrap();
        let input = input.as_object().unwrap();
        let sessions = &server.world.sessions;
        sessions.take_tool_result(&thread, "send_to_user", input, None)
    };
    let message = json!({ "message": "Look" });
    let (session, _lease) = server.world.sign_in("t-running").await;
    let params = json!({ "name": "send_to_user", "arguments": message });
    server.world.ask(&session, "tools/call", params).await;
    assert_eq!(kept("t-settled", &message), None);
    assert_eq!(
        kept("t-running", &message),
        Some(json!({ "sentMessage": "Look" }))
    );
    // A call that fails is kept as failed, one of the tool and one before it.
    let params = json!({ "name": "send_to_user", "arguments": {} });
    server.world.ask(&session, "tools/call", params).await;
    assert_eq!(
        kept("t-running", &json!({})),
        Some(json!({ "isError": true }))
    );
    let (settled, _other) = server.world.sign_in("t-settled").await;
    let params = json!({ "name": "send_to_user", "arguments": message });
    server.world.ask(&settled, "tools/call", params).await;
    assert_eq!(
        kept("t-settled", &message),
        Some(json!({ "isError": true }))
    );
}

#[tokio::test]
async fn a_message_for_the_user_is_only_from_an_agent_that_works() {
    let server = Server::new(false).await;
    let message = json!({ "message": "Look" });
    let (sent, failed) = server
        .call("t-running", "send_to_user", message.clone())
        .await;
    assert!(!failed);
    assert_eq!(
        sent,
        json!({ "sentMessage": "Look", "message": "Shown to the user. Don't repeat it." })
    );
    for (thread, code) in [
        ("t-settled", "parent_not_active"),
        ("t-nobody", "thread_not_found"),
    ] {
        let (refused, failed) = server.call(thread, "send_to_user", message.clone()).await;
        assert!(failed);
        assert_eq!(refused["code"], code, "{thread}");
    }
}

#[tokio::test]
async fn the_session_says_which_tools_are_not_offered() {
    for tasks in [false, true] {
        let server = Server::new(tasks).await;
        let (session, _lease) = server.world.sign_in("t-running").await;
        let missing = &session.missing_tools;
        assert!(missing.contains("request_secret"));
        assert!(!missing.contains("send_to_user"));
        assert!(!missing.contains("tool_search"));
        assert_eq!(missing.contains("delegate_task"), !tasks);
    }
    let world = World::new();
    let (session, _lease) = world.sign_in("thread-claude").await;
    // Everything but what a flag turns on.
    let missing: Vec<&str> = session.missing_tools.iter().copied().collect();
    assert_eq!(
        missing,
        ["t3_widget_delete", "t3_widget_list", "t3_widget_set"]
    );
}

#[tokio::test]
async fn the_task_tools_need_the_service_behind_them() {
    let without = Server::new(false).await.listed().await;
    assert!(without.contains(&"send_to_user".to_owned()));
    let with = Server::new(true).await.listed().await;
    for tool in ["delegate_task", "task_status", "task_cancel"] {
        assert!(!without.contains(&tool.to_owned()), "{tool}");
        assert!(with.contains(&tool.to_owned()), "{tool}");
    }
}

#[tokio::test]
async fn the_task_tools_hand_the_call_on() {
    let server = Server::new(true).await;
    let task = json!({ "task": "Do it" });
    let (started, failed) = server.call("t-running", "delegate_task", task).await;
    assert!(!failed, "{started}");
    // In the order of the tool's output schema.
    let keys: Vec<&String> = started.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["taskId", "childThreadId", "status"]);

    let named = json!({ "taskId": " task-1 " });
    let (missing, failed) = server.call("t-running", "task_status", named.clone()).await;
    assert!(failed);
    assert_eq!(
        missing,
        json!({
            "_tag": "OrchestratorMcpFailure", "code": "task_not_found",
            "message": "Task task-1 was not found.",
        })
    );
    server.call("t-settled", "task_cancel", named).await;

    let asked = server.tasks.as_ref().unwrap().0.lock().unwrap().clone();
    let by = |what: &str, asked: Value| {
        json!({ "what": what, "thread": "t-running", "instance": "codex",
            "environment": "here", "orchestrates": true, "asked": asked })
    };
    assert_eq!(
        asked,
        [
            by("delegate", json!({ "task": "Do it" })),
            by("status", json!("task-1")),
        ]
    );
}

#[tokio::test]
async fn an_agent_reads_adds_changes_and_removes_projects() {
    let (server, cloner) = Server::with_projects().await;
    let call = |tool: &'static str, arguments: Value| server.call("t-running", tool, arguments);
    let (read, failed) = call("t3_project_read", json!({ "projectId": "project:one" })).await;
    assert!(!failed, "{read}");
    assert_eq!(read["id"], "project:one");

    let folder = server.directory.path().join("made");
    let folder = folder.to_str().unwrap();
    let made =
        json!({ "title": "Made", "workspaceRoot": folder, "createWorkspaceRootIfMissing": true });
    let (made, failed) = call("t3_project_create", made).await;
    assert!(!failed, "{made}");
    assert_eq!(made["title"], "Made");
    assert!(Path::new(folder).is_dir());
    let (again, failed) = call(
        "t3_project_create",
        json!({ "title": "Twice", "workspaceRoot": folder }),
    )
    .await;
    assert!(failed);
    assert_eq!(
        again["message"],
        "The workspace is already registered to a project."
    );

    let id = made["id"].clone();
    let renamed = json!({ "projectId": id, "title": "Renamed", "autoPull": true });
    let (renamed, failed) = call("t3_project_update", renamed).await;
    assert!(!failed, "{renamed}");
    assert_eq!(renamed["title"], "Renamed");

    let (gone, failed) = call("t3_project_delete", json!({ "projectId": id })).await;
    assert!(!failed, "{gone}");
    let (missing, failed) = call("t3_project_read", json!({ "projectId": id })).await;
    assert!(failed);
    assert_eq!(missing["message"], "The project was not found.");
    let (full, failed) = call("t3_project_delete", json!({ "projectId": "project:one" })).await;
    assert!(failed);
    assert_eq!(
        full["message"],
        "The project is not empty; force=true is required to delete it."
    );

    let clone =
        json!({ "repository": "owner/shop", "provider": "github", "destinationPath": "/to" });
    let (cloned, failed) = call("t3_project_clone", clone.clone()).await;
    assert!(!failed, "{cloned}");
    assert_eq!(cloned["cwd"], "/to");
    assert_eq!(cloner.0.lock().unwrap().as_slice(), [clone]);
    let none = json!({ "repository": "owner/none", "destinationPath": "/to" });
    let (refused, failed) = call("t3_project_clone", none).await;
    assert!(failed);
    assert_eq!(refused["message"], "There is no such repository.");

    // An agent that asks before it acts changes no project.
    let (refused, failed) = server
        .call(
            "t-approval",
            "t3_project_update",
            json!({ "projectId": "project:one" }),
        )
        .await;
    assert!(failed);
    assert_eq!(refused["code"], "capability_denied", "{refused}");
}
