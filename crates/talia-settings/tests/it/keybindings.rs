//! Starts, changes and outside edits against what upstream does with the same
//! state folders (`record-keybindings.mjs`).

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt as _;
use futures_util::stream::BoxStream;
use serde_json::{Map, Value, json};
use talia_app::{ConfigPart, RpcError, RpcRequest};

use crate::reader::Started;

const RECORDED: &str = include_str!("../upstream/keybindings.json");

struct Recorded {
    rules: Vec<Value>,
    chunks: Vec<Value>,
    cases: Vec<Value>,
}

fn list(value: &Value) -> Vec<Value> {
    value.as_array().unwrap().clone()
}

impl Recorded {
    fn read() -> Self {
        let recorded = talia_json::parse(RECORDED).unwrap();
        Self {
            rules: list(&recorded["rules"]),
            chunks: list(&recorded["chunks"]),
            cases: list(&recorded["cases"]),
        }
    }

    fn at<'a>(table: &'a [Value], id: &Value) -> &'a Value {
        &table[usize::try_from(id.as_u64().unwrap()).unwrap()]
    }

    /// A file's text, from the numbers of its pieces.
    fn text(&self, pieces: &Value) -> Option<String> {
        let pieces = pieces.as_array()?;
        let texts: Vec<&str> = pieces
            .iter()
            .map(|id| Self::at(&self.chunks, id).as_str().unwrap())
            .collect();
        Some(texts.join("\n  }"))
    }

    /// An object with its `keybindings` written out.
    fn expanded(&self, state: &Value) -> Value {
        let mut state = state.clone();
        if let Some(ids) = state.get("keybindings").map(list) {
            let rules = ids.iter().map(|id| Self::at(&self.rules, id).clone());
            state["keybindings"] = rules.collect();
        }
        state
    }
}

fn written(value: &Value) -> String {
    talia_json::stringify(value)
}

fn read(path: &Path) -> Option<String> {
    path.is_file().then(|| fs::read_to_string(path).unwrap())
}

fn put(path: &Path, text: Option<String>) {
    match text {
        Some(text) => {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        None => fs::remove_file(path).unwrap(),
    }
}

/// The part of the config item that holds the keybindings, with what it holds.
fn part(started: &Started) -> (Arc<dyn ConfigPart>, Map<String, Value>) {
    let session = RpcRequest::local("", Value::Null).session;
    let parts = started.parts();
    parts
        .into_iter()
        .map(|part| {
            let current = part.current(&session, &json!({}));
            (part, current)
        })
        .find(|(_, current)| current.contains_key("keybindings"))
        .unwrap()
}

/// The payloads of the next `count` changes, and none after them.
async fn told(events: &mut BoxStream<'static, Value>, count: usize, name: &str) -> Vec<Value> {
    let mut told = Vec::new();
    for _ in 0..count {
        let event = tokio::time::timeout(Duration::from_secs(30), events.next())
            .await
            .unwrap_or_else(|_| panic!("{name}: a change was not told"))
            .unwrap();
        assert_eq!(event["type"], "keybindingsUpdated");
        told.push(event["payload"].clone());
    }
    let more = tokio::time::timeout(Duration::from_secs(10), events.next()).await;
    assert!(more.is_err(), "{name}: told too much: {more:?}");
    told
}

async fn run(recorded: &Recorded, case: &Value) {
    let name = case["name"].as_str().unwrap();
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let config = state.join("keybindings.json");
    for (file, pieces) in case["files"].as_object().unwrap() {
        if let Some(text) = recorded.text(pieces) {
            put(&state.join(file), Some(text));
        }
    }

    // Also when upstream's keybindings failed to start: the server does not.
    let started = Started::new(state).await;

    for file in ["keybindings.json", "keybindings-migrations"] {
        let expected = recorded.text(&case["after"][file]);
        assert_eq!(read(&state.join(file)), expected, "{name}: {file} at start");
    }
    let (part, current) = part(&started);
    assert_eq!(
        written(&Value::Object(current)),
        written(&recorded.expanded(&case["state"])),
        "{name}: state at start"
    );
    let session = RpcRequest::local("", Value::Null).session;
    let mut events = part.events(&session, &json!({}));

    for (index, step) in case["steps"].as_array().unwrap().iter().enumerate() {
        let name = format!("{name}, step {index}");
        let action = &step["action"];
        if let Some(method) = action["method"].as_str() {
            let answer = match started.call(method, action["payload"].clone()).await {
                Ok(result) => json!({ "result": result }),
                Err(RpcError::Fail(error)) => json!({ "error": error }),
                Err(RpcError::Die(defect)) => json!({ "defect": defect }),
                Err(RpcError::Interrupted) => json!({ "interrupted": true }),
            };
            let expected = if let Some(result) = step.get("result") {
                json!({ "result": recorded.expanded(result) })
            } else if let Some(error) = step.get("error") {
                let base = written(error).replace("<base>/userdata", state.to_str().unwrap());
                json!({ "error": talia_json::parse(&base).unwrap() })
            } else {
                json!({ "defect": step["defect"] })
            };
            assert_eq!(written(&answer), written(&expected), "{name}: answer");
        } else {
            put(&config, recorded.text(&action["write"]));
        }
        let expected = list(&step["events"]);
        let told = told(&mut events, expected.len(), &name).await;
        for (told, expected) in told.iter().zip(&expected) {
            assert_eq!(
                written(told),
                written(&recorded.expanded(expected)),
                "{name}: event"
            );
        }
        assert_eq!(read(&config), recorded.text(&step["file"]), "{name}: file");
    }
}

#[tokio::test(start_paused = true)]
async fn keeps_the_keybindings_as_upstream_does() {
    let recorded = Recorded::read();
    assert!(recorded.cases.len() >= 25);
    for case in &recorded.cases {
        run(&recorded, case).await;
    }
}

/// `KeybindingsConfigError`: a file that cannot be read gives no config, not the
/// defaults.
#[tokio::test]
async fn a_file_that_cannot_be_read_refuses_the_config() {
    let state = tempfile::tempdir().unwrap();
    let config = state.path().join("keybindings.json");
    fs::create_dir(&config).unwrap();
    let started = Started::new(state.path()).await;
    let (part, _) = part(&started);
    let session = RpcRequest::local("", Value::Null).session;
    let Some(RpcError::Fail(error)) = part.refusal(&session, &json!({})) else {
        panic!("the config is given")
    };
    assert_eq!(error["_tag"], "KeybindingsConfigParseError");
    assert_eq!(error["detail"], "failed to read keybindings config");
    assert_eq!(error["configPath"], config.to_str().unwrap());
    assert!(
        part.refusal(&session, &json!({ "omitKeybindings": true }))
            .is_none()
    );

    // Read again once it is a file.
    fs::remove_dir(&config).unwrap();
    fs::write(&config, "[]").unwrap();
    assert!(part.refusal(&session, &json!({})).is_none());
}
