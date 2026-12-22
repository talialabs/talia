//! Empty and disabled answers for what the web app calls while it loads, and
//! refusals with a sentence for what it asks to do, where no feature
//! answers yet (`docs/upstream/12-client-calls-and-socket-server.md`,
//! 1(b) to 1(d)).
//!
//! A feature that registers one of these methods replaces the answer here
//! without any change to this crate. Streams not listed stay open and silent.

use axum::http::{Method, StatusCode, header};
use serde_json::{Value, json};
use talia_app::{Answer, Feature, Placeholder, Registry, RpcError};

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
        // "Star us" is upstream's own wish, and the button behind it is not built.
        ("sourceControl.starred", json!(true)),
        // No worktree spans several repositories here, and none is made with the
        // commands of a `t3.json`: this hides the settings to approve those.
        ("workspace.taskFolder", json!({ "taskFolder": null })),
        ("workspace.layoutCommands", json!({ "commands": [] })),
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

/// What the user asked for and talia cannot do: a sentence that says what to do
/// instead, rather than a defect about a method.
fn refuse(refusal: impl Fn() -> RpcError + Send + Sync + 'static) -> Placeholder {
    Placeholder::AnswerWith(Answer::new(move |_| Err(refusal())))
}

/// `agentSessions.import`. None of the method's errors carries a sentence, and
/// the welcome page shows its own: "Could not import thread history."
fn no_history_import() -> RpcError {
    RpcError::Die(
        "This server cannot import history from an agent's own files yet. Threads kept by \
         T3 Code come over with `talia import`."
            .to_owned(),
    )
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
        app.placeholder("agentSessions.import", refuse(no_history_import));
        app.http(Method::POST, TRACES, axum::routing::post(drop_traces));
    }
}
