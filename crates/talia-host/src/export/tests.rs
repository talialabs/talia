use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use talia_prims::{Clock, ManualClock};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::environment::{self, Endpoint, Protocol, Saved, Signal, Source};
use super::send::{self, Exporter};
use super::{otlp, proto};

fn read(file: &str) -> Value {
    serde_json::from_str(file).unwrap()
}

fn made() -> (Value, Value) {
    (
        read(include_str!("../../tests/upstream/export.json")),
        read(include_str!("../../tests/upstream/expected/export.json")),
    )
}

#[test]
fn every_environment_exports_where_upstream_does() {
    let (made, expected) = made();
    for case in made["environments"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let env: BTreeMap<&str, &str> = case["env"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str().unwrap()))
            .collect();
        let saved = |signal: &str| case["saved"][signal].as_str().unwrap_or_default();
        let resolved = environment::resolve(
            &|name| env.get(name).map(|value| (*value).to_owned()),
            &Saved {
                traces: saved("otlpTracesUrl"),
                metrics: saved("otlpMetricsUrl"),
                logs: saved("otlpLogsUrl"),
            },
        );
        let signals: serde_json::Map<String, Value> = Signal::ALL
            .iter()
            .zip(&resolved.endpoints)
            .map(|(signal, endpoint)| {
                let value = endpoint.as_ref().map_or(Value::Null, |endpoint| {
                    let headers: serde_json::Map<String, Value> = endpoint
                        .headers
                        .iter()
                        .map(|(name, value)| (name.clone(), json!(value)))
                        .collect();
                    json!({
                        "url": endpoint.url,
                        "protocol": match endpoint.protocol {
                            Protocol::Json => "http/json",
                            Protocol::Protobuf => "http/protobuf",
                        },
                        "headers": headers,
                        "exportIntervalMs": endpoint.interval_ms,
                        "source": endpoint.source.name(),
                        "variable": endpoint.variable,
                    })
                });
                (signal.name().to_owned(), value)
            })
            .collect();
        let got = json!({
            "signals": signals,
            "warnings": resolved.warnings,
            "attributes": resolved.attributes,
        });
        // The one warning that names the program.
        let wanted = expected["environments"][name]
            .to_string()
            .replace("which T3 Code does", "which talia does");
        assert_eq!(got, read(&wanted), "{name}");
    }
}

#[test]
fn protobuf_is_written_as_upstream_writes_it() {
    let (made, expected) = made();
    for (name, data) in made["protobuf"].as_object().unwrap() {
        let hex = proto::encode(data)
            .iter()
            .fold(String::new(), |mut hex, byte| {
                let _ = write!(hex, "{byte:02x}");
                hex
            });
        assert_eq!(hex, expected["protobuf"][name].as_str().unwrap(), "{name}");
    }
}

#[test]
fn a_record_of_the_trace_file_becomes_a_span() {
    let record = json!({
        "type": "effect-span", "name": "ws.rpc.x", "kind": "internal",
        "traceId": "0af7651916cd43dd8448eb211c80319c", "spanId": "b7ad6b7169203331",
        "startTimeUnixNano": "1", "endTimeUnixNano": "2",
        "attributes": {"rpc.method": "x"},
        "events": [{"name": "careful", "timeUnixNano": "1", "attributes": {"effect.logLevel": "WARN"}}],
        "exit": {"_tag": "Failure", "cause": "SomeError: it broke\nand more"},
    });
    let span = otlp::span(&record);
    assert_eq!(span["status"], json!({"code": 2, "message": "it broke"}));
    assert_eq!(span["kind"], 1);
    assert_eq!(
        span["attributes"],
        json!([{"key": "rpc.method", "value": {"stringValue": "x"}}])
    );
    assert_eq!(span["events"][0]["name"], "careful");
    assert_eq!(span["events"][1]["name"], "exception");
    assert_eq!(
        span["events"][1]["attributes"][0]["value"]["stringValue"],
        "SomeError"
    );
    let interrupted = otlp::span(&json!({"exit": {"_tag": "Interrupted"}}));
    assert_eq!(interrupted["status"], json!({"code": 0}));
}

/// A request as the collector got it.
struct Got {
    head: String,
    body: String,
}

