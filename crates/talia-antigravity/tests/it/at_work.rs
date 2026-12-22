//! Against `tests/fixtures/at-work.json`: who upstream's own functions find
//! still at work in each set of `agy`'s files.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use talia_antigravity::at_work::detached_children;

fn bytes(content: &Value) -> Vec<u8> {
    if let Some(text) = content.as_str() {
        return text.as_bytes().to_vec();
    }
    if let Some(coded) = content["base64"].as_str() {
        return STANDARD.decode(coded).unwrap();
    }
    let mut bytes = content["head"].as_str().unwrap().as_bytes().to_vec();
    let pad = usize::try_from(content["pad"].as_u64().unwrap()).unwrap();
    bytes.resize(bytes.len() + pad, b' ');
    bytes
}

/// What a case has below `antigravity-acp/brain`.
pub fn lay(profile: &Path, case: &Value) {
    let brain = profile.join("antigravity-acp/brain");
    fs::create_dir_all(&brain).unwrap();
    let at = |name: &str| {
        let file = brain.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        file
    };
    for (name, content) in case["files"].as_object().unwrap() {
        fs::write(at(name), bytes(content)).unwrap();
    }
    for folder in case["folders"].as_array().into_iter().flatten() {
        fs::create_dir_all(brain.join(folder.as_str().unwrap())).unwrap();
    }
    for (name, target) in case["links"].as_object().into_iter().flatten() {
        symlink(brain.join(target.as_str().unwrap()), at(name)).unwrap();
    }
}

#[test]
fn the_same_children_are_at_work_as_upstream_finds() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("../fixtures/at-work.json")).unwrap();
    let mut wrong = Vec::new();
    for case in &cases {
        let folder = tempfile::tempdir().unwrap();
        let profile = folder.path().canonicalize().unwrap();
        lay(&profile, case);
        let children = detached_children(&profile, case["root"].as_str().unwrap());
        let children: Vec<Value> = children
            .into_iter()
            .map(|child| {
                json!({
                    "nativeTaskId": child.task,
                    "childSessionId": child.session,
                    "title": child.title,
                    "prompt": child.prompt,
                    "parked": child.parked,
                })
            })
            .collect();
        if Value::Array(children.clone()) != case["children"] {
            wrong.push(format!(
                "{}: {} instead of {}",
                case["name"],
                Value::Array(children),
                case["children"]
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
