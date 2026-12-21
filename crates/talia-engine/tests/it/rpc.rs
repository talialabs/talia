use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{ClientSession, Phase, RpcError, RpcRequest};
use talia_kernel::*;
use talia_model::*;

use crate::support::*;

const METHOD: &str = "orchestration.dispatchCommand";

async fn call(server: &Server, payload: Value) -> Result<Value, RpcError> {
    server
        .app
        .rpc
        .call(RpcRequest::local(METHOD, payload))
        .await
}

fn archive_json(id: &str) -> Value {
    json!({ "type": "thread.archive", "commandId": id, "threadId": "t" })
}

/// Remembers the commands it was given.
fn records(seen: &Arc<Mutex<Vec<Command>>>) -> Arc<dyn CommandHandler> {
    let seen = seen.clone();
    handler(move |cx, command| {
        seen.lock().expect("seen").push(command.clone());
        emit(cx, command);
        Box::pin(async { Ok(()) })
    })
}

#[tokio::test]
async fn answers_with_the_sequence_or_upstreams_error() {
    let refuse = handler(|cx, command| {
        let error = cx.reject(command, "Thread t is not active.");
        Box::pin(async { Err(error) })
    });
    let accept = emits(&Log::default());
    let server = Build::default().with(move |app| {
        app.command("thread.archive", refuse.clone());
        app.command("thread.unpin", accept.clone());
    });
    server.start().await;
    let unpin = json!({ "type": "thread.unpin", "commandId": "a", "threadId": "t" });
    assert_eq!(call(&server, unpin).await, Ok(json!({ "sequence": 1 })));
    let refused = call(&server, archive_json("c")).await;
    // The class is upstream's for a command without files.
    let expected = json!({
        "_tag": "OrchestrationV2DispatchCommandError", "commandId": "c",
        "commandType": "thread.archive", "message": "Thread t is not active.",
        "detail": "Thread t is not active.",
        "cause": {
            "name": "OrchestratorDispatchError",
            "message": "Failed to dispatch orchestration command thread.archive (c).",
            "cause": "Thread t is not active.",
        },
    });
    assert_eq!(refused, Err(RpcError::Fail(expected)));
    let broken = call(&server, json!({ "type": "thread.archive" })).await;
    assert!(matches!(broken, Err(RpcError::Die(_))), "{broken:?}");
}

#[tokio::test]
async fn a_client_command_is_the_users() {
    let seen = Arc::default();
    let handler = records(&seen);
    let server = Build::default()
        .threads([thread("t", json!({}))])
        .with(move |app| {
            for kind in [
                "thread.create",
                "message.dispatch",
                "runtime-request.respond",
            ] {
                app.command(kind, handler.clone());
            }
        });
    server.start().await;
    let create = json!({
        "type": "thread.create", "commandId": "a", "threadId": "new", "projectId": "p",
        "title": "T", "modelSelection": { "instanceId": "codex", "model": "m" },
        "runtimeMode": "full-access", "interactionMode": "default", "branch": null,
        "worktreePath": null, "createdBy": "agent", "creationSource": "mobile",
        "delegatedFrom": { "environmentId": "e", "threadId": "z", "title": "x" },
        "initialMessage": { "messageId": "m", "text": "hi", "attachments": [] },
    });
    call(&server, create).await.expect("accepted");
    let message = message_json("b", "t", json!({ "createdBy": "system" }));
    call(&server, message).await.expect("accepted");
    let answer = json!({
        "type": "runtime-request.respond", "commandId": "c", "threadId": "t", "requestId": "q",
    });
    call(&server, answer).await.expect("accepted");
    let seen: Vec<Value> = seen
        .lock()
        .expect("seen")
        .iter()
        .map(|command| match command {
            Command::Client(command) => serde_json::to_value(command).expect("writes"),
            other => panic!("{other:?}"),
        })
        .collect();
    for (command, source) in seen.iter().zip(["mobile", "web", "web"]) {
        assert_eq!(command["createdBy"], "user", "{command}");
        assert_eq!(command["creationSource"], source, "{command}");
    }
    assert!(seen[0]["delegatedFrom"].is_null() && seen[0]["initialMessage"].is_null());
}

