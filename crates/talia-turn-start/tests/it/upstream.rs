//! Every recorded scenario does the same calls and writes as upstream did.
//! tests/upstream/record.sh records them again.

use serde_json::Value;

use crate::world::{Scenario, World};

/// The first places where two values differ, instead of two large documents.
fn differences(path: &str, ours: &Value, theirs: &Value, found: &mut Vec<String>) {
    match (ours, theirs) {
        (Value::Object(a), Value::Object(b)) => {
            let mut keys: Vec<_> = a.keys().chain(b.keys()).collect();
            keys.sort();
            keys.dedup();
            for key in keys {
                match (a.get(key), b.get(key)) {
                    (Some(a), Some(b)) => differences(&format!("{path}.{key}"), a, b, found),
                    (a, b) => found.push(format!("{path}.{key}: ours {a:?}, upstream {b:?}")),
                }
            }
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
            for (index, (a, b)) in a.iter().zip(b).enumerate() {
                differences(&format!("{path}[{index}]"), a, b, found);
            }
        }
        _ if ours == theirs => {}
        // talia's names are a few letters shorter or longer. The text itself is
        // compared where it is stored.
        (Value::Number(a), Value::Number(b))
            if path.ends_with(".inlineContextLength")
                && a.as_i64()
                    .zip(b.as_i64())
                    .is_some_and(|(a, b)| (a - b).abs() <= 12) => {}
        _ => found.push(format!("{path}: ours {ours}, upstream {theirs}")),
    }
}

#[tokio::test]
async fn does_what_upstream_does() {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/upstream/recorded");
    let mut found = Vec::new();
    let mut names: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    names.sort();
    assert!(names.len() >= 85, "the recordings are missing");
    for file in names {
        let name = file.file_stem().unwrap().to_str().unwrap().to_owned();
        let scenario = Scenario::read(&std::fs::read_to_string(&file).unwrap());
        let theirs = scenario.upstream.clone();
        let ours = World::new(scenario).play().await;
        differences(&name, &ours, &theirs, &mut found);
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}
