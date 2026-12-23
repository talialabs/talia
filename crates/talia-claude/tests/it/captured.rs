//! What a captured window says of itself, against what upstream's own code
//! sends (`tests/oracle/captured.mjs`).

use std::path::Path;

use serde_json::Value;
use talia_claude::prompt::{text_with_attachments, with_images};
use talia_contracts::ChatAttachment;

/// The fixture's `{{c*n}}` written out.
fn long(text: &str) -> String {
    let mut parts = text.split("{{");
    let mut said = parts.next().unwrap().to_owned();
    for part in parts {
        let (run, rest) = part.split_once("}}").unwrap();
        let (c, times) = run.rsplit_once('*').unwrap();
        said.push_str(&c.repeat(times.parse().unwrap()));
        said.push_str(rest);
    }
    said
}

fn written_out(value: &Value) -> Value {
    match value {
        Value::String(text) => long(text).into(),
        Value::Array(items) => items.iter().map(written_out).collect(),
        Value::Object(members) => members
            .iter()
            .map(|(name, value)| (name.clone(), written_out(value)))
            .collect::<serde_json::Map<_, _>>()
            .into(),
        other => other.clone(),
    }
}

#[test]
fn a_captured_window_is_told_as_upstream_tells_it() {
    let cases: Value = serde_json::from_str(include_str!("../fixtures/captured.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let case = written_out(case);
        let name = case["name"].as_str().unwrap();
        let text = case["text"].as_str().unwrap();
        let attachments: Vec<ChatAttachment> =
            serde_json::from_value(case["attachments"].clone()).unwrap();
        let sent = case["sent"].as_str().unwrap();
        let said = text_with_attachments(text, &attachments, Path::new("/attachments"));
        assert_eq!(said, sent, "{name}");
    }
}

/// The agents that take pictures as data are told the same.
#[test]
fn a_captured_window_is_told_beside_pictures_too() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("one.png"), b"made up").unwrap();
    let attachments: Vec<ChatAttachment> = serde_json::from_value(serde_json::json!([{
        "type": "image", "id": "one", "name": "one.png", "mimeType": "image/png", "sizeBytes": 7,
        "source": {
            "kind": "snap-shot", "capturedAt": "2026-01-01T00:00:00.000Z",
            "appName": "Editor", "windowTitle": "notes",
        },
    }]))
    .unwrap();
    let (text, _) = with_images("look", &attachments, folder.path()).unwrap();
    assert!(
        text.contains(r#"{"appName":"Editor","windowTitle":"notes"}"#),
        "{text}"
    );
}
