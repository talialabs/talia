//! Each placeholder against what upstream's server answered when it had nothing
//! to show (`tests/upstream/record.sh`).

use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::{App, Feature, Registry, RpcError, RpcRequest};
use talia_contracts::ServerSettings;
use talia_kernel::SettingsReader;
use talia_placeholders::PlaceholdersFeature;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// The settings the recording's second account was made with.
struct SecondAccount(Arc<ServerSettings>);

impl SettingsReader for SecondAccount {
    fn current(&self) -> Arc<ServerSettings> {
        Arc::clone(&self.0)
    }
}

impl Feature for SecondAccount {
    fn name(&self) -> &'static str {
        "settings"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<dyn SettingsReader>(Arc::new(SecondAccount(Arc::clone(&self.0))));
    }
}

fn app() -> App {
    let settings = serde_json::from_value(json!({
        "providerInstances": {"claude_work": {"driver": "claudeAgent", "displayName": "Work"}},
    }));
    let settings = SecondAccount(Arc::new(settings.expect("settings")));
    talia_app::assemble(&[&settings, &PlaceholdersFeature]).expect("the features fit")
}

fn recorded() -> Value {
    serde_json::from_str(include_str!("../upstream/expected/answers.json")).expect("JSON")
}

/// What the recording's machine or session put in its answer and an empty
/// answer leaves out.
fn allowed(method: &str, mut theirs: Value) -> Value {
    match method {
        // Trackers nobody is signed in to.
        "issueTrackers.list" => {
            theirs["trackers"] = json!([]);
        }
        // The recording turns update checks off, to stay offline.
        "server.getSettings" => theirs["enableProviderUpdateChecks"] = json!(true),
        "preview.list" => theirs["serverEpoch"] = json!("00000000-0000-0000-0000-000000000000"),
        "subscribeDiscoveredLocalServers" => {
            theirs[0]["scannedAt"] = json!("1970-01-01T00:00:00.000Z");
        }
        // On purpose: true, so that the app does not ask to star upstream.
        "sourceControl.starred" => theirs = json!(true),
        // The recorder's own session; sign-in replaces the whole answer.
        "subscribeAuthAccess" => theirs[0]["payload"]["clientSessions"] = json!([]),
        // talia cannot sign in yet, so it names no way to.
        "provider.auth.subscribe" => theirs[0]["methods"] = json!([]),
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
    assert_eq!(streams.len(), 12);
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

/// An instance nothing is known about still gets an answer: the app would wait
/// for one for ever.
#[tokio::test]
async fn an_instance_the_settings_do_not_name_is_idle() {
    let app = app();
    for method in ["provider.install.subscribe", "provider.auth.subscribe"] {
        let request = RpcRequest::local(method, json!({ "instanceId": "somebody_else" }));
        request.cancelled.cancel();
        let mut items = Vec::new();
        let ended = app.rpc.stream(request, &mut items).await;
        assert!(ended.is_err(), "{method}");
        assert_eq!(items.len(), 1, "{method}");
        assert_eq!(items[0]["phase"], "idle", "{method}");
    }
}

/// The app shows what these say, so they say it in the form it reads.
#[tokio::test]
async fn what_cannot_be_done_is_refused_in_a_sentence() {
    let app = app();
    let request = RpcRequest::local("projectClone.start", json!({}));
    let Err(RpcError::Fail(error)) = app.rpc.call(request).await else {
        panic!("a typed error");
    };
    let decoded: talia_contracts_rpc::OrchestrationDispatchCommandError =
        serde_json::from_value(error.clone()).expect("upstream's error");
    assert_eq!(error["_tag"], "OrchestrationDispatchCommandError");
    let message = serde_json::to_value(decoded).expect("JSON");
    assert!(
        message["message"]
            .as_str()
            .is_some_and(|text| text.contains("with git"))
    );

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
