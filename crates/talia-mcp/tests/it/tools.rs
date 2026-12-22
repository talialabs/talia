//! The tools the crate brings, over the rows of `talia-shell`'s fixture, which
//! upstream wrote.

use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_app::{Feature, Registry};
use talia_kernel::{AgentCaller, AgentToolFailure, DelegatedTasks};
use talia_model::NodeId;
use talia_store::rusqlite::params_from_iter;
use talia_store::rusqlite::types::Value as Sql;
use talia_store::{Options, StateDir, Store};
use tempfile::TempDir;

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

async fn filled(directory: &TempDir) -> Store {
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
    assert!(session.missing_tools.is_empty());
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
