//! Empty and disabled answers for what the web app calls while it loads, where
//! no feature answers yet (`docs/upstream/12-client-calls-and-socket-server.md`,
//! 1(b) to 1(d)).
//!
//! A feature that registers one of these methods replaces the answer here
//! without any change to this crate. Streams not listed stay open and silent.

use axum::http::{Method, StatusCode, header};
use serde_json::{Value, json};
use talia_app::{Feature, Placeholder, Registry};

const TRACES: &str = "/api/observability/v1/traces";

/// The unary answers, by method.
fn values() -> Vec<(&'static str, Value)> {
    let mut values = vec![
        ("server.refreshProviders", json!({ "providers": [] })),
        ("preview.reportProfiles", Value::Null),
        (
            "orchestration.getArchivedShellSnapshot",
            json!({ "schemaVersion": 2, "snapshotSequence": 0, "projects": [], "threads": [] }),
        ),
        (
            "orchestration.getOlderSettledThreads",
            json!({ "snapshotSequence": 0, "threads": [], "counts": [] }),
        ),
        ("orchestration.getThreadTitles", json!({})),
    ];
    // The contract decodes its own defaults, so this is always there (tested).
    if let Ok(settings) = talia_config::default_settings() {
        values.push(("server.getSettings", settings));
    }
    values
}

/// What each stream says before it falls silent.
fn streams() -> [(&'static str, Value); 2] {
    [
        (
            "orchestration.subscribeShell",
            json!([
                {
                    "kind": "snapshot",
                    "snapshot": {
                        "schemaVersion": 2, "snapshotSequence": 0, "threads": [],
                        "archivedThreads": [], "projects": [],
                    },
                },
                { "kind": "synchronized" },
            ]),
        ),
        (
            "subscribeAuthAccess",
            json!([{
                "version": 1, "revision": 1, "type": "snapshot",
                "payload": { "pairingLinks": [], "clientSessions": [], "connectDevices": [] },
            }]),
        ),
    ]
}

/// The web app posts its traces whether or not anything collects them.
async fn drop_traces() -> impl axum::response::IntoResponse {
    (
        StatusCode::NO_CONTENT,
        [
            (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"),
            (
                header::ACCESS_CONTROL_EXPOSE_HEADERS,
                "etag,content-range,content-encoding",
            ),
        ],
    )
}

pub struct PlaceholdersFeature;

impl Feature for PlaceholdersFeature {
    fn name(&self) -> &'static str {
        "placeholders"
    }

    fn register(&self, app: &mut Registry) {
        for (method, value) in values() {
            app.placeholder(method, Placeholder::Value(value));
        }
        for (method, items) in streams() {
            let items = items.as_array().cloned().unwrap_or_default();
            app.placeholder(method, Placeholder::ThenOpen(items));
        }
        app.http(Method::POST, TRACES, axum::routing::post(drop_traces));
    }
}
