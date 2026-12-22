//! Empty and disabled answers for what the web app calls while it loads and no
//! feature answers yet (`docs/upstream/12-client-calls-and-socket-server.md`,
//! 1(b) to 1(d)).
//!
//! A feature that registers one of these methods replaces the answer here
//! without any change to this crate. Streams not listed stay open and silent.

use std::sync::Arc;

use async_trait::async_trait;
use axum::http::{Method, StatusCode, header};
use serde_json::{Value, json};
use talia_app::{Feature, Placeholder, Registry};
use talia_kernel::{EffectError, EffectHandler, OrchestrationRegistry as _, PendingEffect};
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
        ("tools.agentMcpServers", json!({ "servers": [] })),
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

/// No installation running, for the agents upstream can install. Upstream
/// refuses the others.
fn installations() -> Vec<(&'static str, Vec<Value>)> {
    ["claudeAgent", "codex", "antigravity"]
        .map(|driver| {
            let idle = json!({
                "driver": driver, "operationId": null, "phase": "idle",
                "downloadedBytes": 0, "totalBytes": null, "version": null,
                "installedVersion": null, "canRemove": false, "message": null,
            });
            (driver, vec![idle])
        })
        .to_vec()
}

/// No sign-in running, with the ways to sign in that upstream names.
fn sign_ins() -> Vec<(&'static str, Vec<Value>)> {
    let method = |id: &str, name: &str, description: Option<&str>, kind: &str| json!({ "id": id, "name": name, "description": description, "type": kind });
    let claude = [
        method(
            "claudeai",
            "Claude subscription",
            Some("Use a Claude Pro, Max, Team, or Enterprise plan."),
            "agent",
        ),
        method(
            "console",
            "Anthropic Console",
            Some("Use API usage billing from an Anthropic Console account."),
            "agent",
        ),
        method(
            "sso",
            "Single sign-on",
            Some("Use your organization's SSO."),
            "agent",
        ),
    ];
    let codex = [
        method("chatgpt", "ChatGPT account", None, "agent"),
        method("apiKey", "API key", None, "credentials"),
    ];
    let idle = |instance: &'static str, methods: Option<&[Value]>| {
        let mut state = json!({
            "instanceId": instance, "phase": "idle", "flowId": null,
            "authorizationUrl": null, "expiresAt": null, "message": null,
            "interaction": null, "credentialOwner": "provider",
        });
        if let Some(methods) = methods {
            state["methods"] = methods.into();
        }
        (instance, vec![state])
    };
    vec![
        idle("claudeAgent", Some(&claude)),
        idle("codex", Some(&codex)),
        idle("antigravity", None),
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
        for (method, items) in [
            ("provider.install.subscribe", installations()),
            ("provider.auth.subscribe", sign_ins()),
        ] {
            let field = "instanceId";
            app.placeholder(method, Placeholder::ThenOpenBy { field, items });
        }
        app.http(Method::POST, TRACES, axum::routing::post(drop_traces));
    }
}
