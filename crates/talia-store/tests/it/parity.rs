//! What talia makes of an empty database, and of one stopped at an earlier
//! migration with rows in it, against what upstream's migrator made of the
//! same. upstream/make-fixtures.mjs recorded it.

use serde_json::Value;
use talia_store::HEAD;
use tempfile::TempDir;

use crate::ahead::{DROPPED, INDEXES};
use crate::{dump::dump, open, open_at, script};

fn assert_same(objects: &[Value], expected: &Value, actual: &Value, context: &str) {
    // What talia has of later migrations is compared in `ahead.rs`.
    let is_ahead = |object: &&Value| {
        object[1] == DROPPED || INDEXES.iter().any(|(name, _)| object[1] == *name)
    };
    let schema: Vec<&Value> = expected["schema"]
        .as_array()
        .unwrap()
        .iter()
        .map(|index| &objects[index.as_u64().unwrap() as usize])
        .filter(|object| !is_ahead(object))
        .collect();
    let actual_schema: Vec<&Value> = { actual["schema"].as_array().unwrap().iter() }
        .filter(|object| !is_ahead(object))
        .collect();
    for (position, (want, got)) in schema.iter().zip(&actual_schema).enumerate() {
        assert_eq!(got, want, "{context}: schema object {position}");
    }
    assert_eq!(actual_schema.len(), schema.len(), "{context}: schema");
    assert_eq!(actual["ledger"], expected["ledger"], "{context}: ledger");
    for part in ["tables", "search"] {
        let (want, got) = (&expected[part], &actual[part]);
        for (name, rows) in want.as_object().unwrap() {
            assert_eq!(&got[name], rows, "{context}: {part} {name}");
        }
        let names = |value: &Value| {
            value
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect::<Vec<_>>()
        };
        assert_eq!(names(got), names(want), "{context}: {part}");
    }
}

#[tokio::test]
async fn migrates_as_upstream_does() {
    let fixtures: Value = serde_json::from_str(include_str!("../fixtures/parity.json")).unwrap();
    assert_eq!(fixtures["head"], HEAD, "regenerate the fixtures");
    let objects = fixtures["objects"].as_array().unwrap();
    for case in fixtures["cases"].as_array().unwrap() {
        let at = case["at"].as_u64().unwrap() as u32;
        let directory = TempDir::new().unwrap();
        if at > 0 {
            let store = open_at(&directory, at).await.unwrap();
            script(&store, case["seed"].as_str().unwrap()).await;
            let before = dump(&store).await;
            assert_same(objects, &case["before"], &before, &format!("at {at}"));
            store.close().await;
        }
        let store = open(&directory).await;
        let after = dump(&store).await;
        assert_same(objects, &case["after"], &after, &format!("from {at}"));
        store.close().await;
    }
}
