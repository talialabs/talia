//! Writing a recording down with a model on this machine: the routes, the host
//! under the real Node.js, upstream's worker, and a made-up binding.

use std::ffi::OsString;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use talia_prims::clock::ManualClock;
use talia_speech::SpeechFeature;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::http::header;

use crate::models::{call, model};
use crate::server::Server;

const ECHO: &[u8] = b"a model that says what it hears";
const LOST: &[u8] = b"a model that breaks on graphics";
const LIVE: &[u8] = b"a model that streams";

struct Setup {
    server: Server,
    clock: ManualClock,
    /// The engine and the linked file, for as long as the server runs.
    engine: tempfile::TempDir,
}

/// The Node.js the host runs under: `node` on `PATH`, or else the one the
/// upstream checkout runs on, which a build machine may have alone.
pub(crate) fn node() -> OsString {
    let path = std::env::var_os("PATH").unwrap_or_default();
    if std::env::split_paths(&path).any(|folder| folder.join("node").is_file()) {
        return "node".into();
    }
    let kept = std::env::home_dir().map(|home| home.join(".local/share/talia"));
    let kept = kept.and_then(|kept| std::fs::read_dir(kept).ok());
    let mut found = kept
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path().join("bin/node"))
        .filter(|program| program.is_file());
    found.next().map_or_else(|| "node".into(), Into::into)
}

/// A server with `file` linked as the model `echo` or `lost`.
async fn setup(name: &str, file: &[u8]) -> anyhow::Result<Setup> {
    setup_with(name, file, |speech| speech).await
}

