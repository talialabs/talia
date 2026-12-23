//! The engine's download over the routes: made-up packages of a few bytes,
//! served as the registry would, under the real Node.js.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::Context as _;
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use flate2::Compression;
use flate2::write::GzEncoder;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use talia_speech::SpeechFeature;

use crate::dictation::node;
use crate::models::{call, model};
use crate::server::Server;

const NAMES: &[u8] = b"a model that names its library";

/// What the server does with a request for one of its files.
#[derive(Clone, Copy, Default)]
enum Mode {
    #[default]
    Send,
    Refuse,
    /// Says how much is coming, and nothing comes.
    Hold,
}

#[derive(Clone, Default)]
struct Registry {
    library: Arc<Mutex<Mode>>,
    model: Arc<Mutex<Mode>>,
    packages: Arc<(Vec<u8>, Vec<u8>)>,
    asked: Arc<Mutex<Vec<String>>>,
}

fn serve_as(mode: &Mutex<Mode>, bytes: &[u8]) -> Response {
    let mode = *mode.lock().expect("a mode");
    match mode {
        Mode::Send => bytes.to_vec().into_response(),
        Mode::Refuse => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        Mode::Hold => {
            let nothing = futures_util::stream::pending::<Result<Bytes, std::io::Error>>();
            let headers = [(header::CONTENT_LENGTH, bytes.len().to_string())];
            (headers, Body::from_stream(nothing)).into_response()
        }
    }
}

async fn answer(State(registry): State<Registry>, request: Request) -> Response {
    let path = request.uri().path().to_owned();
    registry.asked.lock().expect("asked").push(path.clone());
    let (binding, library) = &*registry.packages;
    if path.ends_with("/binding.tgz") {
        return binding.clone().into_response();
    }
    if path.ends_with("/library.tgz") {
        return serve_as(&registry.library, library);
    }
    if path.ends_with("names.gguf") {
        return serve_as(&registry.model, NAMES);
    }
    StatusCode::NOT_FOUND.into_response()
}

/// A package as the registry serves one.
fn package(files: &[(&str, &str)]) -> anyhow::Result<Vec<u8>> {
    let gzip = GzEncoder::new(Vec::new(), Compression::fast());
    let mut archive = tar::Builder::new(gzip);
    for (name, text) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(text.len() as u64);
        header.set_mode(0o644);
        let name = format!("package/{name}");
        archive.append_data(&mut header, name, text.as_bytes())?;
    }
    Ok(archive.into_inner()?.finish()?)
}

fn listed(into: &str, name: &str, archive: &[u8]) -> Value {
    let sha256 = Sha256::digest(archive)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let url = format!("https://engine.test/{name}");
    json!({ "into": into, "url": url, "size": archive.len(), "sha256": sha256 })
}

struct Setup {
    server: Arc<Server>,
    registry: Registry,
    /// What the engine's two packages come to.
    size: u64,
}

