//! The diagnostics page's calls, against upstream's server with no resource
//! monitor (`tests/upstream/record.sh`).

use std::process::{Command, Stdio};

use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_app::{App, RpcError, RpcRequest};
use talia_contracts_rpc as contract;

use crate::app;

const READ_AT: &str = "2026-01-02T03:04:05.000Z";
const NO_MONITOR: &str = "The native process monitor is not built into this server yet.";

fn recorded(method: &str) -> Value {
    let all: Value = serde_json::from_str(include_str!("../upstream/expected/diagnostics.json"))
        .expect("JSON");
    all.get(method).cloned().expect(method)
}

fn keys(value: &Value) -> Vec<&str> {
    let object = value.as_object().expect("an object");
    object.keys().map(String::as_str).collect()
}

async fn answer(app: &App, method: &str, payload: Value) -> Value {
    let request = RpcRequest::local(method, payload);
    app.rpc.call(request).await.expect("an answer")
}

/// The first item of a stream, which then stays open.
async fn first(app: &App, method: &str) -> Value {
    let request = RpcRequest::local(method, json!({}));
    let stop = request.cancelled.clone();
    let (sender, mut items) = tokio::sync::mpsc::unbounded_channel();
    let rpc = app.rpc.clone();
    let running = tokio::spawn(async move { rpc.stream(request, &mut Sink(sender)).await });
    let item = items.recv().await.expect("an item");
    assert!(!running.is_finished(), "{method} ended");
    stop.cancel();
    assert!(running.await.expect("joined").is_err(), "{method}");
    item
}

struct Sink(tokio::sync::mpsc::UnboundedSender<Value>);

#[async_trait::async_trait]
impl talia_app::RpcSink for Sink {
    async fn send(&mut self, items: Vec<Value>) -> Result<(), talia_app::SinkClosed> {
        for item in items {
            self.0.send(item).map_err(|_| talia_app::SinkClosed)?;
        }
        Ok(())
    }
}

fn fits<T: DeserializeOwned>(value: &Value) {
    if let Err(error) = serde_json::from_value::<T>(value.clone()) {
        panic!("{error}: {value}");
    }
}

/// Upstream's recording with talia's time and reasons in it.
fn snapshot(mut theirs: Value) -> Value {
    theirs["readAt"] = json!(READ_AT);
    theirs["power"]["updatedAt"] = json!(READ_AT);
    theirs["attribution"]["readAt"] = json!(READ_AT);
    theirs["health"]["native"]["lastError"]["value"] = json!(NO_MONITOR);
    theirs["health"]["restartCount"] = json!(0);
    theirs
}

fn same(ours: &Value, theirs: &Value) {
    assert_eq!(talia_json::stringify(ours), talia_json::stringify(theirs));
}

#[tokio::test]
async fn telemetry_is_upstreams_with_no_monitor() {
    let folder = tempfile::tempdir().expect("a folder");
    let app = app(folder.path(), json!({}), &[]).await;

    let ours = first(&app, "subscribeResourceTelemetry").await;
    fits::<contract::ResourceTelemetrySnapshot>(&ours);
    same(&ours, &snapshot(recorded("subscribeResourceTelemetry")));

    let ours = answer(&app, "server.retryResourceTelemetry", json!({})).await;
    fits::<contract::ResourceTelemetryRetryResult>(&ours);
    let mut theirs = recorded("server.retryResourceTelemetry");
    theirs["accepted"] = json!(false);
    theirs["snapshot"] = snapshot(theirs["snapshot"].take());
    same(&ours, &theirs);

    let window = json!({"windowMs": 900_000, "bucketMs": 30_000});
    let method = "server.getResourceTelemetryHistory";
    let ours = answer(&app, method, window.clone()).await;
    fits::<contract::ResourceTelemetryHistory>(&ours);
    let mut theirs = recorded(method);
    theirs["readAt"] = json!(READ_AT);
    theirs["buckets"] = json!([]);
    theirs["health"]["native"]["lastError"]["value"] = json!(NO_MONITOR);
    theirs["health"]["restartCount"] = json!(0);
    same(&ours, &theirs);

    let method = "server.getProcessResourceHistory";
    let ours = answer(&app, method, window).await;
    fits::<contract::ServerProcessResourceHistoryResult>(&ours);
    let mut theirs = recorded(method);
    theirs["readAt"] = json!(READ_AT);
    theirs["buckets"] = json!([]);
    theirs["error"]["value"]["message"] = ours["error"]["value"]["message"].clone();
    same(&ours, &theirs);
}

