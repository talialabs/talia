//! Each placeholder against what upstream's server answered when it had nothing
//! to show (`tests/upstream/record.sh`).

use serde_json::{Value, json};
use talia_app::{App, RpcRequest};
use talia_placeholders::PlaceholdersFeature;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

fn app() -> App {
    talia_app::assemble(&[&PlaceholdersFeature]).expect("the feature fits")
}

fn recorded() -> Value {
    serde_json::from_str(include_str!("../upstream/expected/answers.json")).expect("JSON")
}

/// What the recording's machine or session put in its answer and an empty
/// answer leaves out.
fn allowed(method: &str, mut theirs: Value) -> Value {
    match method {
        // The tools installed on the recording machine.
        "server.discoverSourceControl" => {
            theirs["versionControlSystems"] = json!([]);
            theirs["sourceControlProviders"] = json!([]);
        }
        // Trackers nobody is signed in to.
        "issueTrackers.list" => {
            theirs["trackers"] = json!([]);
        }
        // The recording turns update checks off, to stay offline.
        "server.getSettings" => theirs["enableProviderUpdateChecks"] = json!(true),
        "preview.list" => theirs["serverEpoch"] = json!("00000000-0000-0000-0000-000000000000"),
        "subscribeTerminalMetadata" => {
            theirs[0]["managerId"] = json!("00000000-0000-0000-0000-000000000000");
        }
        "subscribeDiscoveredLocalServers" => {
            theirs[0]["scannedAt"] = json!("1970-01-01T00:00:00.000Z");
        }
        // The recorder's own session; sign-in replaces the whole answer.
        "subscribeAuthAccess" => theirs[0]["payload"]["clientSessions"] = json!([]),
        _ => {}
    }
    theirs
}

#[tokio::test]
async fn calls_answer_as_an_empty_upstream() {
    let app = app();
    for (method, call) in recorded()["calls"].as_object().expect("calls") {
        let ours = app
            .rpc
            .call(RpcRequest::local(method, call["payload"].clone()))
            .await
            .expect("an answer");
        assert_eq!(call["exit"]["_tag"], "Success", "{method}");
        let theirs = allowed(method, call["exit"]["value"].clone());
        assert_eq!(
            talia_json::stringify(&ours),
            talia_json::stringify(&theirs),
            "{method}"
        );
    }
}

struct Sink(mpsc::UnboundedSender<Value>);

#[async_trait::async_trait]
impl talia_app::RpcSink for Sink {
    async fn send(&mut self, items: Vec<Value>) -> Result<(), talia_app::SinkClosed> {
        for item in items {
            self.0.send(item).map_err(|_| talia_app::SinkClosed)?;
        }
        Ok(())
    }
}

#[tokio::test]
async fn streams_start_as_an_empty_upstream_and_stay_open() {
    let app = app();
    let recorded = recorded();
    let mut streams: Vec<(&String, &Value)> = Vec::new();
    streams.extend(recorded["streams"].as_object().expect("streams"));
    for (method, asked) in recorded["agentStreams"].as_object().expect("streams") {
        streams.extend(
            asked
                .as_array()
                .expect("agents")
                .iter()
                .map(|one| (method, one)),
        );
    }
    assert_eq!(streams.len(), 13);
    for (method, stream) in streams {
        let request = RpcRequest::local(method, stream["payload"].clone());
        let stop: CancellationToken = request.cancelled.clone();
        let (sender, mut items) = mpsc::unbounded_channel();
        let rpc = app.rpc.clone();
        let running = tokio::spawn(async move { rpc.stream(request, &mut Sink(sender)).await });

        let theirs = allowed(method, stream["items"].clone());
        let theirs = theirs.as_array().expect("items");
        let mut ours = Vec::new();
        for _ in theirs {
            ours.push(items.recv().await.expect("an item"));
        }
        assert_eq!(&ours, theirs, "{method}");
        assert!(!running.is_finished(), "{method} ended");
        stop.cancel();
        assert!(running.await.expect("joined").is_err(), "{method}");
    }
}

#[tokio::test]
async fn every_answer_names_a_method_of_the_contract() {
    let app = app();
    let known: Vec<String> = talia_contracts::METHODS
        .iter()
        .map(|method| method.method.to_owned())
        .collect();
    for method in recorded()["calls"]
        .as_object()
        .expect("calls")
        .keys()
        .chain(recorded()["streams"].as_object().expect("streams").keys())
        .map(String::as_str)
        .chain(["projects.searchContents"])
    {
        assert!(known.iter().any(|name| name == method), "{method}");
        assert!(app.rpc.kind(method).is_some(), "{method} has no answer");
    }
}