#[tokio::test]
async fn commands_wait_for_startup_and_run_in_their_order() {
    let log = Log::default();
    let handler = emits(&log);
    let server = Arc::new(Build::default().with(move |app| {
        app.command("thread.archive", handler.clone());
    }));
    server.start_through(Phase::StartWorkers).await;
    let mut early = Vec::new();
    for id in ["c1", "c2", "c3"] {
        let server = server.clone();
        early.push(tokio::spawn(async move {
            // Different threads, so only the gate keeps the order.
            let command = json!({ "type": "thread.archive", "commandId": id, "threadId": id });
            call(&server, command).await
        }));
        settle().await;
    }
    assert!(log.all().is_empty());
    // The server's own commands do not wait.
    server
        .dispatch(archive("own", "t"))
        .await
        .expect("accepted");
    server.start().await;
    for task in early {
        task.await.expect("runs").expect("accepted");
    }
    assert_eq!(
        log.all(),
        ["decide own", "decide c1", "decide c2", "decide c3"]
    );

    server.shut_down().await;
    let late = call(&server, archive_json("late")).await;
    let Err(RpcError::Fail(late)) = late else {
        panic!("{late:?}");
    };
    assert_eq!(late["message"], "Server runtime is shutting down.");
    assert_eq!(late["cause"]["name"], "ServerRuntimeStartupError");
}

#[tokio::test]
async fn stopping_during_startup_answers_the_waiting_commands() {
    let server = Arc::new(Build::default().with(|_| {}));
    let mut waiting = Vec::new();
    for id in ["c1", "c2"] {
        let server = server.clone();
        waiting.push(tokio::spawn(async move {
            call(&server, archive_json(id)).await
        }));
        settle().await;
    }
    server.shut_down().await;
    for task in waiting {
        let answer = task.await.expect("runs");
        assert!(matches!(answer, Err(RpcError::Fail(_))), "{answer:?}");
    }
}

fn with_file(attachment_id: &str) -> Value {
    let file = json!({
        "type": "file", "id": attachment_id, "name": "a.txt", "mimeType": "text/plain",
        "sizeBytes": 1,
    });
    message_json("c", "t", json!({ "attachments": [file] }))
}

const UUID: &str = "11111111-2222-3333-4444-555555555555";

#[tokio::test]
async fn an_uploaded_file_needs_the_intake() {
    let handler = emits(&Log::default());
    let server = Build::default()
        .threads([thread("t", json!({}))])
        .with(move |app| {
            app.command("message.dispatch", handler.clone());
        });
    server.start().await;
    let pending = with_file(&format!("pending-{UUID}-txt"));
    let refused = call(&server, pending).await;
    let Err(RpcError::Fail(refused)) = refused else {
        panic!("{refused:?}");
    };
    assert_eq!(
        refused["message"],
        "Uploaded files are not available on this server yet"
    );
    // Nothing was recorded, and a file of a thread is no upload.
    let stored = with_file(&format!("pending-review-{UUID}"));
    call(&server, stored).await.expect("accepted");
}

struct Intake(Log);

#[async_trait]
impl CommandIntake for Intake {
    async fn dispatch(
        &self,
        command: ClientCommand,
        _session: &ClientSession,
    ) -> Result<Dispatched, DispatchError> {
        let command = Command::from(command);
        self.0.add(format!("intake {}", command.command_id()));
        Ok(Dispatched {
            sequence: 7,
            events: Vec::new(),
            replayed: false,
        })
    }
}

#[tokio::test]
async fn the_intake_gets_every_client_command() {
    let log = Log::default();
    let intake = Arc::new(Intake(log.clone()));
    let server = Build::default().with(move |app| {
        app.provides::<dyn CommandIntake>(intake.clone());
    });
    server.start().await;
    let answer = call(&server, with_file(&format!("pending-{UUID}"))).await;
    assert_eq!(answer, Ok(json!({ "sequence": 7 })));
    assert_eq!(log.all(), ["intake c"]);
}
