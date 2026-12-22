//! The compact form of the config stream (`sparseSettings`): the snapshot and
//! the changes, against what upstream's functions make of the same settings.

use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt as _;
use serde_json::json;
use talia_app::{ClientSession, ConfigPart, RpcRequest};
use tokio_util::sync::CancellationToken;

use crate::reader::Started;
use crate::upstream::{expected, write_state};

/// A client with every capability, as the recordings' `current` one.
fn session() -> Arc<ClientSession> {
    let capabilities = "settingsSecretReferences,httpUsageLimitSources";
    let query = [("clientCapabilities".to_owned(), capabilities.to_owned())];
    Arc::new(ClientSession {
        query: query.into_iter().collect(),
        ..ClientSession::default()
    })
}

fn settings_part(started: &Started, session: &ClientSession) -> Arc<dyn ConfigPart> {
    let parts = started.parts().into_iter();
    let mut parts = parts.filter(|part| part.current(session, &json!({})).contains_key("settings"));
    parts.next().unwrap()
}

#[tokio::test(start_paused = true)]
async fn streams_the_settings_upstream_streams_sparsely() {
    let digest = include_str!("../../src/settings-defaults-digest").trim();
    let input = json!({ "sparseSettings": true, "settingsDefaultsDigest": digest });
    let session = session();
    let (mut snapshots, mut patches) = (0, 0);
    for (name, case) in expected() {
        // Those need the database.
        if !case["projects"].is_null() || !case["sessions"].is_null() {
            continue;
        }
        let state = tempfile::tempdir().unwrap();
        write_state(state.path(), &case["files"]);
        let started = Started::new(state.path()).await;
        let part = settings_part(&started, &session);
        assert!(
            part.compactor(&session, &json!({ "sparseSettings": true }))
                .is_none()
        );
        let mut compactor = part.compactor(&session, &input).unwrap();
        let mut events = part.events(&session, &input);
        let mut config = part.current(&session, &input);
        assert!(compactor.snapshot(&mut config));
        assert!(!config.contains_key("settings"), "{name}");
        assert_eq!(
            talia_json::stringify(&config["sparseSettings"]),
            talia_json::stringify(&case["loaded"]["sparse"]),
            "{name}: snapshot"
        );
        snapshots += 1;

        for (index, step) in case["steps"].as_array().unwrap().iter().enumerate() {
            let Some(payload) = step["action"].get("payload") else {
                break;
            };
            let request = RpcRequest {
                method: "server.updateSettings".to_owned(),
                payload: payload.clone(),
                session: session.clone(),
                cancelled: CancellationToken::new(),
            };
            let answered = started.app.rpc.call(request).await;
            assert_eq!(answered.is_ok(), !step["result"].is_null(), "{name}");
            let mut expected = step.get("patched").cloned();
            // A change is told after the write, and again when the file is seen,
            // which is within two looks of the watcher.
            while let Ok(Some(event)) =
                tokio::time::timeout(Duration::from_secs(5), events.next()).await
            {
                let event = compactor.event(event);
                assert_eq!(event["type"], "settingsPatched");
                let patch = expected.take().unwrap_or_else(|| json!({ "set": {} }));
                assert_eq!(
                    talia_json::stringify(&event["payload"]),
                    talia_json::stringify(&patch),
                    "{name} step {index}: patch"
                );
                patches += 1;
            }
            assert!(expected.is_none(), "{name} step {index}: not told");
        }
    }
    assert!(snapshots > 40 && patches > 40, "{snapshots} {patches}");
}
