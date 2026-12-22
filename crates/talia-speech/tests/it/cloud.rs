//! Speech through the providers against a fake one: each request a provider
//! gets and each answer of the server is what upstream's was.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::Response;
use base64::Engine as _;
use serde_json::{Map, Value, json};
use talia_kernel::Env;
use talia_prims::clock::ManualClock;
use talia_speech::SpeechFeature;
use tokio::io::AsyncReadExt as _;
use tokio::sync::Semaphore;

use crate::server::Server;

const EXPECTED: &str = include_str!("../upstream/expected.json");

/// What a provider got, and what the step says it answers.
#[derive(Default)]
struct State {
    sent: Vec<Value>,
    fake: Value,
}

/// The public lists `record.mjs` answers with.
fn listed(path: &str) -> Option<Value> {
    if path.ends_with("models?output_modalities=transcription&zdr=true") {
        return Some(json!({ "body": { "data": [
            { "id": "openai/whisper-large-v3-turbo", "name": "OpenAI: Whisper Large V3 Turbo" },
            { "id": "openai/gpt-4o-mini-transcribe", "name": "   " },
            { "id": "openrouter/auto", "name": "A router, not a model" },
            { "id": "google/chirp-3" },
        ] } }));
    }
    path.ends_with("models?output_modalities=speech").then(|| {
        json!({ "body": { "data": [
            { "id": "qwen/qwen-audio-3.0-tts-flash", "name": "Qwen TTS Flash",
              "supported_voices": ["Cherry", "Ethan"] },
            { "id": "openai/gpt-4o-mini-tts", "supported_voices": null },
        ] } })
    })
}

/// The fields of a `multipart/form-data` body, as `record.mjs` lists them.
fn form(body: &[u8], boundary: &str) -> Vec<Value> {
    let find = |from: &[u8], what: &[u8]| from.windows(what.len()).position(|at| at == what);
    let mark = format!("--{boundary}").into_bytes();
    let mut rest = body;
    let mut parts = Vec::new();
    while let Some(start) = find(rest, &mark) {
        rest = &rest[start + mark.len()..];
        let Some(head_end) = find(rest, b"\r\n\r\n") else {
            break;
        };
        let head = String::from_utf8_lossy(&rest[..head_end]).into_owned();
        let content = &rest[head_end + 4..];
        let end = find(content, &mark).map_or(content.len(), |end| end - 2);
        let content = &content[..end];
        let quoted = |name: &str| {
            let after = head.split_once(&format!(" {name}=\""))?.1;
            Some(after.split_once('"')?.0.to_owned())
        };
        let name = quoted("name").unwrap_or_default();
        parts.push(match quoted("filename") {
            Some(filename) => {
                let kind = head
                    .split_once("Content-Type: ")
                    .map_or("", |(_, kind)| kind);
                let data = base64::engine::general_purpose::STANDARD.encode(content);
                json!([name, { "filename": filename, "type": kind, "base64": data }])
            }
            None => json!([name, String::from_utf8_lossy(content)]),
        });
    }
    parts
}

fn received(method: &Method, path: &str, headers: &HeaderMap, body: &[u8]) -> Value {
    let header = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
    let mut got = Map::new();
    got.insert("method".to_owned(), method.as_str().into());
    got.insert("url".to_owned(), path.into());
    for name in ["authorization", "xi-api-key"] {
        if let Some(value) = header(name) {
            got.insert(name.to_owned(), value.into());
        }
    }
    let kind = header("content-type").unwrap_or_default();
    if let Some(boundary) = kind.strip_prefix("multipart/form-data; boundary=") {
        got.insert("form".to_owned(), form(body, boundary).into());
    } else if !body.is_empty() {
        let parsed = serde_json::from_slice(body).unwrap_or(Value::Null);
        got.insert("json".to_owned(), parsed);
    }
    Value::Object(got)
}

