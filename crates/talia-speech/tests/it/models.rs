//! Downloading, linking and removing models over the routes, with made-up
//! models of a few bytes and a server that sends them.

use std::sync::{Arc, Mutex};

use anyhow::Context as _;
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use talia_speech::SpeechFeature;
use tokio::sync::mpsc;

use crate::server::Server;

const ONE: &[u8] = b"the first model, in thirty byte";
const TWO: &[u8] = b"the second";

type Held = Arc<Mutex<Option<mpsc::Sender<Result<Bytes, std::io::Error>>>>>;

#[derive(Clone, Default)]
struct Fake {
    /// The rest of the first answer for `one.gguf`, while it is held back.
    held: Held,
    /// The `Range` of each request for `one.gguf`.
    ranges: Arc<Mutex<Vec<Option<String>>>>,
}

async fn answer(State(fake): State<Fake>, request: Request) -> Response {
    let path = request.uri().path().to_owned();
    if path.ends_with("two.gguf") {
        return TWO.into_response();
    }
    if !path.ends_with("one.gguf") {
        return StatusCode::NOT_FOUND.into_response();
    }
    let range = request.headers().get(header::RANGE);
    let range = range.and_then(|v| v.to_str().ok()).map(str::to_owned);
    fake.ranges.lock().expect("ranges").push(range.clone());
    if let Some(range) = range {
        let from = range.trim_start_matches("bytes=").trim_end_matches('-');
        let from: usize = from.parse().expect("an offset");
        let content = format!("bytes {from}-{}/{}", ONE.len() - 1, ONE.len());
        let headers = [(header::CONTENT_RANGE, content)];
        return (StatusCode::PARTIAL_CONTENT, headers, &ONE[from..]).into_response();
    }
    // The first ten bytes, and then nothing until the test says.
    let (send, receive) = mpsc::channel(2);
    send.send(Ok(Bytes::from_static(&ONE[..10])))
        .await
        .expect("sent");
    *fake.held.lock().expect("held") = Some(send);
    let rest = futures_util::stream::unfold(receive, |mut receive| async move {
        receive.recv().await.map(|item| (item, receive))
    });
    let headers = [(header::CONTENT_LENGTH, ONE.len().to_string())];
    (headers, Body::from_stream(rest)).into_response()
}

pub(crate) fn model(name: &str, bytes: &[u8]) -> Value {
    let sha256 = Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    json!({
        "id": format!("owner/{name}"), "revision": "rev", "name": name, "description": "",
        "filename": format!("{name}.gguf"), "size": bytes.len(), "sha256": sha256,
        "languages": ["en"], "benchmark": { "accuracy": {}, "secondsPer30s": {} },
        "recommended": false, "supportsStreaming": false,
        "supportsLanguageDetection": false, "supportsTranslation": false,
    })
}

async fn serve() -> anyhow::Result<(Fake, String)> {
    let fake = Fake::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let origin = format!("http://{}", listener.local_addr()?);
    let router = Router::new().fallback(answer).with_state(fake.clone());
    tokio::spawn(async move { axum::serve(listener, router).await });
    Ok((fake, origin))
}

struct Setup {
    server: Arc<Server>,
    fake: Fake,
    home: tempfile::TempDir,
}

async fn setup() -> anyhow::Result<Setup> {
    let (fake, origin) = serve().await?;
    let home = tempfile::tempdir()?;
    let models = json!({ "models": [model("one", ONE), model("two", TWO)] });
    let speech = SpeechFeature::with_providers_at(origin)
        .with_engine()
        .with_models(models.to_string(), home.path().to_owned());
    let server = Server::of(speech, talia_kernel::testing::env())?;
    Ok(Setup {
        server: Arc::new(server),
        fake,
        home,
    })
}

pub(crate) async fn call(
    server: &Server,
    method: &str,
    path: &str,
    token: &str,
    body: Option<Value>,
) -> anyhow::Result<(u16, Value)> {
    let body = body.map(|body| ("application/json", body.to_string().into_bytes()));
    let (status, _, body) = server.call(method, path, Some(token), body).await?;
    Ok((status, serde_json::from_slice(&body).unwrap_or(Value::Null)))
}

async fn post(server: &Server, path: &str, id: &str) -> anyhow::Result<(u16, Value)> {
    let path = format!("/api/voice/models/{path}");
    call(
        server,
        "POST",
        &path,
        "full",
        Some(json!({ "modelId": id })),
    )
    .await
}

async fn listed(server: &Server, token: &str) -> anyhow::Result<Value> {
    let (status, body) = call(server, "GET", "/api/voice/models", token, None).await?;
    assert_eq!(status, 200);
    Ok(body["models"].clone())
}