/// A collector on this machine that answers each request with the next status
/// it is given.
async fn collector() -> (
    String,
    mpsc::UnboundedReceiver<Got>,
    mpsc::UnboundedSender<u16>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1/traces?key=k", listener.local_addr().unwrap());
    let (got, requests) = mpsc::unbounded_channel();
    let (statuses, mut answers) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut read = Vec::new();
            let (head, length) = loop {
                let mut some = [0; 1024];
                let n = stream.read(&mut some).await.unwrap();
                assert!(n > 0, "the request ended early");
                read.extend_from_slice(&some[..n]);
                let text = String::from_utf8_lossy(&read);
                if let Some((head, _)) = text.split_once("\r\n\r\n") {
                    let length: usize = head
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length: "))
                        .unwrap()
                        .parse()
                        .unwrap();
                    if read.len() >= head.len() + 4 + length {
                        break (head.to_owned(), length);
                    }
                }
            };
            let body = read[head.len() + 4..][..length].to_vec();
            let _ = got.send(Got {
                head,
                body: String::from_utf8(body).unwrap(),
            });
            let status = answers.recv().await.unwrap();
            let answer =
                format!("HTTP/1.1 {status} X\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
            stream.write_all(answer.as_bytes()).await.unwrap();
        }
    });
    (url, requests, statuses)
}

/// A clock that tells each sleep it is asked for, so that the test moves time
/// only for the one it means, never past a request that is under way.
struct Told {
    clock: ManualClock,
    sleeps: mpsc::UnboundedSender<Duration>,
}

impl Clock for Told {
    fn now_millis(&self) -> i64 {
        self.clock.now_millis()
    }

    fn monotonic(&self) -> Duration {
        self.clock.monotonic()
    }

    fn sleep(&self, duration: Duration) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        let sleep = self.clock.sleep(duration);
        let _ = self.sleeps.send(duration);
        sleep
    }
}

/// Waits for a sleep of a second and lets it pass.
async fn second(clock: &ManualClock, sleeps: &mut mpsc::UnboundedReceiver<Duration>) {
    while sleeps.recv().await.unwrap() != Duration::from_secs(1) {}
    clock.advance(Duration::from_secs(1)).await;
}

#[tokio::test]
async fn batches_are_sent_retried_and_given_up_after_a_while() {
    let (url, mut requests, statuses) = collector().await;
    let clock = ManualClock::default();
    let (told, mut sleeps) = mpsc::unbounded_channel();
    let endpoint = Endpoint {
        url,
        protocol: Protocol::Json,
        headers: vec![("authorization".to_owned(), "Bearer t".to_owned())],
        interval_ms: 1000,
        source: Source::Environment,
        variable: None,
    };
    let exporter = Exporter::new(
        "traces",
        &endpoint,
        "1",
        send::client().unwrap(),
        Arc::new(Told {
            clock: clock.clone(),
            sleeps: told,
        }),
        Box::new(|items| json!({"items": items})),
    )
    .unwrap();
    tokio::spawn(Arc::clone(&exporter).run(CancellationToken::new()));

    exporter.push(json!(1));
    exporter.push(json!(2));
    second(&clock, &mut sleeps).await;
    let first = requests.recv().await.unwrap();
    assert_eq!(first.body, r#"{"items":[1,2]}"#);
    assert!(
        first.head.starts_with("POST /v1/traces?key=k HTTP/1.1"),
        "{}",
        first.head
    );
    for line in [
        "authorization: Bearer t",
        "content-type: application/json",
        "user-agent: OTel-OTLP-Exporter-talia/1",
    ] {
        assert!(first.head.contains(line), "{line}: {}", first.head);
    }

    // A passing failure is tried three more times; then the batch is lost.
    statuses.send(503).unwrap();
    for _ in 0..3 {
        second(&clock, &mut sleeps).await;
        let again = requests.recv().await.unwrap();
        assert_eq!(again.body, first.body);
        statuses.send(503).unwrap();
    }
    // What comes during the pause is dropped.
    while exporter.paused().is_none() {
        tokio::task::yield_now().await;
    }
    exporter.push(json!(3));
    clock.advance(Duration::from_secs(61)).await;
    exporter.push(json!(4));
    second(&clock, &mut sleeps).await;
    let after = requests.recv().await.unwrap();
    assert_eq!(after.body, r#"{"items":[4]}"#);
    // A refusal is not tried again.
    statuses.send(400).unwrap();
    while exporter.paused().is_none() {
        tokio::task::yield_now().await;
    }
    assert!(requests.try_recv().is_err());
}

#[test]
fn an_address_with_a_user_name_is_not_sent_to() {
    let endpoint = Endpoint {
        url: "http://user:secret@collector.test/v1/traces".to_owned(),
        protocol: Protocol::Json,
        headers: Vec::new(),
        interval_ms: 1000,
        source: Source::Environment,
        variable: None,
    };
    let exporter = Exporter::new(
        "traces",
        &endpoint,
        "1",
        send::client().unwrap(),
        Arc::new(ManualClock::default()),
        Box::new(|_| Value::Null),
    );
    assert!(exporter.is_none());
}