/// The fake providers, and where they listen.
async fn providers() -> anyhow::Result<(String, Arc<Mutex<State>>)> {
    let state = Arc::new(Mutex::new(State::default()));
    let shared = Arc::clone(&state);
    let answer = move |method: Method, uri: Uri, headers: HeaderMap, body: Bytes| {
        let state = Arc::clone(&shared);
        async move {
            let path = uri.path_and_query().map_or("", |path| path.as_str());
            let fake = {
                let mut state = state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                state.sent.push(received(&method, path, &headers, &body));
                state.fake.get(path).cloned().or_else(|| listed(path))
            };
            let Some(fake) = fake else {
                let mut missing = Response::new(Body::empty());
                *missing.status_mut() = StatusCode::NOT_FOUND;
                return missing;
            };
            let body = match (&fake["base64"], &fake["body"]) {
                (Value::String(data), _) => base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .unwrap_or_default(),
                (_, Value::String(text)) => text.clone().into_bytes(),
                (_, body) => body.to_string().into_bytes(),
            };
            let mut response = Response::builder()
                .status(u16::try_from(fake["status"].as_u64().unwrap_or(200)).unwrap_or(500))
                .header(
                    header::CONTENT_TYPE,
                    fake["type"].as_str().unwrap_or("application/json"),
                );
            if let Some(location) = fake["headers"]["location"].as_str() {
                response = response.header(header::LOCATION, location);
            }
            response.body(Body::from(body)).unwrap_or_default()
        }
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let origin = format!("http://{}", listener.local_addr()?);
    let router = Router::new().fallback(answer);
    tokio::spawn(async move { axum::serve(listener, router).await });
    Ok((origin, state))
}

/// Recorded on linux-x64, whose engine for reading aloud has this size.
fn here(answer: &mut Value) {
    if answer["wordTimingModel"].is_object()
        && let Some(local) = crate::replay::word_timing_size(&answer["wordTimingModel"]["size"])
    {
        answer["wordTimingModel"]["size"] = local.into();
    }
}

/// Reading aloud itself, which `synthesis` has.
fn reads_aloud(path: &str) -> bool {
    ["/stream", "/synthesis/audio", "/synthesis/timings"]
        .iter()
        .any(|part| path.contains(part))
}

#[tokio::test]
async fn sends_and_answers_the_providers_as_upstream_does() -> anyhow::Result<()> {
    let (origin, state) = providers().await?;
    let server = Server::with_providers(Some(origin))?;
    let expected: Value = serde_json::from_str(EXPECTED)?;
    let steps = expected["cloud"].as_array().map_or(&[][..], Vec::as_slice);
    // Upstream's server had read its public lists before these steps.
    for path in [
        "/api/voice/cloud/openrouter/models",
        "/api/voice/synthesis/openrouter/models",
    ] {
        assert_eq!(server.call("GET", path, Some("full"), None).await?.0, 200);
    }
    let mut compared = 0;
    for step in steps {
        let name = step["name"].as_str().unwrap_or_default();
        let path = step["path"].as_str().unwrap_or_default();
        if reads_aloud(path) {
            continue;
        }
        {
            let mut state = state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.sent.clear();
            state.fake = step["fake"].clone();
        }
        let kind = step["type"].as_str().unwrap_or("application/json");
        let body = match (step["body"].as_str(), step["base64"].as_str()) {
            (Some(text), _) => Some((kind, text.as_bytes().to_vec())),
            (None, Some(bytes)) => {
                let bytes = base64::engine::general_purpose::STANDARD.decode(bytes)?;
                Some((kind, bytes))
            }
            (None, None) => None,
        };
        let method = step["method"].as_str().unwrap_or_default();
        let (status, _, body) = server.call(method, path, Some("full"), body).await?;
        compared += 1;
        let text = String::from_utf8(body)?;
        assert_eq!(
            u64::from(status),
            step["answer"]["status"],
            "{name}: {text}"
        );
        let mut wanted = step["answer"]["body"].clone();
        here(&mut wanted);
        if let Value::String(wanted) = &wanted {
            assert_eq!(&text, wanted, "{name}");
        } else {
            let mut actual: Value = serde_json::from_str(&text)?;
            if let Some(trace) = actual.get_mut("traceId") {
                *trace = "<trace>".into();
            }
            assert_eq!(actual.to_string(), wanted.to_string(), "{name}");
        }
        let state = state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let sent = Value::from(state.sent.clone());
        assert_eq!(sent.to_string(), step["sent"].to_string(), "{name}");
    }
    assert_eq!(compared, 37);
    Ok(())
}

/// Upstream asks a list's address once however many ask while it is read
/// (`Effect.cachedWithTTL`).
#[tokio::test]
async fn one_read_of_a_list_answers_all_who_ask_while_it_runs() -> anyhow::Result<()> {
    let asked = Arc::new(AtomicUsize::new(0));
    let held = Arc::new(Semaphore::new(0));
    let (counted, gate) = (Arc::clone(&asked), Arc::clone(&held));
    let router = Router::new().fallback(move || {
        let (counted, gate) = (Arc::clone(&counted), Arc::clone(&gate));
        async move {
            counted.fetch_add(1, Ordering::SeqCst);
            let _open = gate.acquire().await;
            r#"{"data":[{"id":"openai/whisper-large-v3-turbo"}]}"#
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let origin = format!("http://{}", listener.local_addr()?);
    tokio::spawn(async move { axum::serve(listener, router).await });
    let server = Server::with_providers(Some(origin))?;
    let path = "/api/voice/cloud/openrouter/models";
    let list = || server.call("GET", path, Some("full"), None);
    let open = async {
        while asked.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
        held.add_permits(8);
    };
    let (first, second, ()) = tokio::join!(list(), list(), open);
    assert_eq!((first?.0, second?.0), (200, 200));
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    Ok(())
}

/// A provider that takes a connection and never answers its TLS handshake.
#[tokio::test]
async fn gives_up_connecting_after_ten_seconds() -> anyhow::Result<()> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let origin = format!("https://{}", listener.local_addr()?);
    let clock = ManualClock::at(0);
    let env = Env {
        clock: Arc::new(clock.clone()),
        ..talia_kernel::testing::env()
    };
    let server = Server::of(SpeechFeature::with_providers_at(origin), env)?;
    let expected: Value = serde_json::from_str(EXPECTED)?;
    let steps = expected["cloud"].as_array().map_or(&[][..], Vec::as_slice);
    let step = steps.iter().find(|step| step["name"] == "openai plain");
    let recording = step.and_then(|step| step["base64"].as_str());
    let recording =
        base64::engine::general_purpose::STANDARD.decode(recording.unwrap_or_default())?;
    let key = Some(("application/json", br#"{"key":"sk-test"}"#.to_vec()));
    let path = "/api/voice/cloud/openai/key";
    assert_eq!(server.call("POST", path, Some("full"), key).await?.0, 204);
    let given_up = async {
        let (mut socket, _) = listener.accept().await?;
        // The handshake has begun, so the clock on it runs.
        socket.read_exact(&mut [0; 1]).await?;
        clock.advance(Duration::from_secs(10)).await;
        for _ in 0..1000 {
            tokio::task::yield_now().await;
        }
        anyhow::Ok(())
    };
    let body = Some(("application/octet-stream", recording));
    let path = "/api/voice/cloud/openai/transcribe";
    let answer = tokio::select! {
        biased;
        answer = server.call("POST", path, Some("full"), body) => answer?,
        waited = given_up => {
            waited?;
            anyhow::bail!("still connecting after ten seconds");
        }
    };
    let text = String::from_utf8(answer.2)?;
    assert!(
        text.contains(r#""reason":"unavailable""#),
        "{}: {text}",
        answer.0
    );
    Ok(())
}
