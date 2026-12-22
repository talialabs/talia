//! The model manifest: when it is downloaded, what is taken of it and what is
//! kept, compared with `tests/fixtures/manifest.json`. Nothing here reaches
//! past this machine.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_claude::ClaudeModels;
use talia_claude::catalog::{Listed, undecorated, without_window};
use talia_claude::manifest::decode;
use talia_claude::models::Place;
use talia_claude::online::{MAX_BYTES, ManifestSource, Nobody, Online, URL};
use talia_prims::{DateTimeUtc, ManualClock};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

const BUNDLED: &str = include_str!("../../data/model-manifest.json");
const MINUTE: i64 = 60_000;

fn fixture() -> Value {
    serde_json::from_str(include_str!("../fixtures/manifest.json")).unwrap()
}

/// A manifest written out, or this build's with the recording's changes.
fn manifest_text(made: &Value) -> String {
    if let Some(value) = made.get("value") {
        return value.to_string();
    }
    let mut out: Value = serde_json::from_str(BUNDLED).unwrap();
    for edit in made["edits"].as_array().unwrap() {
        let operation = edit[0].as_str().unwrap();
        let (parent, last) = edit[1].as_str().unwrap().rsplit_once('/').unwrap();
        let at = out.pointer_mut(parent).unwrap();
        let place = |items: &Vec<Value>| last.parse::<usize>().ok().filter(|i| *i < items.len());
        match (operation, at) {
            ("set", Value::Object(map)) => {
                map.insert(last.to_owned(), edit[2].clone());
            }
            ("set", Value::Array(items)) => {
                let at = place(items).unwrap();
                items[at] = edit[2].clone();
            }
            ("push", at) => at[last].as_array_mut().unwrap().push(edit[2].clone()),
            ("remove", Value::Array(items)) => {
                let at = place(items).unwrap();
                items.remove(at);
            }
            ("remove", Value::Object(map)) => {
                map.shift_remove(last);
            }
            other => panic!("no such edit: {other:?}"),
        }
    }
    out.to_string()
}

/// Answers what a step says, and counts who asks.
#[derive(Default)]
struct Source {
    body: Mutex<Option<String>>,
    hangs: AtomicBool,
    fetches: AtomicUsize,
}

#[async_trait]
impl ManifestSource for Source {
    async fn fetch(&self) -> Option<Vec<u8>> {
        self.fetches.fetch_add(1, Ordering::SeqCst);
        if self.hangs.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        self.body.lock().unwrap().clone().map(String::into_bytes)
    }
}

impl Source {
    fn answer(&self, answer: &Value, manifests: &Value) {
        let body = match answer["kind"].as_str() {
            Some("manifest") => {
                let name = answer["name"].as_str().unwrap();
                Some(manifest_text(&manifests[name]))
            }
            Some("text") => Some(answer["text"].as_str().unwrap().to_owned()),
            // Upstream's client fails on any other status than a success.
            Some("status") => (answer["status"] == 204).then(String::new),
            _ => None,
        };
        *self.body.lock().unwrap() = body;
        self.hangs.store(answer["kind"] == "hang", Ordering::SeqCst);
    }
}

/// The models as the recording writes upstream's.
fn offered(listed: &[Listed], now: i64) -> Value {
    let models = listed.iter().map(|model| {
        let runtime = &model.runtime;
        let mut written = Map::new();
        if !runtime.effort_map.is_empty() {
            written.insert("effortMap".into(), json!(runtime.effort_map));
        }
        if !runtime.model_suffixes.is_empty() {
            written.insert("modelSuffixes".into(), json!(runtime.model_suffixes));
        }
        if !runtime.context_window_tokens.is_empty() {
            let windows = json!(runtime.context_window_tokens);
            written.insert("contextWindowTokens".into(), windows);
        }
        if let Some(tokens) = runtime.fixed_context_window_tokens {
            written.insert("fixedContextWindowTokens".into(), tokens.into());
        }
        let mut versions = Map::new();
        if let Some(min) = &model.min_version {
            versions.insert("minVersion".into(), min.as_str().into());
        }
        if let Some(max) = &model.max_version_exclusive {
            versions.insert("maxVersionExclusive".into(), max.as_str().into());
        }
        json!({
            "model": model.server_model(now),
            "runtime": written,
            "compatibility": versions,
        })
    });
    models.collect()
}