#[tokio::test]
async fn the_answers_upstream_gives_from_its_machine_have_its_form() {
    let folder = tempfile::tempdir().expect("a folder");
    let app = app(folder.path(), json!({}), &[]).await;

    let method = "server.getTraceDiagnostics";
    let ours = answer(&app, method, json!({})).await;
    fits::<contract::ServerTraceDiagnosticsResult>(&ours);
    assert_eq!(keys(&ours), keys(&recorded(method)));
    assert_eq!(ours["error"]["value"]["kind"], "trace-file-not-found");

    let method = "server.getHostResources";
    let ours = answer(&app, method, json!({})).await;
    fits::<contract::HostResourcesSnapshot>(&ours);
    assert_eq!(keys(&ours), keys(&recorded(method)));
    assert_eq!(keys(&ours["disks"][0]), keys(&recorded(method)["disks"][0]));
    assert!(ours["totalMemoryBytes"].as_u64() > ours["availableMemoryBytes"].as_u64());

    let method = "server.getDatabaseStorage";
    let ours = first(&app, method).await;
    fits::<contract::DatabaseStorageStatus>(&ours);
    assert_eq!(keys(&ours), keys(&recorded(method)));
    assert!(ours["databaseBytes"].as_u64() > Some(0));
    assert_eq!(ours["incrementalVacuumEnabled"], true);

    let request = RpcRequest::local("server.reclaimDatabaseSpace", json!({}));
    match app.rpc.call(request).await {
        Err(RpcError::Fail(error)) => fits::<contract::DatabaseReclaimError>(&error),
        other => panic!("{other:?}"),
    }

    let method = "server.signalProcess";
    let payload = json!({"pid": 1, "startTimeMs": 0, "signal": "SIGINT"});
    let ours = answer(&app, method, payload).await;
    fits::<contract::ServerSignalProcessResult>(&ours);
    assert_eq!(keys(&ours), keys(&recorded(method)));
    assert_eq!(ours["signaled"], false);
}

#[tokio::test]
async fn the_processes_below_the_server_are_listed() {
    let folder = tempfile::tempdir().expect("a folder");
    let app = app(folder.path(), json!({}), &[]).await;
    // Waits for a line that never comes; its child is below it in the tree.
    let mut child = Command::new("sh")
        .args(["-c", "sleep 30 & echo; wait"])
        .stdout(Stdio::piped())
        .spawn()
        .expect("a shell");
    let mut line = [0; 1];
    let output = child.stdout.as_mut().expect("piped");
    std::io::Read::read_exact(output, &mut line).expect("a line");

    let method = "server.getProcessDiagnostics";
    let ours = answer(&app, method, json!({})).await;
    fits::<contract::ServerProcessDiagnosticsResult>(&ours);
    assert_eq!(keys(&ours), keys(&recorded(method)));
    assert_eq!(ours["serverPid"], std::process::id());
    assert_eq!(ours["error"], json!({"_tag": "None"}));
    let processes = ours["processes"].as_array().expect("processes");
    let shell = processes
        .iter()
        .position(|one| one["pid"] == child.id())
        .expect("the shell");
    let sleep = &processes[shell + 1];
    assert_eq!(sleep["ppid"], child.id());
    assert_eq!(processes[shell]["childPids"], json!([sleep["pid"]]));
    assert_eq!(processes[shell]["depth"], 0);
    assert_eq!(sleep["depth"], 1);

    let kill = Command::new("kill").arg(sleep["pid"].to_string()).status();
    assert!(kill.expect("kill").success());
    child.wait().expect("the shell ends with its child");
}
