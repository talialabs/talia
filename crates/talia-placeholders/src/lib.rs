//! Empty and disabled answers for what the web app calls while it loads, and
//! refusals with a sentence for what it asks to do, where no feature
//! answers yet (`docs/upstream/12-client-calls-and-socket-server.md`,
//! 1(b) to 1(d)).
//!
//! A feature that registers one of these methods replaces the answer here
//! without any change to this crate. Streams not listed stay open and silent.

use axum::http::{Method, StatusCode, header};
use serde_json::{Value, json};
use talia_app::{Feature, Items, Placeholder, Registry, Want};
use talia_kernel::SettingsReader;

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

/// The driver of an instance, and for one the settings do not name, the name
/// itself: that is what the built-in instances are called.
fn driver_of(settings: &Want<dyn SettingsReader>, instance: &str) -> String {
    settings
        .get()
        .and_then(|settings| {
            let settings = settings.current();
            let mut instances = settings.provider_instances.iter();
            let (_, entry) = instances.find(|(id, _)| id.as_str() == instance)?;
            Some(entry.driver.as_str().to_owned())
        })
        .unwrap_or_else(|| instance.to_owned())
}

/// No installation running, whichever instance is asked about. Upstream refuses
/// those it cannot install.
fn installation(settings: &Want<dyn SettingsReader>, instance: &str) -> Value {
    json!({
        "driver": driver_of(settings, instance), "operationId": null, "phase": "idle",
        "downloadedBytes": 0, "totalBytes": null, "version": null,
        "installedVersion": null, "canRemove": false, "message": null,
    })
}

/// Items for the instance a payload names.
fn per_instance(item: impl Fn(&str) -> Value + Send + Sync + 'static) -> Placeholder {
    Placeholder::ThenOpenWith(Items::new(move |payload| {
        let instance = payload["instanceId"].as_str();
        instance.map(&item).into_iter().collect()
    }))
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
        let settings = app.wants::<dyn SettingsReader>();
        app.placeholder(
            "provider.install.subscribe",
            per_instance(move |instance| installation(&settings, instance)),
        );
        app.http(Method::POST, TRACES, axum::routing::post(drop_traces));
    }
}