/// Runs one recorded scenario, and says where talia does otherwise.
async fn replay(recorded: &Value, scenario: &Value, wrong: &mut String) {
    let start = recorded["start"].as_i64().unwrap();
    let manifests = &recorded["manifests"];
    let name = scenario["name"].as_str().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let cache = folder.path().join("model-manifest.json");
    if let Some(text) = scenario["cacheText"].as_str() {
        std::fs::write(&cache, text).unwrap();
    }
    if let Some(saved) = scenario["cache"].as_object() {
        let mut saved = saved.clone();
        let manifest = saved["manifest"].as_str().unwrap().to_owned();
        let manifest = manifest_text(&manifests[manifest.as_str()]);
        saved.insert("manifest".into(), serde_json::from_str(&manifest).unwrap());
        std::fs::write(&cache, Value::Object(saved).to_string()).unwrap();
    }

    let clock = Arc::new(ManualClock::at(start));
    let source = Arc::new(Source::default());
    let checks = scenario["checks"].as_bool().unwrap_or(true);
    let place = {
        let (clock, cache) = (Arc::clone(&clock), cache.clone());
        move || Place {
            cache: Some(cache.clone()),
            clock: Arc::clone(&clock) as _,
            checks: Box::new(move || checks),
        }
    };
    let asked = Arc::clone(&source) as Arc<dyn ManifestSource>;
    let models = Arc::new(ClaudeModels::new(asked, place));

    for (at, step) in scenario["steps"].as_array().unwrap().iter().enumerate() {
        let now = start + step["at"].as_i64().unwrap() * MINUTE;
        clock.set_millis(now).await;
        source.answer(&step["answer"], manifests);
        let call = step["call"].as_str().unwrap().to_owned();
        let running = Arc::clone(&models);
        let call = async move {
            match call.as_str() {
                "current" => running.manifest(),
                "refresh" => running.refresh().await,
                "force" => running.force_refresh().await,
                "onDemand" => running.refresh_on_demand().await,
                other => panic!("no such call: {other}"),
            }
        };
        let manifest = if step["answer"]["kind"] == "hang" {
            let call = tokio::spawn(call);
            clock.advance(Duration::from_secs(10)).await;
            assert!(call.is_finished(), "{name}: the download has a deadline");
            call.await.unwrap()
        } else {
            call.await
        };

        let kept = match std::fs::read(&cache) {
            Err(_) => Value::Null,
            Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
                Err(_) => "unreadable".into(),
                Ok(saved) => {
                    json!([saved["fetchedAtMs"], saved["manifest"]["updatedAt"]])
                }
            },
        };
        let catalog = usize::try_from(step["catalog"].as_u64().unwrap()).unwrap();
        let mut theirs = recorded["catalogs"][catalog].clone();
        for model in theirs.as_array_mut().unwrap() {
            let runtime = model["runtime"].as_object_mut().unwrap();
            runtime.retain(|_, value| value.as_object().is_none_or(|map| !map.is_empty()));
        }
        let ours = offered(manifest.listed(), now);
        let expected = json!([step["updatedAt"], step["fetches"], step["cache"]]);
        let fetches = source.fetches.load(Ordering::SeqCst);
        let actual = json!([manifest.updated_at, fetches, kept]);
        if actual != expected {
            *wrong += &format!("{name} step {at}: ours {actual}, upstream {expected}\n");
        }
        if ours != theirs {
            let differs = ours
                .as_array()
                .unwrap()
                .iter()
                .zip(theirs.as_array().unwrap())
                .find(|(ours, theirs)| ours != theirs);
            *wrong += &format!("{name} step {at}: the models differ: {differs:?}\n");
        }
    }
    for url in scenario["urls"].as_array().unwrap() {
        assert_eq!(url, URL);
    }
}

#[tokio::test]
async fn the_manifest_is_downloaded_taken_and_kept_as_upstream_does_it() {
    let recorded = fixture();
    let scenarios = recorded["scenarios"].as_array().unwrap();
    assert!(scenarios.len() > 60);
    let mut wrong = String::new();
    for scenario in scenarios {
        replay(&recorded, scenario, &mut wrong).await;
    }
    assert!(wrong.is_empty(), "{wrong}");
}

