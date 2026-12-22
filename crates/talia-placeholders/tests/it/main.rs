//! Each placeholder against what upstream's server answered when it had nothing
//! to show (`tests/upstream/record.sh`).

use serde_json::{Value, json};
use talia_app::{App, RpcError, RpcRequest};
use talia_placeholders::PlaceholdersFeature;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

fn app() -> App {
    talia_app::assemble(&[&PlaceholdersFeature]).expect("the features fit")
}

fn recorded() -> Value {
    serde_json::from_str(include_str!("../upstream/expected/answers.json")).expect("JSON")
}

/// What the recording's machine or session put in its answer and an empty
/// answer leaves out.
fn allowed(method: &str, mut theirs: Value) -> Value {
    match method {
        // The recording turns update checks off, to stay offline.
        "server.getSettings" => theirs["enableProviderUpdateChecks"] = json!(true),
        "preview.list" => theirs["serverEpoch"] = json!("00000000-0000-0000-0000-000000000000"),
        // On purpose: true, so that the app does not ask to star upstream.
        "sourceControl.starred" => theirs = json!(true),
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
    let streams = recorded["streams"].as_object().expect("streams");
    assert_eq!(streams.len(), 2);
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

/// The app shows what these say, so they say it in the form it reads.
#[tokio::test]
async fn what_cannot_be_done_is_refused_in_a_sentence() {
    let app = app();
    let request = RpcRequest::local("server.searchAcpRegistry", json!({"query": ""}));
    let Err(RpcError::Fail(error)) = app.rpc.call(request).await else {
        panic!("a typed error");
    };
    serde_json::from_value::<talia_contracts_rpc::AcpRegistryOperationError>(error)
        .expect("upstream's error");

    let request = RpcRequest::local("agentSessions.import", json!({}));
    let Err(RpcError::Die(sentence)) = app.rpc.call(request).await else {
        panic!("a defect");
    };
    assert!(sentence.contains("talia import"), "{sentence}");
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
    {
        assert!(known.iter().any(|name| name == method), "{method}");
        assert!(app.rpc.kind(method).is_some(), "{method} has no answer");
    }
}
