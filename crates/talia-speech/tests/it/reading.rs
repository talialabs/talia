//! Reading aloud with a model here: the routes, the host under the real
//! Node.js, upstream's worker and binding, and a made-up audio.cpp
//! (`audio_binding.js`). `../upstream/reading.json` is what upstream's own code
//! answered, and asked that made-up library, for `reading-cases.json`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use base64::Engine as _;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use talia_kernel::Env;
use talia_prims::clock::ManualClock;
use talia_speech::SpeechFeature;

use crate::dictation::{node, until_gone};
use crate::models::call;
use crate::server::Server;

/// The delay of upstream's encoder and of this server's, in samples.
const LAME_DELAY: f64 = 1105.0;
const DELAY: f64 = 1057.0;

fn cases() -> anyhow::Result<Value> {
    Ok(serde_json::from_str(include_str!(
        "../upstream/reading-cases.json"
    ))?)
}

fn recorded() -> anyhow::Result<Value> {
    Ok(serde_json::from_str(include_str!(
        "../upstream/reading.json"
    ))?)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn script(cases: &Value, id: &str) -> Vec<u8> {
    cases["scripts"][id].to_string().into_bytes()
}

/// What a file of a model holds here, when it is one the cases install.
fn content(cases: &Value, id: &str, part: &str) -> anyhow::Result<Vec<u8>> {
    Ok(match part {
        "file" => script(cases, id),
        "clip" => {
            let clip = cases["clip"].as_str().context("a clip")?;
            base64::engine::general_purpose::STANDARD.decode(clip)?
        }
        _ => b"made up".to_vec(),
    })
}

/// Makes `file` the listing of `bytes`.
fn listed(file: &mut Value, bytes: &[u8]) {
    file["size"] = bytes.len().into();
    file["sha256"] = hex(&Sha256::digest(bytes)).into();
}

/// Upstream's list of local models, with the files of the models the cases
/// have, and where each of those files goes.
type Files = (Value, Vec<(String, String, Vec<u8>)>);

fn files(cases: &Value) -> anyhow::Result<Files> {
    let mut list: Value = serde_json::from_str(include_str!("../../src/local_files.json"))?;
    let mut written = Vec::new();
    let name = |file: &Value| {
        let path = file["filename"].as_str().unwrap_or_default();
        Path::new(path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let aligner = script(cases, "word-timing");
    listed(&mut list["aligner"], &aligner);
    written.push(("word-timing".to_owned(), name(&list["aligner"]), aligner));
    for model in list["models"].as_array_mut().context("models")? {
        let id = model["id"].as_str().context("an id")?.to_owned();
        if cases["scripts"].get(&id).is_none() {
            continue;
        }
        let mut put = |file: &mut Value, part: &str| -> anyhow::Result<()> {
            let bytes = content(cases, &id, part)?;
            listed(file, &bytes);
            written.push((id.clone(), name(file), bytes));
            Ok(())
        };
        put(&mut model["file"], "file")?;
        if model.get("espeakData").is_some() {
            put(&mut model["espeakData"], "espeak")?;
        }
        for voice in model["voices"].as_array_mut().context("voices")? {
            if voice.get("file").is_some() {
                put(&mut voice["file"], "voice")?;
            }
            if voice.get("clip").is_some() {
                put(&mut voice["clip"]["file"], "clip")?;
            }
        }
    }
    Ok((list, written))
}

struct Setup {
    server: Server,
    clock: ManualClock,
    /// The folder of the made-up engine.
    engine: PathBuf,
    models: PathBuf,
    written: Vec<(String, String, Vec<u8>)>,
}

impl Setup {
    /// A server with the made-up engine installed and no model.
    fn new() -> anyhow::Result<Self> {
        let (list, written) = files(&cases()?)?;
        let clock = ManualClock::at(0);
        let env = Env {
            clock: Arc::new(clock.clone()),
            ..talia_kernel::testing::env()
        };
        let speech = SpeechFeature::default()
            .with_engine()
            .with_node(node())
            .with_local_models(list.to_string());
        let server = Server::of(speech, env)?;
        let state = server.home.path().join("userdata");
        let folder = SpeechFeature::reading_engine_folder().context("no library here")?;
        let engine = state.join("speech/engine").join(folder);
        let koffi = engine.join("node_modules/koffi");
        std::fs::create_dir_all(&koffi)?;
        std::fs::write(koffi.join("package.json"), r#"{"main":"index.js"}"#)?;
        std::fs::write(koffi.join("index.js"), include_str!("audio_binding.js"))?;
        std::fs::create_dir_all(engine.join("libs"))?;
        let library = if cfg!(target_os = "macos") {
            "libs/libaudiocpp.0.1.0.dylib"
        } else {
            "libs/libaudiocpp.so.0.1.0"
        };
        std::fs::write(engine.join(library), "not a library")?;
        let listed = [
            "made-up",
            "node_modules/koffi/package.json",
            "node_modules/koffi/index.js",
            library,
        ];
        std::fs::write(engine.join(".talia-complete"), listed.join("\n"))?;
        let models = state.join("speech/models");
        std::fs::create_dir_all(&models)?;
        Ok(Self {
            server,
            clock,
            engine,
            models,
            written,
        })
    }

    fn install(&self, id: &str) -> anyhow::Result<()> {
        for (_, name, bytes) in self.written.iter().filter(|(model, ..)| model == id) {
            std::fs::write(self.models.join(name), bytes)?;
        }
        Ok(())
    }

    fn install_voices(&self) -> anyhow::Result<()> {
        for (id, ..) in &self.written {
            if id != "word-timing" {
                self.install(id)?;
            }
        }
        Ok(())
    }

    async fn post(&self, path: &str, body: Value) -> anyhow::Result<(u16, Value)> {
        let path = format!("/api/voice/synthesis/{path}");
        call(&self.server, "POST", &path, "full", Some(body)).await
    }

    /// Starts reading and answers with the stream's token, or the refusal.
    async fn start(&self, read: &Value) -> anyhow::Result<Result<String, Value>> {
        let (status, body) = self.post("local/stream", read.clone()).await?;
        if status == 200 {
            let token = body["token"].as_str().context("no token")?;
            return Ok(Ok(token.to_owned()));
        }
        assert_eq!(status, 422, "{body}");
        assert_eq!(body["provider"], "local", "{body}");
        Ok(Err(body["reason"].clone()))
    }

    /// All the words and levels of a reading, once they are timed.
    async fn timings(&self, token: &str) -> anyhow::Result<Value> {
        let (mut words, mut levels) = (Vec::new(), Vec::new());
        loop {
            let ask = json!({ "token": token, "after": words.len(), "levelsAfter": levels.len() });
            let (status, mut body) = self.post("timings", ask).await?;
            assert_eq!(status, 200, "{body}");
            words.extend(body["words"].as_array().cloned().unwrap_or_default());
            levels.extend(body["levels"].as_array().cloned().unwrap_or_default());
            if body["done"] == true {
                body["words"] = words.into();
                body["levels"] = levels.into();
                return Ok(body);
            }
        }
    }

    /// The calls the engine got since `seen`.
    fn calls(&self, role: &str, seen: &mut usize) -> anyhow::Result<Vec<Value>> {
        let path = self.engine.join(format!("{role}.log"));
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let fresh = text.lines().skip(*seen).map(serde_json::from_str::<Value>);
        let fresh = fresh.collect::<Result<Vec<_>, _>>()?;
        *seen += fresh.len();
        Ok(fresh)
    }

    fn read(model: &str, text: &str) -> Value {
        json!({ "model": model, "text": text, "voice": "", "speed": 1, "language": "auto" })
    }
}

fn number(value: &Value) -> f64 {
    value.as_f64().unwrap_or(f64::NAN)
}

/// Compares one reading with upstream's. Times differ by the two encoders'
/// delay; a reading from a word is also cut at a frame, which differs more.
fn compare(name: &str, ours: &Value, theirs: &Value, rate: f64, cut: bool) {
    let shift = (LAME_DELAY - DELAY) / rate;
    let (words, expected) = (&ours["words"], &theirs["words"]);
    let count = |value: &Value| value.as_array().map_or(0, Vec::len);
    assert_eq!(count(words), count(expected), "{name}: {words} {expected}");
    for (word, expected) in words
        .as_array()
        .into_iter()
        .flatten()
        .zip(expected.as_array().into_iter().flatten())
    {
        assert_eq!(word["start"], expected["start"], "{name}");
        assert_eq!(word["end"], expected["end"], "{name}");
        for key in ["startSeconds", "endSeconds"] {
            let off = number(&word[key]) - number(&expected[key]) + shift;
            let room = if cut { 0.06 } else { 0.001 };
            assert!(off.abs() <= room, "{name} {key}: {word} {expected}");
        }
    }
    if !cut {
        let (levels, expected) = (&ours["levels"], &theirs["levels"]);
        assert_eq!(count(levels), count(expected), "{name}");
        for (level, expected) in levels
            .as_array()
            .into_iter()
            .flatten()
            .zip(expected.as_array().into_iter().flatten())
        {
            assert_eq!(level["level"], expected["level"], "{name}");
            let off = number(&level["seconds"]) - number(&expected["seconds"]) + shift;
            assert!(off.abs() <= 0.0015, "{name}: {level} {expected}");
        }
    }
    let off = number(&ours["durationSeconds"]) - number(&theirs["durationSeconds"]);
    assert!(off.abs() < 0.15, "{name}: {off}");
}

/// What was recorded on Linux, where the graphics card is reached through
/// Vulkan: a Mac's is reached through Metal.
fn of_this_machine(recorded: &Value) -> anyhow::Result<Value> {
    if !cfg!(target_os = "macos") {
        return Ok(recorded.clone());
    }
    let text = recorded.to_string().replace("\"vulkan\"", "\"metal\"");
    Ok(serde_json::from_str(&text)?)
}

#[tokio::test]
async fn reads_and_times_words_as_upstream_does() -> anyhow::Result<()> {
    let (cases, recorded) = (cases()?, recorded()?);
    let setup = Setup::new()?;
    setup.install_voices()?;
    let mut expected = recorded["steps"].as_array().context("steps")?.iter();
    let (mut spoken, mut aligned) = (0, 0);
    for step in cases["steps"].as_array().context("steps")? {
        if let Some(id) = step["install"].as_str() {
            setup.install(id)?;
            continue;
        }
        let name = step["name"].as_str().context("a name")?;
        let theirs = expected.next().context("not recorded")?;
        assert_eq!(theirs["name"], name);
        let read = &step["read"];
        match setup.start(read).await? {
            Err(reason) => assert_eq!(reason, theirs["error"], "{name}"),
            Ok(token) => {
                assert_eq!(theirs.get("error"), None, "{name}");
                let ours = setup.timings(&token).await?;
                let model = read["model"].as_str().context("a model")?;
                let rate = cases["scripts"][model]["rate"].as_f64().unwrap_or(24_000.0);
                compare(name, &ours, theirs, rate, read.get("from").is_some());
                let path = format!("/api/voice/synthesis/audio?token={token}");
                let (status, kind, _, audio) = setup.server.audio(&path).await?;
                assert_eq!((status, kind.as_str()), (200, "audio/mpeg"), "{name}");
                assert!(audio.len() > 500, "{name}: {}", audio.len());
            }
        }
        // What the library was asked: texts, languages, options and voices.
        let spoke = setup.calls("speak", &mut spoken)?;
        assert_eq!(
            Value::from(spoke),
            of_this_machine(&theirs["speak"])?,
            "{name}"
        );
        let heard = setup.calls("align", &mut aligned)?;
        assert_eq!(
            Value::from(heard),
            of_this_machine(&theirs["align"])?,
            "{name}"
        );
    }
    assert!(expected.next().is_none());
    Ok(())
}

/// The lines of `log` that load a model.
fn loads(log: &[Value]) -> usize {
    log.iter().filter(|call| call[0] == "load").count()
}

#[tokio::test]
async fn a_model_stays_loaded_until_it_has_idled_or_is_removed() -> anyhow::Result<()> {
    let setup = Setup::new()?;
    setup.install_voices()?;
    let mut seen = 0;

    // Loaded ahead of reading, once.
    let prepare = json!({ "model": "kokoro-82m" });
    for _ in 0..2 {
        let (status, _) = setup.post("local/prepare", prepare.clone()).await?;
        assert_eq!(status, 204);
    }
    assert_eq!(loads(&setup.calls("speak", &mut seen)?), 1);
    let read = Setup::read("kokoro-82m", "Hello.");
    let token = setup.start(&read).await?;
    setup
        .timings(&token.map_err(|reason| anyhow::anyhow!("{reason}"))?)
        .await?;
    assert_eq!(loads(&setup.calls("speak", &mut seen)?), 0);

    // Ten minutes without use end its process. The timers of the finished
    // reading go by first.
    for _ in 0..12 {
        setup.clock.advance(Duration::from_secs(60)).await;
    }
    assert!(setup.start(&read).await?.is_ok());
    assert_eq!(loads(&setup.calls("speak", &mut seen)?), 1);

    // Removed, it is let go and no longer reads.
    let (status, body) = setup
        .post("local/models/remove", json!({ "modelId": "kokoro-82m" }))
        .await?;
    assert_eq!(status, 200, "{body}");
    assert_eq!(setup.start(&read).await?, Err("missing-model".into()));
    Ok(())
}

/// A reading nobody takes stops, and the model that made it goes on to the
/// next. (The endless one keeps a thread busy, so the clock needs another.)
#[tokio::test(flavor = "multi_thread")]
async fn an_abandoned_reading_is_cancelled_and_the_model_kept() -> anyhow::Result<()> {
    let setup = Setup::new()?;
    setup.install_voices()?;
    let mut seen = 0;
    let endless = Setup::read("kokoro-82m", "Talk forever.");
    assert!(setup.start(&endless).await?.is_ok());

    // One model reads one text at a time.
    let next = Setup::read("kokoro-82m", "Then this.");
    let waiting = setup.start(&next);
    tokio::pin!(waiting);
    tokio::select! {
        biased;
        early = &mut waiting => anyhow::bail!("read at once: {early:?}"),
        () = tokio::task::yield_now() => {}
    }
    // Nobody opened the first one: after half a minute it is dropped.
    let token = loop {
        tokio::select! {
            biased;
            token = &mut waiting => break token?,
            () = setup.clock.advance(Duration::from_secs(31)) => tokio::task::yield_now().await,
        }
    };
    assert!(token.is_ok(), "{token:?}");
    let log = setup.calls("speak", &mut seen)?;
    assert_eq!(loads(&log), 1, "{log:?}");
    Ok(())
}

/// The aligner, given up while it works, is ended: it could not answer again.
#[tokio::test(flavor = "multi_thread")]
async fn a_reading_given_up_while_its_words_are_timed_ends_the_aligner() -> anyhow::Result<()> {
    let setup = Setup::new()?;
    setup.install_voices()?;
    setup.install("word-timing")?;
    let read = Setup::read("kokoro-82m", "Stall here.");
    assert!(setup.start(&read).await?.is_ok());
    let file = setup.engine.join("align.pid");
    let mut process = String::new();
    for _ in 0..10_000_000 {
        process = std::fs::read_to_string(&file).unwrap_or_default();
        if !process.is_empty() {
            break;
        }
        tokio::task::yield_now().await;
    }
    anyhow::ensure!(!process.is_empty(), "nothing was timed");
    // Nobody opened the reading: after half a minute it is dropped.
    setup.clock.advance(Duration::from_secs(31)).await;
    until_gone(&process).await
}

/// The library and `koffi` come from the engine's folder alone: with a file of
/// it gone, nothing of it is run.
#[tokio::test]
async fn nothing_outside_the_engines_folder_is_loaded() -> anyhow::Result<()> {
    let setup = Setup::new()?;
    setup.install_voices()?;
    // Where Node.js would look next for a package called `koffi`.
    let outside = setup.server.home.path().join("userdata/node_modules/koffi");
    std::fs::create_dir_all(&outside)?;
    std::fs::write(outside.join("package.json"), r#"{"main":"index.js"}"#)?;
    std::fs::write(outside.join("index.js"), include_str!("audio_binding.js"))?;
    std::fs::remove_file(setup.engine.join("node_modules/koffi/index.js"))?;
    let read = Setup::read("kokoro-82m", "Hello.");
    assert_eq!(setup.start(&read).await?, Err("missing-model".into()));
    assert!(!setup.engine.join("speak.log").exists());
    Ok(())
}
