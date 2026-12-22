//! Empty and disabled answers for what the web app calls while it loads, and
//! refusals with a sentence for two things it asks to do, where no feature
//! answers yet (`docs/upstream/12-client-calls-and-socket-server.md`,
//! 1(b) to 1(d)).
//!
//! A feature that registers one of these methods replaces the answer here
//! without any change to this crate. Streams not listed stay open and silent.

use std::sync::Arc;

use async_trait::async_trait;
use axum::http::{Method, StatusCode, header};
use serde_json::{Value, json};
use talia_app::{Answer, Feature, Items, Placeholder, Registry, RpcError, Want};
use talia_kernel::{
    EffectError, EffectHandler, OrchestrationRegistry as _, PendingEffect, SettingsReader,
};
use tokio_util::sync::CancellationToken;

/// Stands where upstream has the id of a running manager.
const NO_EPOCH: &str = "00000000-0000-0000-0000-000000000000";

/// Stands where upstream has the time of a scan.
const NEVER: &str = "1970-01-01T00:00:00.000Z";

const TRACES: &str = "/api/observability/v1/traces";

/// The unary answers, by method.
fn values() -> Vec<(&'static str, Value)> {
    let mut values = vec![
        ("server.reportClientActivity", Value::Null),
        ("server.refreshProviders", json!({ "providers": [] })),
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
        ("orchestration.subscribePromptSuggestion", json!([null])),
        (
            "subscribeDiscoveredLocalServers",
            json!([{ "servers": [], "scannedAt": NEVER, "configuredUrlProbing": true }]),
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

/// No sign-in running, and no way to start one: talia cannot sign in yet, so the
/// app says to do it on the machine. The empty list is what tells it that the
/// question was answered.
fn sign_in(instance: &str) -> Value {
    json!({
        "instanceId": instance, "phase": "idle", "flowId": null,
        "authorizationUrl": null, "expiresAt": null, "message": null,
        "methods": [], "interaction": null, "credentialOwner": "provider",
    })
}

/// Items for the instance a payload names.
fn per_instance(item: impl Fn(&str) -> Value + Send + Sync + 'static) -> Placeholder {
    Placeholder::ThenOpenWith(Items::new(move |payload| {
        let instance = payload["instanceId"].as_str();
        instance.map(&item).into_iter().collect()
    }))
}

/// What the user asked for and talia cannot do: a sentence that says what to do
/// instead, rather than a defect about a method.
fn refuse(refusal: impl Fn() -> RpcError + Send + Sync + 'static) -> Placeholder {
    Placeholder::AnswerWith(Answer::new(move |_| Err(refusal())))
}

/// `projectClone.start`. The app shows the message of this error of the
/// method's own schema under "Clone failed".
fn no_cloning() -> RpcError {
    RpcError::Fail(json!({
        "_tag": "OrchestrationDispatchCommandError",
        "message": "Cloning from here is not built into this server yet. Clone it with git, \
                    then add the folder.",
    }))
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

/// `server.searchAcpRegistry`, which "Add provider" asks as it opens. The app
/// shows the message where the agents of the registry would be.
fn no_registry() -> RpcError {
    RpcError::Fail(json!({
        "_tag": "AcpRegistryOperationError",
        "reason": "registry_unavailable",
        "message": "The ACP Registry is not built into this server yet.",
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

/// `preview.cleanup` closes the browser previews of a deleted thread. There are
/// none here, so there is nothing to close.
struct NoPreviews;

#[async_trait]
impl EffectHandler for NoPreviews {
    async fn execute(
        &self,
        _effect: &PendingEffect,
        _will_retry: bool,
        _cancelled: CancellationToken,
    ) -> Result<(), EffectError> {
        Ok(())
    }
}

pub struct PlaceholdersFeature;

impl Feature for PlaceholdersFeature {
    fn name(&self) -> &'static str {
        "placeholders"
    }

    fn register(&self, app: &mut Registry) {
        app.effect("preview.cleanup", Arc::new(NoPreviews));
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
        app.placeholder("provider.auth.subscribe", per_instance(sign_in));
        app.placeholder("projectClone.start", refuse(no_cloning));
        app.placeholder("server.searchAcpRegistry", refuse(no_registry));
        app.placeholder("agentSessions.import", refuse(no_history_import));
        app.http(Method::POST, TRACES, axum::routing::post(drop_traces));
    }
}