/// Asks for the list until the first model has `downloaded` bytes.
async fn until_downloaded(server: &Server, downloaded: u64) -> anyhow::Result<Value> {
    for _ in 0..100_000 {
        let models = listed(server, "full").await?;
        if models[0]["downloaded"] == downloaded {
            return Ok(models);
        }
        tokio::task::yield_now().await;
    }
    anyhow::bail!("the download did not get to {downloaded}")
}

#[tokio::test]
async fn a_download_shows_its_progress_stops_and_goes_on() -> anyhow::Result<()> {
    let Setup {
        server,
        fake,
        home: _home,
    } = setup().await?;
    let running = tokio::spawn({
        let server = Arc::clone(&server);
        async move { post(&server, "download", "owner/one").await }
    });
    let models = until_downloaded(&server, 10).await?;
    assert_eq!(models[0]["state"], "downloading");
    assert_eq!(models[0]["size"], ONE.len());
    assert_eq!(models[1]["state"], "downloadable");
    // One at a time, and nothing is changed under it.
    for (path, id) in [
        ("download", "owner/two"),
        ("remove", "owner/two"),
        ("select", "owner/one"),
    ] {
        let (status, body) = post(&server, path, id).await?;
        assert_eq!(
            (status, &body["reason"]),
            (400, &json!("speech_busy")),
            "{path}"
        );
    }

    let (status, body) = post(&server, "cancel", "owner/one").await?;
    assert_eq!(status, 200);
    assert_eq!(body["models"][0]["state"], "downloadable");
    let (status, body) = running.await??;
    assert_eq!((status, &body["cancelled"]), (200, &json!(true)));
    let part = server
        .home
        .path()
        .join("userdata/speech/models/one.gguf.part");
    assert_eq!(std::fs::read(&part)?, &ONE[..10]);

    let (status, body) = post(&server, "download", "owner/one").await?;
    assert_eq!((status, &body["cancelled"]), (200, &json!(false)));
    assert_eq!(body["models"][0]["state"], "installed");
    assert_eq!(body["models"][0]["active"], true);
    assert_eq!(
        *fake.ranges.lock().expect("ranges"),
        [None, Some("bytes=10-".to_owned())]
    );
    assert!(!part.exists());

    let (status, body) = post(&server, "remove", "owner/one").await?;
    assert_eq!(status, 200);
    assert_eq!(body["models"][0]["state"], "downloadable");
    Ok(())
}

#[tokio::test]
async fn a_model_that_does_not_match_is_said_and_not_kept() -> anyhow::Result<()> {
    let Setup {
        server,
        fake,
        home: _home,
    } = setup().await?;
    let running = tokio::spawn({
        let server = Arc::clone(&server);
        async move { post(&server, "download", "owner/one").await }
    });
    until_downloaded(&server, 10).await?;
    let held = fake.held.lock().expect("held").take().expect("a request");
    let other = vec![b'x'; ONE.len() - 10];
    held.send(Ok(other.into())).await?;
    drop(held);
    let (status, body) = running.await??;
    assert_eq!(status, 500);
    assert_eq!(
        body["detail"],
        "The downloaded model failed integrity verification. Try downloading it again."
    );
    let folder = server.home.path().join("userdata/speech/models");
    let kept = std::fs::read_dir(folder)?.flatten();
    let kept = kept.map(|entry| entry.file_name()).collect::<Vec<_>>();
    assert!(kept.is_empty(), "{kept:?}");
    Ok(())
}

#[tokio::test]
async fn a_linked_model_is_used_where_it_lies() -> anyhow::Result<()> {
    let Setup {
        server,
        home,
        fake: _,
    } = setup().await?;
    let theirs = home.path().join("kept/two.gguf");
    std::fs::create_dir_all(home.path().join("kept"))?;
    std::fs::write(&theirs, TWO)?;
    let link = |path: &str, token: &str| {
        let body = json!({ "path": path });
        let server = Arc::clone(&server);
        let token = token.to_owned();
        async move {
            call(
                &server,
                "POST",
                "/api/voice/models/link",
                &token,
                Some(body),
            )
            .await
        }
    };
    let (status, body) = link("~/nothing", "full").await?;
    assert_eq!((status, &body["reason"]), (400, &json!("invalid_command")));
    // Operating is not enough to name a path here.
    let (status, _) = link("~/kept", "operate").await?;
    assert_eq!(status, 403);

    let (status, body) = link("~/kept", "full").await?;
    assert_eq!(status, 200, "{body}");
    let two = &body["models"][1];
    assert_eq!(two["state"], "installed");
    assert_eq!(two["active"], true);
    assert_eq!(two["linkedFrom"], theirs.to_string_lossy().as_ref());
    let hidden = listed(&server, "operate").await?;
    assert_eq!(hidden[1].get("linkedFrom"), None);

    let (status, _) = post(&server, "remove", "owner/two").await?;
    assert_eq!(status, 200);
    assert_eq!(std::fs::read(&theirs)?, TWO);
    Ok(())
}

