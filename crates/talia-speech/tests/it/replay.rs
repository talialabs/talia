//! Upstream's recorded requests, in their order, against this server.

use base64::Engine as _;
use serde_json::Value;
use talia_app::{EnvironmentCapabilities, Registry};
use talia_speech::SpeechFeature;

use crate::server::Server;

const EXPECTED: &str = include_str!("../upstream/expected.json");

/// Recorded on linux-x64, whose engine for reading aloud has this size.
const RECORDED_RUNTIME: u64 = 49_079_881;

/// The engine's size where the test runs: the library (`runtime.ts`), and
/// `koffi`, which upstream ships in its own packages and this server downloads.
fn runtime() -> u64 {
    let koffi = 304_300;
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => 16_899_419 + koffi + 411_208,
        ("macos", "x86_64") => 18_015_764 + koffi + 455_879,
        ("linux", "aarch64") => 42_474_999 + koffi + 605_117,
        _ => RECORDED_RUNTIME + koffi + 608_658,
    }
}

/// A download's size with this machine's engine in it.
pub fn word_timing_size(recorded: &Value) -> Option<u64> {
    Some(recorded.as_u64()? - RECORDED_RUNTIME + runtime())
}

/// Upstream's answer as it would be on this machine.
fn here(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            // A dictation model in a list has no engine in its size.
            if fields.get("state") == Some(&Value::from("downloadable"))
                && !fields.contains_key("id")
                && let Some(size) = fields.get("size").and_then(Value::as_u64)
            {
                let size = size - RECORDED_RUNTIME + runtime();
                fields.insert("size".to_owned(), size.into());
            }
            fields.values_mut().for_each(here);
        }
        Value::Array(items) => items.iter_mut().for_each(here),
        _ => {}
    }
}

/// Upstream's steps that need a provider, which `cloud` has.
const LATER: [&str; 2] = ["synthesis openrouter", "dictation catalog"];

#[tokio::test]
async fn answers_as_upstream_where_nothing_is_installed() -> anyhow::Result<()> {
    let server = Server::new()?;
    let expected: Value = serde_json::from_str(EXPECTED)?;
    let steps = expected["steps"].as_array().map_or(&[][..], Vec::as_slice);
    let mut compared = 0;
    for step in steps {
        let name = step["name"].as_str().unwrap_or_default();
        if LATER.contains(&name) {
            continue;
        }
        let is = |flag: &str| step[flag] == true;
        let token = if is("anonymous") {
            None
        } else if is("readOnly") {
            Some("read")
        } else if is("operateOnly") {
            Some("operate")
        } else {
            Some("full")
        };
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
        let path = step["path"].as_str().unwrap_or_default();
        let (status, kind, body) = server.call(method, path, token, body).await?;
        let answer = &step["answer"];
        assert_eq!(u64::from(status), answer["status"], "{name}");
        compared += 1;
        // Who is not signed in is `talia-auth`'s to answer.
        if token.is_none() {
            continue;
        }
        let mut wanted = answer["body"].clone();
        here(&mut wanted);
        if wanted.is_string() || wanted.is_null() {
            assert_eq!(
                String::from_utf8(body)?,
                wanted.as_str().unwrap_or(""),
                "{name}"
            );
            continue;
        }
        assert_eq!(kind, "application/json", "{name}");
        let mut actual: Value = serde_json::from_slice(&body)?;
        if let Some(trace) = actual.get_mut("traceId") {
            let id = trace.as_str().unwrap_or_default();
            assert!(!id.is_empty() && !id.contains('-'), "{name}: {id}");
            *trace = "<trace>".into();
        }
        // As text, so that the order of the keys counts.
        assert_eq!(actual.to_string(), wanted.to_string(), "{name}");
    }
    assert_eq!(compared, steps.len() - LATER.len());
    Ok(())
}

#[tokio::test]
async fn a_saved_key_is_in_no_answer_and_in_no_settings_file() -> anyhow::Result<()> {
    let server = Server::new()?;
    let key = "sk-test-only-in-the-secret-file";
    let body = format!(r#"{{"key":"{key}"}}"#).into_bytes();
    let set = server
        .call(
            "POST",
            "/api/voice/cloud/xai/key",
            Some("full"),
            Some(("application/json", body)),
        )
        .await?;
    assert_eq!(set.0, 204);
    for path in [
        "/api/voice/cloud/keys",
        "/api/voice/status",
        "/api/voice/synthesis/xai/models",
    ] {
        let (status, _, answer) = server.call("GET", path, Some("full"), None).await?;
        assert_eq!(status, 200, "{path}");
        assert!(!String::from_utf8(answer)?.contains(key), "{path}");
    }
    let settings = server.home.path().join("userdata/settings.json");
    assert!(!std::fs::read_to_string(settings)?.contains(key));
    Ok(())
}

/// Without Node.js the server answers as upstream does on a machine its engines
/// do not run on, and the page says what to do about it.
#[tokio::test]
async fn says_what_to_do_without_node() -> anyhow::Result<()> {
    let without = || SpeechFeature::default().with_node("/nowhere/node");
    let server = Server::of(without(), talia_kernel::testing::env())?;
    let status = server.call("GET", "/api/voice/status", Some("full"), None);
    let (status, _, body) = status.await?;
    assert_eq!(status, 200);
    assert_eq!(
        String::from_utf8(body)?,
        r#"{"supported":false,"reason":"it needs Node.js 22 or newer: install it, or set TALIA_NODE to the program"}"#
    );
    for path in ["/api/voice/models/prepare", "/api/voice/models/unload"] {
        let (status, _, body) = server.call("POST", path, Some("full"), None).await?;
        let body: Value = serde_json::from_slice(&body)?;
        let answer = (status, body["reason"].as_str());
        assert_eq!(answer, (400, Some("speech_unavailable")), "{path}");
    }
    let mut app = Registry::new();
    app.add(&without());
    let announced = &app.slot::<EnvironmentCapabilities>().0;
    assert_eq!(announced["voiceTranscription"], false);
    Ok(())
}

/// Upstream's own answer when its rule engine fails: nothing to say but TeX.
#[tokio::test]
async fn leaves_each_formula_to_be_read_as_tex() -> anyhow::Result<()> {
    let server = Server::new()?;
    let formulas = r#"{"formulas":[{"tex":"x^2","display":false},{"tex":"y","display":true}],"language":"en"}"#;
    let body = Some(("application/json", formulas.as_bytes().to_vec()));
    let path = "/api/voice/synthesis/math";
    let (status, _, body) = server.call("POST", path, Some("full"), body).await?;
    assert_eq!(
        (status, String::from_utf8(body)?.as_str()),
        (200, r#"{"words":[null,null]}"#)
    );
    Ok(())
}