/// Answers every connection with `response`, and counts them.
async fn answers(response: Vec<u8>) -> (String, Arc<AtomicUsize>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/manifest", listener.local_addr().unwrap());
    let asked = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&asked);
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            counted.fetch_add(1, Ordering::SeqCst);
            let mut request = Vec::new();
            let mut chunk = [0; 1024];
            while !request.windows(4).any(|end| end == b"\r\n\r\n") {
                let read = stream.read(&mut chunk).await.unwrap();
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..read]);
            }
            // One that has had enough closes before the end.
            let _ = stream.write_all(&response).await;
            let _ = stream.shutdown().await;
        }
    });
    (url, asked)
}

fn response(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
    let mut out = format!(
        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    out.extend_from_slice(body);
    out
}

#[tokio::test]
async fn only_a_successful_answer_of_a_bounded_size_is_read() {
    let (url, _) = answers(response("200 OK", "", b"{}")).await;
    assert_eq!(Online::new(url).fetch().await, Some(b"{}".to_vec()));

    let (url, _) = answers(response("404 Not Found", "", b"no")).await;
    assert_eq!(Online::new(url).fetch().await, None);

    let huge = vec![b' '; MAX_BYTES + 1];
    let (url, _) = answers(response("200 OK", "", &huge)).await;
    assert_eq!(Online::new(url).fetch().await, None);

    let elsewhere = "Location: /elsewhere\r\n";
    let (url, asked) = answers(response("302 Found", elsewhere, b"")).await;
    assert_eq!(Online::new(url).fetch().await, None);
    assert_eq!(asked.load(Ordering::SeqCst), 1);

    assert_eq!(Online::new("not an address").fetch().await, None);
    assert_eq!(Nobody.fetch().await, None);
}

#[tokio::test]
async fn a_turn_waits_for_the_first_check_and_not_for_ever() {
    let clock = Arc::new(ManualClock::at(0));
    let place = {
        let clock = Arc::clone(&clock);
        move || Place {
            cache: None,
            clock: Arc::clone(&clock) as _,
            checks: Box::new(|| false),
        }
    };
    let models = Arc::new(ClaudeModels::new(Arc::new(Nobody), place));
    let waiting = |instance: &'static str| {
        let models = Arc::clone(&models);
        tokio::spawn(async move { models.first_probe(instance).await })
    };

    // Nobody checks the CLIs.
    models.first_probe("claudeAgent").await;

    models.expect_probes();
    let turn = waiting("claudeAgent");
    clock.advance(Duration::from_secs(119)).await;
    assert!(!turn.is_finished());
    models.routes("claudeAgent").settle();
    turn.await.unwrap();

    let turn = waiting("claude_other");
    clock.advance(Duration::from_secs(120)).await;
    assert!(turn.is_finished());
    // Given up on once, and not waited for again.
    models.first_probe("claude_other").await;
}

#[test]
fn a_model_is_new_for_the_week_after_it_came_out() {
    let manifest = decode(&json!({
        "version": 1,
        "currentModels": {},
        "providers": {"claudeAgent": {"profiles": {}, "models": [
            {"slug": "s", "name": "S", "status": "current",
             "releasedAt": "2026-01-10T00:00:00Z"},
        ]}},
    }))
    .unwrap();
    let model = &manifest.listed()[0];
    let released = DateTimeUtc::parse("2026-01-10T00:00:00Z").unwrap().millis();
    let week = 7 * 24 * 60 * MINUTE;
    assert!(!model.is_new(released - 1));
    assert!(model.is_new(released));
    assert!(model.is_new(released + week - 1));
    assert!(!model.is_new(released + week));
}

#[test]
fn cloud_ids_lose_their_decoration() {
    let cases = [
        ("us.anthropic.claude-opus-4-6-v1:0", "claude-opus-4-6"),
        ("anthropic.claude-x-v2", "claude-x"),
        ("claude-opus-4-6@20251101", "claude-opus-4-6"),
        ("my.anthropic.thing", "thing"),
    ];
    for (id, plain) in cases {
        assert_eq!(undecorated(id), plain);
    }
    assert_eq!(without_window("opus[1m]"), "opus");
}