async fn setup() -> anyhow::Result<Setup> {
    let binding = package(&[
        ("package.json", r#"{"type":"module"}"#),
        ("dist/index.js", include_str!("binding.js")),
    ])?;
    let library = package(&[("libtranscribe.so", "not a library")])?;
    let packages = json!([
        listed("node_modules/transcribe-cpp", "binding.tgz", &binding),
        listed(
            "node_modules/@transcribe-cpp/made-up",
            "library.tgz",
            &library
        ),
    ]);
    let size = (binding.len() + library.len()) as u64;
    let registry = Registry {
        packages: Arc::new((binding, library)),
        ..Registry::default()
    };

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let origin = format!("http://{}", listener.local_addr()?);
    let router = Router::new().fallback(answer).with_state(registry.clone());
    tokio::spawn(async move { axum::serve(listener, router).await });

    let models = json!({ "models": [model("names", NAMES)] });
    let home = PathBuf::from("/nonexistent");
    let speech = SpeechFeature::with_providers_at(origin)
        .with_engine_packages(packages.to_string())
        .with_node(node())
        .with_models(models.to_string(), home);
    let server = Arc::new(Server::of(speech, talia_kernel::testing::env())?);
    Ok(Setup {
        server,
        registry,
        size,
    })
}

async fn change(server: &Server, route: &str, body: Value) -> anyhow::Result<(u16, Value)> {
    let path = format!("/api/voice/models/{route}");
    call(server, "POST", &path, "full", Some(body)).await
}

async fn download(server: &Server) -> anyhow::Result<(u16, Value)> {
    change(server, "download", json!({ "modelId": "owner/names" })).await
}

async fn listing(server: &Server) -> anyhow::Result<Value> {
    let (status, body) = call(server, "GET", "/api/voice/models", "full", None).await?;
    assert_eq!(status, 200, "{body}");
    Ok(body["models"][0].clone())
}

/// The folders under `speech/engine`.
fn engines(server: &Server) -> Vec<PathBuf> {
    let folder = server.home.path().join("userdata/speech/engine");
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect()
}

fn remove(folders: &[PathBuf]) -> anyhow::Result<()> {
    for folder in folders {
        std::fs::remove_dir_all(folder)?;
    }
    Ok(())
}

/// The path the engine was told its library is at, as it wrote it down.
async fn library_told(server: &Server) -> anyhow::Result<String> {
    let options = json!({
        "speechLanguage": "auto",
        "speechTranslateToEnglish": false,
        "speechCustomWords": [],
        "speechRemoveFillerWords": false,
    })
    .to_string();
    let header = u32::try_from(options.len())?;
    let audio = 0.5_f32.to_le_bytes().repeat(16_000);
    let body = [&header.to_le_bytes(), options.as_bytes(), &audio].concat();
    let body = Some(("application/octet-stream", body));
    let (status, _, body) = server
        .call("POST", "/api/voice/transcribe", Some("full"), body)
        .await?;
    let body: Value = serde_json::from_slice(&body)?;
    anyhow::ensure!(status == 200, "{status}: {body}");
    Ok(body["text"].as_str().context("no text")?.to_lowercase())
}

#[tokio::test]
async fn an_engine_that_fails_ends_the_download_at_once() -> anyhow::Result<()> {
    let Setup {
        server, registry, ..
    } = setup().await?;
    *registry.library.lock().expect("a mode") = Mode::Refuse;
    // The model would never come; the answer must not wait for it.
    *registry.model.lock().expect("a mode") = Mode::Hold;
    let (status, body) = download(&server).await?;
    assert_eq!(status, 500, "{body}");
    assert!(body["detail"].is_string(), "{body}");
    assert_eq!(engines(&server), Vec::<PathBuf>::new());
    assert_eq!(listing(&server).await?["state"], "downloadable");
    Ok(())
}

#[tokio::test]
async fn the_engine_comes_with_the_first_model_and_again_when_it_is_gone() -> anyhow::Result<()> {
    let Setup {
        server,
        registry,
        size,
    } = setup().await?;
    let whole = NAMES.len() as u64 + size;
    let listed = listing(&server).await?;
    assert_eq!(listed["state"], "downloadable");
    assert_eq!(listed["size"], whole);

    // Stopped while the engine comes: nothing of it stays unpacked.
    *registry.library.lock().expect("a mode") = Mode::Hold;
    let running = tokio::spawn({
        let server = Arc::clone(&server);
        async move { download(&server).await }
    });
    let asked = || registry.asked.lock().expect("asked").clone();
    while !asked().iter().any(|path| path.ends_with("/library.tgz")) {
        tokio::task::yield_now().await;
    }
    assert_eq!(listing(&server).await?["state"], "downloading");
    let (status, body) = change(&server, "cancel", json!({ "modelId": "owner/names" })).await?;
    assert_eq!(status, 200, "{body}");
    let (status, body) = running.await??;
    assert_eq!((status, &body["cancelled"]), (200, &json!(true)), "{body}");
    assert_eq!(engines(&server), Vec::<PathBuf>::new());

    *registry.library.lock().expect("a mode") = Mode::Send;
    let (status, body) = download(&server).await?;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["models"][0]["state"], "installed");
    let installed = engines(&server);
    let [engine] = installed.as_slice() else {
        anyhow::bail!("not one engine: {installed:?}");
    };
    let name = engine.file_name().and_then(|name| name.to_str());
    let name = name.context("no name")?;
    assert!(name.starts_with("dictation-0.6.0-"), "{name}");
    let library = engine.join("node_modules/@transcribe-cpp/made-up/libtranscribe.so");
    let library = if cfg!(target_os = "macos") {
        library.with_extension("dylib")
    } else {
        library
    };
    // The one library the binding loads is the pinned one.
    let told = library.to_string_lossy().to_lowercase();
    assert_eq!(library_told(&server).await?, told);

    // With its engine gone, a model is not installed, and cannot be chosen.
    let (status, body) = change(&server, "unload", json!({})).await?;
    assert_eq!(status, 200, "{body}");
    remove(&installed)?;
    let listed = listing(&server).await?;
    assert_eq!(listed["state"], "downloadable");
    assert_eq!(listed["size"], whole);
    let (_, status_now) = call(&server, "GET", "/api/voice/status", "full", None).await?;
    assert_eq!(status_now["state"], "missing-model", "{status_now}");
    let (status, body) = change(&server, "select", json!({ "modelId": "owner/names" })).await?;
    assert_eq!(status, 400, "{body}");

    // Its download fetches the engine alone.
    registry.asked.lock().expect("asked").clear();
    let (status, body) = download(&server).await?;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["models"][0]["state"], "installed");
    assert!(!asked().iter().any(|path| path.ends_with("names.gguf")));

    // So does linking it again.
    remove(&engines(&server))?;
    let elsewhere = tempfile::tempdir()?;
    std::fs::write(elsewhere.path().join("copy.gguf"), NAMES)?;
    let path: &Path = elsewhere.path();
    let (status, body) = change(&server, "link", json!({ "path": path })).await?;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["models"][0]["state"], "installed");
    assert_eq!(engines(&server).len(), 1);
    Ok(())
}