async fn setup_with(
    name: &str,
    file: &[u8],
    also: impl FnOnce(SpeechFeature) -> SpeechFeature,
) -> anyhow::Result<Setup> {
    let engine = tempfile::tempdir()?;
    let package = engine.path().join("node_modules/transcribe-cpp");
    std::fs::create_dir_all(package.join("dist"))?;
    std::fs::write(package.join("package.json"), r#"{"type":"module"}"#)?;
    std::fs::write(package.join("dist/index.js"), include_str!("binding.js"))?;

    let elsewhere = engine.path().join("elsewhere");
    std::fs::create_dir(&elsewhere)?;
    std::fs::write(elsewhere.join(format!("{name}.gguf")), file)?;

    let models = json!({ "models": [model(name, file)] });
    // Nothing answers there, so what would be downloaded is not.
    let speech = SpeechFeature::with_providers_at("http://127.0.0.1:1".to_owned())
        .with_engine_at(engine.path().to_owned())
        .with_node(node())
        .with_models(models.to_string(), engine.path().to_owned());
    let clock = ManualClock::at(0);
    let env = talia_kernel::Env {
        clock: Arc::new(clock.clone()),
        ..talia_kernel::testing::env()
    };
    let server = Server::of(also(speech), env)?;
    let body = json!({ "path": elsewhere });
    let (status, body) = call(
        &server,
        "POST",
        "/api/voice/models/link",
        "full",
        Some(body),
    )
    .await?;
    assert_eq!(status, 200, "{body}");
    Ok(Setup {
        server,
        clock,
        engine,
    })
}

/// An upload: the options' length and encoding, the options, the audio.
async fn transcribe(server: &Server, flag: u32, audio: &[u8]) -> anyhow::Result<(u16, Value)> {
    let options = json!({
        "speechLanguage": "auto",
        "speechTranslateToEnglish": false,
        "speechCustomWords": [{ "term": "Talia", "aliases": ["talya"] }],
        "speechRemoveFillerWords": true,
    })
    .to_string();
    let header = u32::try_from(options.len())? | flag;
    let body = [&header.to_le_bytes(), options.as_bytes(), audio].concat();
    let body = Some(("application/octet-stream", body));
    let (status, _, body) = server
        .call("POST", "/api/voice/transcribe", Some("full"), body)
        .await?;
    Ok((status, serde_json::from_slice(&body).unwrap_or(Value::Null)))
}

async fn load_state(server: &Server) -> anyhow::Result<Value> {
    let (status, body) = call(server, "GET", "/api/voice/status", "full", None).await?;
    assert_eq!(status, 200);
    Ok(body["modelLoadState"].clone())
}

/// The process the text says it came from.
fn process_of(text: &str) -> &str {
    let after = text.split(" by ").nth(1).unwrap_or_default();
    after.split(' ').next().unwrap_or_default()
}

fn gone(process: &str) -> bool {
    let stat = std::fs::read_to_string(format!("/proc/{process}/stat"));
    stat.map_or(true, |stat| {
        stat.rsplit(") ")
            .next()
            .is_some_and(|rest| rest.starts_with('Z'))
    })
}

pub(crate) async fn until_gone(process: &str) -> anyhow::Result<()> {
    for _ in 0..1_000_000 {
        if gone(process) {
            return Ok(());
        }
        tokio::task::yield_now().await;
    }
    anyhow::bail!("process {process} is still there")
}

pub(crate) fn floats(samples: usize) -> Vec<u8> {
    0.5_f32.to_le_bytes().repeat(samples)
}

#[tokio::test]
async fn a_recording_is_written_down() -> anyhow::Result<()> {
    let Setup {
        server,
        engine: _engine,
        ..
    } = setup("echo", ECHO).await?;
    assert_eq!(load_state(&server).await?, "unloaded");
    let (status, body) = transcribe(&server, 0, &floats(700)).await?;
    assert_eq!(status, 200, "{body}");
    let text = body["text"].as_str().unwrap_or_default();
    let process = process_of(text).to_owned();
    // The filler is gone, the dictionary's spelling is in, and the process has
    // nothing of the environment of the test.
    assert_eq!(
        text,
        format!("hello Talia, 700 samples on made-up-gpu in en by {process} with 0 strays")
    );
    assert_eq!(load_state(&server).await?, "loaded");

    // The same process serves the next, here as 16-bit samples.
    let (_, body) = transcribe(&server, 0x8000_0000, &[0; 640]).await?;
    let text = body["text"].as_str().unwrap_or_default();
    assert!(text.contains("320 samples"), "{text}");
    assert_eq!(process_of(text), process);

    let (status, _) = call(&server, "POST", "/api/voice/models/unload", "full", None).await?;
    assert_eq!(status, 200);
    assert_eq!(load_state(&server).await?, "unloaded");
    until_gone(&process).await
}

/// With an `ffmpeg`, a model here takes M4A.
#[tokio::test]
async fn a_recording_in_m4a_is_decoded() -> anyhow::Result<()> {
    let tools = tempfile::tempdir()?;
    let program = tools.path().join("ffmpeg");
    // Written by a process of its own, so that it can be run.
    let copied = std::process::Command::new("/bin/sh")
        .args(["-c", r#"cp "$1" "$0" && chmod 700 "$0""#])
        .arg(&program)
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/it/ffmpeg.sh"))
        .status()?;
    anyhow::ensure!(copied.success(), "not copied");
    let Setup {
        server,
        engine: _engine,
        ..
    } = setup_with("echo", ECHO, |speech| speech.with_decoder(program)).await?;
    let m4a = b"\0\0\0\x18ftypM4A words";
    let (status, body) = transcribe(&server, 0x4000_0000, m4a).await?;
    assert_eq!(status, 200, "{body}");
    let text = body["text"].as_str().unwrap_or_default();
    assert!(text.contains(" 2 samples"), "{text}");
    Ok(())
}

#[tokio::test]
async fn what_is_no_recording_is_refused() -> anyhow::Result<()> {
    let Setup {
        server,
        engine: _engine,
        ..
    } = setup("echo", ECHO).await?;
    let loud = 1.5_f32.to_le_bytes();
    let m4a = b"\0\0\0\x18ftypM4A ";
    for (flag, audio) in [(0, &loud[..]), (0, b"abc"), (0x4000_0000, m4a)] {
        let (status, body) = transcribe(&server, flag, audio).await?;
        assert_eq!((status, &body["reason"]), (400, &json!("invalid_audio")));
    }
    assert_eq!(load_state(&server).await?, "unloaded");
    Ok(())
}

#[tokio::test]
async fn a_graphics_device_that_fails_is_given_up_for_the_cpu() -> anyhow::Result<()> {
    let Setup {
        server,
        engine: _engine,
        ..
    } = setup("lost", LOST).await?;
    let (status, body) = transcribe(&server, 0, &floats(10)).await?;
    assert_eq!(status, 200, "{body}");
    let first = body["text"].as_str().unwrap_or_default().to_owned();
    assert!(first.contains("on cpu"), "{first}");
    // It is not tried again.
    let (_, body) = transcribe(&server, 0, &floats(10)).await?;
    let second = body["text"].as_str().unwrap_or_default();
    assert_eq!(process_of(second), process_of(&first));
    Ok(())
}

/// What the status says about graphics devices.
async fn graphics(server: &Server) -> anyhow::Result<(Value, Value)> {
    let (status, body) = call(server, "GET", "/api/voice/status", "full", None).await?;
    assert_eq!(status, 200, "{body}");
    Ok((body["gpuDevices"].clone(), body["benchmarkTier"].clone()))
}

async fn accelerate(server: &Server, choice: &str) -> anyhow::Result<Value> {
    let body = Some(json!({ "acceleration": choice }));
    let path = "/api/voice/acceleration";
    let (status, body) = call(server, "POST", path, "full", body).await?;
    assert_eq!(status, 200, "{body}");
    Ok(body["benchmarkTier"].clone())
}

/// The devices are listed as upstream lists them (`../upstream/devices.json`),
/// and one of them can be chosen.
#[tokio::test]
async fn graphics_devices_are_listed_and_one_can_be_chosen() -> anyhow::Result<()> {
    let recorded: Value = serde_json::from_str(include_str!("../upstream/devices.json"))?;
    let Setup { server, engine, .. } = setup("echo", ECHO).await?;
    let beside = engine
        .path()
        .join("node_modules/transcribe-cpp/dist/devices.json");
    std::fs::write(&beside, include_str!("../upstream/device-cases.json"))?;
    assert_eq!(
        graphics(&server).await?,
        (recorded.clone(), "accelerated".into())
    );
    // Asked once.
    std::fs::remove_file(&beside)?;
    assert_eq!(graphics(&server).await?.0, recorded);
    std::fs::write(&beside, include_str!("../upstream/device-cases.json"))?;

    assert_eq!(accelerate(&server, "cpu").await?, "cpu");
    let chosen = format!("gpu:{}", recorded[1]["id"].as_str().unwrap_or_default());
    assert_eq!(accelerate(&server, &chosen).await?, "accelerated");
    let (status, body) = transcribe(&server, 0, &floats(10)).await?;
    assert_eq!(status, 200, "{body}");
    let text = body["text"].as_str().unwrap_or_default();
    assert!(text.contains("on made-up-gpu"), "{text}");
    // One that is not there is not replaced by another.
    accelerate(&server, "gpu:gone").await?;
    let (status, body) = transcribe(&server, 0, &floats(10)).await?;
    assert_ne!(status, 200, "{body}");
    Ok(())
}

/// `auto` that came to the CPU says so.
#[tokio::test]
async fn a_model_that_auto_moved_to_the_cpu_is_measured_there() -> anyhow::Result<()> {
    let Setup { server, engine, .. } = setup("lost", LOST).await?;
    let beside = engine
        .path()
        .join("node_modules/transcribe-cpp/dist/devices.json");
    std::fs::write(&beside, include_str!("../upstream/device-cases.json"))?;
    assert_eq!(graphics(&server).await?.1, "accelerated");
    let (status, body) = transcribe(&server, 0, &floats(10)).await?;
    assert_eq!(status, 200, "{body}");
    assert_eq!(graphics(&server).await?.1, "cpu");
    Ok(())
}

#[tokio::test]
async fn a_model_is_loaded_ahead_and_let_go_after_idling() -> anyhow::Result<()> {
    let Setup {
        server,
        clock,
        engine: _engine,
    } = setup("echo", ECHO).await?;
    let path = "/api/voice/models/prepare";
    let (status, body) = call(&server, "POST", path, "full", None).await?;
    assert_eq!(status, 200, "{body}");
    assert_eq!(load_state(&server).await?, "loaded");
    clock.advance(Duration::from_secs(14 * 60)).await;
    assert_eq!(load_state(&server).await?, "loaded");
    clock.advance(Duration::from_secs(60)).await;
    for _ in 0..100_000 {
        if load_state(&server).await? == "unloaded" {
            return Ok(());
        }
        tokio::task::yield_now().await;
    }
    anyhow::bail!("the model is still loaded")
}

#[tokio::test]
async fn a_recording_is_written_down_while_it_is_made() -> anyhow::Result<()> {
    let Setup {
        server,
        engine: _engine,
        ..
    } = setup("live", LIVE).await?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let router = server.router();
    let serving = tokio::spawn(async move { axum::serve(listener, router).await });
    let mut request = format!("ws://{address}/ws/voice").into_client_request()?;
    let headers = request.headers_mut();
    headers.insert(header::AUTHORIZATION, "Bearer full".parse()?);
    let (mut socket, _) = tokio_tungstenite::connect_async(request).await?;

    let start = json!({ "type": "start", "options": {
        "speechLanguage": "auto",
        "speechTranslateToEnglish": false,
        "speechCustomWords": [{ "term": "Talia", "aliases": ["talya"] }],
        "speechRemoveFillerWords": true,
    }});
    socket.send(Message::text(start.to_string())).await?;
    let mut heard = Vec::new();
    for frame in [
        None,
        Some(Message::binary(floats(2048))),
        Some(Message::text(r#"{"type":"finish"}"#)),
    ] {
        if let Some(frame) = frame {
            socket.send(frame).await?;
        }
        let answer = socket
            .next()
            .await
            .ok_or_else(|| anyhow::anyhow!("closed"))??;
        heard.push(serde_json::from_str::<Value>(answer.to_text()?)?);
    }
    assert_eq!(heard[0], json!({ "type": "ready" }));
    assert_eq!(heard[1]["type"], "update", "{}", heard[1]);
    let committed = heard[1]["text"]["committed"].as_str().unwrap_or_default();
    assert!(
        committed.contains("hello Talia, 2048 samples"),
        "{committed}"
    );
    let text = heard[2]["text"].as_str().unwrap_or_default();
    assert_eq!(heard[2]["type"], "finished", "{}", heard[2]);
    assert!(text.starts_with("hello Talia, 2048 samples"), "{text}");
    let closed = socket
        .next()
        .await
        .ok_or_else(|| anyhow::anyhow!("closed"))??;
    let Message::Close(Some(closed)) = closed else {
        anyhow::bail!("not closed: {closed}");
    };
    assert_eq!(u16::from(closed.code), 1000);
    // The model stays for the next recording.
    assert_eq!(load_state(&server).await?, "loaded");
    serving.abort();
    Ok(())
}
