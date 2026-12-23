//! The entry each instance keeps for the next start of the server, against
//! what upstream shows and keeps (`fixtures/status-cache.json`, made by
//! `oracle/status-cache.mjs`).

use std::sync::Arc;

use serde_json::{Value, json};
use talia_prims::ManualClock;
use talia_providers::{Timeouts, cache};

use crate::machine::{self, Machine};

#[test]
fn what_a_restart_shows_is_upstreams() {
    let recorded = machine::read("status-cache.json");
    for case in recorded["shown"].as_array().unwrap() {
        let shown = cache::hydrated(&case["cached"], case["fresh"].clone());
        assert_eq!(shown, case["shown"], "{}", case["name"]);
    }
}

fn claude(list: &[Value]) -> Value {
    let found = list.iter().find(|it| it["instanceId"] == "claudeAgent");
    found.expect("the default instance").clone()
}

#[tokio::test]
async fn an_instance_starts_from_what_it_showed_last() {
    let machine = Machine::new();
    let folder = tempfile::tempdir().unwrap();
    let start = |now: i64| {
        let providers = machine.providers(&Arc::new(ManualClock::at(now)), Timeouts::default());
        providers.keep_in(folder.path().to_path_buf());
        providers
    };

    // Nothing is kept yet.
    let first = start(1_000);
    assert_eq!(claude(&first.current())["installed"], json!(false));
    first.refresh(Some("claudeAgent")).await;
    let checked = claude(&first.current());
    assert_eq!(checked["status"], "ready", "{checked}");

    let file = folder.path().join("claudeAgent.json");
    let kept = std::fs::read_to_string(&file).unwrap();
    assert!(
        kept.starts_with("{\n  \"") && kept.ends_with("\n}\n"),
        "{kept}"
    );

    // After a restart, before any check.
    let shown = claude(&start(2_000).current());
    for key in ["installed", "version", "status", "auth", "checkedAt"] {
        assert_eq!(shown[key], checked[key], "{key}");
    }

    // A file that does not read is no entry.
    std::fs::write(&file, "{").unwrap();
    assert_eq!(claude(&start(3_000).current())["installed"], json!(false));
}
