//! Each recorded request, asked of talia over the same files.

use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use talia_app::RpcError;

use crate::sandbox::Sandbox;

#[derive(Deserialize)]
struct Recorded {
    name: String,
    payload: Value,
    exit: Value,
}

/// Long file contents are recorded as their length and hash.
fn short(value: Value) -> Value {
    match value {
        Value::String(text) if text.encode_utf16().count() > 2000 => {
            let hash: String = Sha256::digest(text.as_bytes())
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            json!({ "sha256": hash, "length": text.encode_utf16().count() })
        }
        Value::Array(items) => items.into_iter().map(short).collect(),
        Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .map(|(name, item)| (name, short(item)))
                .collect::<Map<_, _>>(),
        ),
        other => other,
    }
}

fn replace(value: &Value, from: &str, to: &str) -> Value {
    serde_json::from_str(&value.to_string().replace(from, to)).expect("still JSON")
}

/// Asks `ask` every recorded request and compares the exit, keys in order.
async fn compare<F, Fut>(tree: &str, expected: &str, ask: F)
where
    F: Fn(std::sync::Arc<talia_files::Files>, Value) -> Fut,
    Fut: Future<Output = Result<Value, RpcError>>,
{
    let sandbox = Sandbox::new(tree);
    let files = sandbox.files();
    let recorded: Vec<Recorded> = serde_json::from_str(expected).expect("recorded answers");
    let mut wrong = Vec::new();
    for case in recorded {
        let payload = replace(&case.payload, "<root>", sandbox.root_text());
        let exit = match ask(std::sync::Arc::clone(&files), payload).await {
            Ok(value) => json!({ "_tag": "Success", "value": value }),
            Err(RpcError::Fail(error)) => {
                json!({ "_tag": "Failure", "cause": [{ "_tag": "Fail", "error": error }] })
            }
            Err(other) => json!({ "defect": other.to_string() }),
        };
        let ours = short(replace(&exit, sandbox.root_text(), "<root>")).to_string();
        let theirs = case.exit.to_string();
        if ours != theirs {
            wrong.push(format!(
                "{}\n  upstream: {theirs}\n  talia:    {ours}",
                case.name
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test]
async fn reads_as_upstream_does() {
    compare(
        include_str!("../upstream/trees/read.json"),
        include_str!("../upstream/expected/read.json"),
        |files, payload| async move { files.read_file(&payload).await },
    )
    .await;
}

#[tokio::test]
async fn browses_as_upstream_does() {
    compare(
        include_str!("../upstream/trees/browse.json"),
        include_str!("../upstream/expected/browse.json"),
        |files, payload| async move { files.browse(&payload).await },
    )
    .await;
}

#[tokio::test]
async fn describes_paths_as_upstream_does() {
    compare(
        include_str!("../upstream/trees/metadata.json"),
        include_str!("../upstream/expected/metadata.json"),
        |files, payload| async move { files.get_metadata(&payload).await },
    )
    .await;
}
