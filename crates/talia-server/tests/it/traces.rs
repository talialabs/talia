//! The web app's spans from end to end: the upload, the trace file and a
//! made-up traces collector, and what a made-up metrics collector is sent of the
//! server by the time it has stopped.

#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

use crate::client::Client;
use crate::server::{Home, PATIENCE, SECRET, Server, command};
use crate::sign_in::http_with;

/// What a collector on this machine gets: path, headers and body.
struct Got {
    path: String,
    head: String,
    body: String,
}

/// A collector that takes everything; its address and what arrives.
async fn collector() -> (String, mpsc::UnboundedReceiver<Got>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let (got, requests) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let got = got.clone();
            tokio::spawn(async move {
                let mut stream = BufReader::new(stream);
                let mut head = String::new();
                while !head.ends_with("\r\n\r\n") {
                    if stream.read_line(&mut head).await.unwrap() == 0 {
                        return;
                    }
                }
                let path = head.split(' ').nth(1).unwrap().to_owned();
                let length = head
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length: "))
                    .map_or(0, |length| length.parse().unwrap());
                let mut body = vec![0; length];
                stream.read_exact(&mut body).await.unwrap();
                let body = String::from_utf8_lossy(&body).into_owned();
                let _ = got.send(Got { path, head, body });
                let answer = "HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
                let _ = stream.write_all(answer.as_bytes()).await;
            });
        }
    });
    (origin, requests)
}

#[tokio::test]
async fn an_upload_reaches_the_trace_file_and_the_collector() {
    let (at, mut requests) = collector().await;
    let home = Home::new();
    let mut command = command(&home);
    command
        .env("T3CODE_OTLP_TRACES_URL", format!("{at}/v1/traces"))
        .env("T3CODE_OTLP_METRICS_URL", format!("{at}/v1/metrics"))
        .env("T3CODE_OTLP_HEADERS", "authorization=Bearer%20made-up")
        // Nothing but the upload is sent before the server stops.
        .env("T3CODE_OTLP_EXPORT_INTERVAL_MS", "86400000");
    let server = Server::spawn(command).await;
    let mut client = Client::connect(&server).await;
    client
        .call::<talia_contracts_rpc::ServerProbeRpc>(json!({}))
        .await;

    let batch = json!({"resourceSpans": [{"scopeSpans": [{"spans": [{
        "traceId": "0af7651916cd43dd8448eb211c80319c",
        "spanId": "b7ad6b7169203331",
        "name": "web.probe",
        "kind": 3,
        "startTimeUnixNano": "1700000000000000000",
        "endTimeUnixNano": "1700000000002000000",
        "attributes": [{"key": "shown", "value": {"stringValue": "Bearer abcdefgh12345678"}}],
    }]}]}]});
    let signed = format!("Authorization: Bearer {SECRET}\r\n");
    let line = "POST /api/observability/v1/traces";
    let answer = http_with(&server, line, &signed, Some(&batch)).await;
    assert_eq!(answer.status, 204, "{}", server.log.text());

    // The collector gets it as it was sent, with the configured headers.
    let passed = tokio::time::timeout(PATIENCE, requests.recv()).await;
    let passed = passed.expect("the batch is passed on").unwrap();
    assert_eq!(passed.path, "/v1/traces");
    assert!(passed.head.contains("authorization: Bearer made-up"));
    assert_eq!(passed.body, talia_json::stringify(&batch));

    // The trace file has upstream's record of it, without the secret.
    let file = home.state_dir().join("logs/server.trace.ndjson");
    let file = std::fs::read_to_string(file).unwrap();
    let record = file
        .lines()
        .map(|line| talia_json::parse(line).unwrap())
        .find(|record| record["type"] == "otlp-span")
        .expect("a record of the span");
    assert_eq!(record["name"], "web.probe");
    assert_eq!(record["kind"], "client");
    assert_eq!(record["durationMs"], 2);
    assert!(!record.to_string().contains("abcdefgh12345678"), "{record}");

    // What the server counted goes out as it stops.
    server.stop().await;
    let mut sent = Vec::new();
    while let Ok(request) = requests.try_recv() {
        if request.path == "/v1/metrics" {
            sent.push(talia_json::parse(&request.body).unwrap());
        }
    }
    let names: Vec<&str> = sent
        .iter()
        .flat_map(|body: &Value| {
            body["resourceMetrics"][0]["scopeMetrics"][0]["metrics"].as_array()
        })
        .flatten()
        .filter_map(|metric| metric["name"].as_str())
        .collect();
    assert!(names.contains(&"t3_rpc_requests_total"), "{names:?}");
}