/// The library of this machine, as if it had been installed.
fn pretend_library(state: &std::path::Path) -> anyhow::Result<std::path::PathBuf> {
    let library = if cfg!(target_os = "macos") {
        "libs/libaudiocpp.0.1.0.dylib"
    } else {
        "libs/libaudiocpp.so.0.1.0"
    };
    let folder = SpeechFeature::reading_engine_folder().context("no library here")?;
    let root = state.join("speech/engine").join(folder);
    std::fs::create_dir_all(root.join("libs"))?;
    std::fs::write(root.join(library), "")?;
    std::fs::write(root.join(".talia-complete"), format!("made-up\n{library}"))?;
    Ok(root)
}

#[tokio::test]
async fn a_local_voice_is_downloaded_linked_and_removed() -> anyhow::Result<()> {
    let (_, origin) = serve().await?;
    let file = |name: &str, bytes: &[u8]| {
        let listed = model(name, bytes);
        json!({
            "id": "owner/voices", "revision": "rev", "filename": format!("{name}.gguf"),
            "size": bytes.len(), "sha256": listed["sha256"],
        })
    };
    let files = json!({
        "aligner": file("aligner", b"aligner"),
        "models": [{ "id": "kokoro-82m", "file": file("two", TWO), "voices": [{ "id": "a" }] }],
    });
    let speech = SpeechFeature::with_providers_at(origin)
        .with_engine()
        .with_local_models(files.to_string());
    let server = Server::of(speech, talia_kernel::testing::env())?;
    let library = pretend_library(&server.home.path().join("userdata"))?;
    let change = |path: &str| {
        let path = format!("/api/voice/synthesis/local/models/{path}");
        let body = Some(json!({ "modelId": "kokoro-82m" }));
        let server = &server;
        async move { call(server, "POST", &path, "full", body).await }
    };
    let (status, body) = change("download").await?;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["models"][0]["install"],
        json!({ "state": "installed", "size": TWO.len() })
    );

    let (status, body) = change("remove").await?;
    assert_eq!(status, 200);
    assert_eq!(body["models"][0]["install"]["state"], "downloadable");
    // Nothing runs on the library now.
    assert!(!library.exists());

    let elsewhere = tempfile::tempdir()?;
    std::fs::write(elsewhere.path().join("any-name"), TWO)?;
    pretend_library(&server.home.path().join("userdata"))?;
    let body = json!({ "path": elsewhere.path() });
    let path = "/api/voice/synthesis/local/models/link";
    let (status, body) = call(&server, "POST", path, "full", Some(body)).await?;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["models"][0]["install"]["state"], "installed");
    assert_eq!(
        body["models"][0]["install"]["linkedFrom"],
        elsewhere.path().join("any-name").to_string_lossy().as_ref()
    );
    assert_eq!(body.get("wordTimingModel"), None);
    Ok(())
}

/// The local voices are offered to be installed; without Node.js the page
/// says why none can read.
#[tokio::test]
async fn local_voices_are_offered_and_say_when_they_cannot_read() -> anyhow::Result<()> {
    let (_, origin) = serve().await?;
    let speech = SpeechFeature::with_providers_at(origin).with_node("/nonexistent/node");
    let server = Server::of(speech, talia_kernel::testing::env())?;
    let path = "/api/voice/synthesis/local/models";
    let (status, body) = call(&server, "GET", path, "full", None).await?;
    assert_eq!(status, 200, "{body}");
    let models = body["models"].as_array().context("no models")?;
    let downloadable = |model: &Value| model["install"]["state"] == "downloadable";
    assert!(models.len() == 37 && models.iter().all(downloadable));
    assert_eq!(body["wordTimingModel"]["state"], "downloadable");
    let said = body["error"].as_str().context("no reason")?;
    assert!(said.contains("Node.js"), "{said}");

    let download = format!("{path}/download");
    let body = Some(json!({ "modelId": "kokoro-82m" }));
    let (status, body) = call(&server, "POST", &download, "full", body).await?;
    assert_eq!(
        (status, &body["reason"]),
        (400, &json!("speech_unavailable"))
    );
    assert!(!server.home.path().join("userdata/speech/engine").exists());
    Ok(())
}
