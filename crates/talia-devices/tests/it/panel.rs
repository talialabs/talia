//! Every call of `scenarios.json` answers, publishes and runs what upstream's
//! does.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{App, RpcError, RpcRequest, RpcSink, SinkClosed, assemble};
use talia_devices::{DeviceFeature, Os};
use tokio::sync::mpsc;

use crate::fakes::{Around, Hub, Machine, Settings, settings_of};

const SCENARIOS: &str = include_str!("../upstream/scenarios.json");
const EXPECTED: &str = include_str!("../expected/panel.json");

struct Forward(mpsc::UnboundedSender<Value>);

#[async_trait]
impl RpcSink for Forward {
    async fn send(&mut self, items: Vec<Value>) -> Result<(), SinkClosed> {
        for item in items {
            self.0.send(item).map_err(|_| SinkClosed)?;
        }
        Ok(())
    }
}

/// Takes the first item and ends the stream.
struct First(Option<Value>);

#[async_trait]
impl RpcSink for First {
    async fn send(&mut self, items: Vec<Value>) -> Result<(), SinkClosed> {
        self.0 = items.into_iter().next();
        Err(SinkClosed)
    }
}

async fn state_now(app: &App) -> Value {
    let mut first = First(None);
    let request = RpcRequest::local("subscribeDeviceState", json!({}));
    let _ = app.rpc.stream(request, &mut first).await;
    first.0.unwrap_or_default()
}

/// Times are the only thing that differs between two runs.
fn timeless(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, entry) in map.iter_mut() {
                if key == "openedAt" || key == "readAt" {
                    *entry = json!("<time>");
                } else {
                    timeless(entry);
                }
            }
        }
        Value::Array(entries) => entries.iter_mut().for_each(timeless),
        _ => {}
    }
}

fn text(mut value: Value) -> String {
    timeless(&mut value);
    value.to_string()
}

async fn replay(name: &str) -> anyhow::Result<()> {
    let scenarios: Value = serde_json::from_str(SCENARIOS)?;
    let expected: Value = serde_json::from_str(EXPECTED)?;
    let scenario = &scenarios[name];
    let machine = Machine::new(scenario)?;
    let hub = Hub::start(&scenario["hub"]).await?;
    let port = hub.port;
    let around = Around {
        options: machine.options(),
        settings: Settings::new(&settings_of(scenario)),
    };
    let devices = DeviceFeature {
        environment: machine.environment.clone(),
        os: if scenario["os"] == "darwin" {
            Os::Darwin
        } else {
            Os::Linux
        },
        ports: Arc::new(move || Ok(port)),
        working_directory: machine.dir.path().to_owned(),
        expo_url: String::new(),
    };
    let app = Arc::new(
        assemble(&[&around, &devices]).map_err(|problems| anyhow::anyhow!("{problems:?}"))?,
    );

    let (sender, mut published) = mpsc::unbounded_channel();
    let watcher = tokio::spawn({
        let app = app.clone();
        async move {
            let request = RpcRequest::local("subscribeDeviceState", json!({}));
            let _ = app.rpc.stream(request, &mut Forward(sender)).await;
        }
    });
    let mut seen = published.recv().await.unwrap_or_default();

    let calls = expected[name].as_array().cloned().unwrap_or_default();
    assert_eq!(
        calls.len(),
        scenario["calls"].as_array().map_or(0, Vec::len),
        "record {name} again"
    );
    for (index, call) in calls.iter().enumerate() {
        let method = call["method"].as_str().unwrap_or_default();
        let at = format!("{name} call {index}: {method} {}", call["input"]);
        let result = if method == "state" {
            Ok(state_now(&app).await)
        } else {
            let request = RpcRequest::local(method, call["input"].clone());
            app.rpc.call(request).await
        };
        let got = match result {
            Ok(value) => json!({ "ok": value }),
            Err(RpcError::Fail(error)) => json!({ "error": error }),
            Err(error) => json!({ "die": error.to_string() }),
        };
        let want: Value = ["ok", "error", "die"]
            .iter()
            .filter_map(|key| {
                call.get(*key)
                    .map(|value| ((*key).to_owned(), value.clone()))
            })
            .collect::<serde_json::Map<_, _>>()
            .into();
        assert_eq!(text(got), text(want), "{at}");

        // The watcher has everything once it has the state of now.
        let now = state_now(&app).await["revision"].clone();
        let mut states = Vec::new();
        while seen["revision"] != now {
            seen = published
                .recv()
                .await
                .ok_or_else(|| anyhow::anyhow!("the stream ended"))?;
            states.push(seen.clone());
        }
        assert_eq!(
            text(Value::Array(states)),
            text(call["published"].clone()),
            "{at}: published states"
        );
        assert_eq!(
            json!(machine.take_commands()),
            call["commands"],
            "{at}: programs run"
        );
        assert_eq!(
            json!(hub.take_requests()),
            call["requests"],
            "{at}: hub requests"
        );
    }
    for hook in &app.stop {
        (hook.1)()
            .await
            .map_err(|error| anyhow::anyhow!("{error}"))?;
    }
    watcher.abort();
    Ok(())
}

#[tokio::test]
async fn a_server_without_device_tools() -> anyhow::Result<()> {
    replay("bare").await
}

#[tokio::test]
async fn android_on_linux() -> anyhow::Result<()> {
    replay("android").await
}

#[tokio::test]
async fn ios_on_a_mac() -> anyhow::Result<()> {
    replay("ios").await
}
