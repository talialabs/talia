//! Empty and disabled answers for what the web app calls while it loads and no
//! feature answers yet (`docs/upstream/12-client-calls-and-socket-server.md`,
//! 1(b) to 1(d)).
//!
//! A feature that registers one of these methods replaces the answer here
//! without any change to this crate. Streams not listed stay open and silent.

use axum::http::{Method, StatusCode, header};
use serde_json::{Value, json};
use talia_app::{Feature, Placeholder, Registry};

/// Stands where upstream has the id of a running manager.
const NO_EPOCH: &str = "00000000-0000-0000-0000-000000000000";

const TRACES: &str = "/api/observability/v1/traces";

/// The unary answers, by method.
fn values() -> Vec<(&'static str, Value)> {
    let mut values = vec![
        ("server.reportClientActivity", Value::Null),
        ("server.refreshProviders", json!({ "providers": [] })),
        (
            "server.discoverSourceControl",
            json!({ "versionControlSystems": [], "sourceControlProviders": [] }),
        ),
        (
            "server.getProviderRuntimeModeLimits",
            json!({ "limits": [] }),
        ),
        ("preview.reportProfiles", Value::Null),
        (
            "preview.list",
            json!({ "sessions": [], "serverEpoch": NO_EPOCH, "revision": 0 }),
        ),
        (
            "issueTrackers.list",
            json!({ "trackers": [], "accounts": [], "bindings": {}, "accountBindings": {} }),
        ),
        (
            "issues.list",
            json!({
                "viewers": {}, "trackers": [], "entries": [], "errors": [],
                "nextCursors": {}, "scopes": [],
            }),
        ),
        ("peerLinks.list", json!({ "links": [] })),
        ("peerLinks.names", json!({ "links": [] })),
        (
            "mcpGateway.servers",
            json!({ "enabled": false, "servers": [] }),
        ),
        ("tools.agentMcpServers", json!({ "servers": [] })),
        (
            "projects.searchContents",
            json!({ "matches": [], "truncated": false }),
        ),
        (
            "orchestration.getArchivedShellSnapshot",
            json!({ "schemaVersion": 2, "snapshotSequence": 0, "projects": [], "threads": [] }),
        ),
        (
            "orchestration.getOlderSettledThreads",
            json!({ "snapshotSequence": 0, "threads": [], "counts": [] }),
        ),
        ("orchestration.searchThreads", json!({ "matches": [] })),
        ("orchestration.getThreadTitles", json!({})),
    ];
    // The contract decodes its own defaults, so this is always there (tested).
    if let Ok(settings) = talia_config::default_settings() {
        values.push(("server.getSettings", settings));
    }
    values
}

/// What each stream says before it falls silent.
fn streams() -> [(&'static str, Value); 5] {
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
        ("subscribeProjectClones", json!([[]])),
        (
            "subscribeTerminalMetadata",
            json!([{ "type": "snapshot", "terminals": [], "managerId": NO_EPOCH }]),
        ),
        (
            "scheduledTasks.subscribe",
            json!([{ "tasks": [], "timeZone": "UTC" }]),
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
