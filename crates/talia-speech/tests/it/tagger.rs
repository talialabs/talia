//! The model that tidies English dictation: its download and upstream's own
//! tagger under the real Node.js, over a made-up `onnxruntime-node` and model
//! (`onnx.js`). `../upstream/tagger.json` is what upstream's code made of
//! `tagger-cases.json`, and holds the model's files.

use std::sync::Arc;

use anyhow::Context as _;
use axum::Router;
use axum::http::{StatusCode, Uri};
use axum::response::IntoResponse as _;
use flate2::Compression;
use flate2::write::GzEncoder;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use talia_prims::clock::ManualClock;
use talia_speech::SpeechFeature;

use crate::dictation::{floats, node, until_gone};
use crate::models::{call, model};
use crate::server::Server;

/// A zip of stored files.
fn zip(files: &[(&str, &[u8])]) -> anyhow::Result<Vec<u8>> {
    let short = |n: usize| u16::try_from(n).map(u16::to_le_bytes);
    let long = |n: usize| u32::try_from(n).map(u32::to_le_bytes);
    let (mut zip, mut directory) = (Vec::new(), Vec::new());
    for (name, bytes) in files {
        let local = zip.len();
        zip.extend_from_slice(b"PK\x03\x04");
        zip.extend_from_slice(&[0; 14]);
        zip.extend_from_slice(&long(bytes.len())?);
        zip.extend_from_slice(&long(bytes.len())?);
        zip.extend_from_slice(&short(name.len())?);
        zip.extend_from_slice(&short(0)?);
        zip.extend_from_slice(name.as_bytes());
        zip.extend_from_slice(bytes);
        directory.extend_from_slice(b"PK\x01\x02");
        directory.extend_from_slice(&[0; 16]);
        directory.extend_from_slice(&long(bytes.len())?);
        directory.extend_from_slice(&long(bytes.len())?);
        directory.extend_from_slice(&short(name.len())?);
        directory.extend_from_slice(&[0; 12]);
        directory.extend_from_slice(&long(local)?);
        directory.extend_from_slice(name.as_bytes());
    }
    let start = zip.len();
    zip.extend_from_slice(&directory);
    zip.extend_from_slice(b"PK\x05\x06");
    zip.extend_from_slice(&[0; 4]);
    zip.extend_from_slice(&short(files.len())?);
    zip.extend_from_slice(&short(files.len())?);
    zip.extend_from_slice(&long(directory.len())?);
    zip.extend_from_slice(&long(start)?);
    zip.extend_from_slice(&short(0)?);
    Ok(zip)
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

/// What the server is told it downloads.
fn listed(url: &str, bytes: &[u8]) -> Value {
    let sha256 = Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    json!({ "url": url, "size": bytes.len(), "sha256": sha256 })
}

/// An upload of as much audio as says which case's text is heard.
async fn transcribe(server: &Server, case: &Value, index: usize) -> anyhow::Result<String> {
    let options = json!({
        "speechLanguage": case["language"],
        "speechTranslateToEnglish": false,
        "speechCustomWords": [],
        "speechHints": case.get("hints").cloned().unwrap_or_else(|| json!([])),
        "speechCorrectionWord": case.get("cue").cloned().unwrap_or_else(|| json!("")),
        "speechRemoveFillerWords": true,
    })
    .to_string();
    let header = u32::try_from(options.len())?;
    let audio = floats(index + 1);
    let body = [&header.to_le_bytes(), options.as_bytes(), &audio].concat();
    let body = Some(("application/octet-stream", body));
    let (status, _, body) = server
        .call("POST", "/api/voice/transcribe", Some("full"), body)
        .await?;
    let body: Value = serde_json::from_slice(&body)?;
    anyhow::ensure!(status == 200, "{status}: {body}");
    Ok(body["text"].as_str().context("no text")?.to_owned())
}

#[tokio::test]
async fn dictation_is_tidied_as_upstream_tidies_it() -> anyhow::Result<()> {
    let cases: Vec<Value> = serde_json::from_str(include_str!("../upstream/tagger-cases.json"))?;
    let recorded: Value = serde_json::from_str(include_str!("../upstream/tagger.json"))?;
    let texts = cases.iter().map(|case| &case["text"]).collect::<Vec<_>>();

    let engine = tempfile::tempdir()?;
    let binding = engine.path().join("node_modules/transcribe-cpp");
    std::fs::create_dir_all(binding.join("dist"))?;
    std::fs::write(binding.join("package.json"), r#"{"type":"module"}"#)?;
    std::fs::write(binding.join("dist/index.js"), include_str!("binding.js"))?;
    let elsewhere = engine.path().join("elsewhere");
    std::fs::create_dir(&elsewhere)?;
    let mut models = Vec::new();
    for name in ["made-up", "made-up-parakeet"] {
        let file = json!({ "texts": texts, "model": name }).to_string();
        std::fs::write(elsewhere.join(format!("{name}.gguf")), &file)?;
        // It takes every language the cases ask for, so each is what is asked.
        let mut listed = model(name, file.as_bytes());
        listed["languages"] = json!(["en", "de"]);
        listed["supportsLanguageDetection"] = true.into();
        models.push(listed);
    }

    let files = (
        recorded["tokenizer"].to_string(),
        recorded["runtime"].to_string(),
    );
    let bundle = zip(&[
        ("tokenizer.json", files.0.as_bytes()),
        ("runtime.json", files.1.as_bytes()),
        ("cleanup_tagger_v3.int8.onnx", b"a made-up model"),
    ])?;
    let onnx = package(&[
        ("package.json", "{}"),
        ("index.js", include_str!("onnx.js")),
    ])?;
    let mut runtime = listed("https://tagger.test/onnx.tgz", &onnx);
    runtime["into"] = "node_modules/onnxruntime-node".into();
    let tidier = json!({
        "model": listed("https://tagger.test/model.zip", &bundle),
        "packages": [runtime],
    });
    let served = Arc::new((bundle, onnx));
    let answer = move |uri: Uri| {
        let served = Arc::clone(&served);
        async move {
            match uri.path() {
                "/tagger.test/model.zip" => served.0.clone().into_response(),
                "/tagger.test/onnx.tgz" => served.1.clone().into_response(),
                _ => StatusCode::NOT_FOUND.into_response(),
            }
        }
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let origin = format!("http://{}", listener.local_addr()?);
    let router = Router::new().fallback(answer);
    tokio::spawn(async move { axum::serve(listener, router).await });

    let speech = SpeechFeature::with_providers_at(origin)
        .with_engine_at(engine.path().to_owned())
        .with_node(node())
        .with_models(
            json!({ "models": models }).to_string(),
            engine.path().to_owned(),
        )
        .with_tidier(tidier.to_string());
    let env = talia_kernel::Env {
        clock: Arc::new(ManualClock::at(0)),
        ..talia_kernel::testing::env()
    };
    let server = Server::of(speech, env)?;
    let change = async |route: &str, body: Value| {
        let path = format!("/api/voice/models/{route}");
        let (status, body) = call(&server, "POST", &path, "full", Some(body)).await?;
        anyhow::ensure!(status == 200, "{status}: {body}");
        anyhow::Ok(())
    };
    change("link", json!({ "path": elsewhere })).await?;
    change("select", json!({ "modelId": "owner/made-up" })).await?;

    // The first dictation has the word list, and starts the download.
    let first = transcribe(&server, &cases[0], 0).await?;
    assert_eq!(first, "hello there, zum this works");
    let folder = server.home.path().join("userdata/speech/cleanup/tagger-3");
    for _ in 0..10_000_000 {
        if folder.join(".pin").is_file() {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(folder.join(".pin").is_file(), "the model did not arrive");

    let expected = recorded["cases"].as_array().context("cases")?;
    assert_eq!(expected.len(), cases.len());
    for (index, (case, expected)) in cases.iter().zip(expected).enumerate() {
        assert_eq!(case["name"], expected["name"]);
        let name = case["model"].as_str().context("a model")?;
        change("select", json!({ "modelId": format!("owner/{name}") })).await?;
        let text = transcribe(&server, case, index).await?;
        assert_eq!(
            text,
            expected["expected"].as_str().context("a text")?,
            "{}",
            case["name"]
        );
    }

    // Its process goes with the speech model.
    let process = std::fs::read_to_string(folder.join("cleanup_tagger_v3.int8.onnx.pid"))?;
    change("unload", json!({})).await?;
    until_gone(&process).await
}
