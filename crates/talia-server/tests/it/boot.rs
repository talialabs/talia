//! The development test: the calls the web app makes when it opens, in its
//! order and with its payloads, against the real binary. It passes while a
//! method is missing and fails when a built one gives a wrong answer. To see
//! what is missing:
//!
//!     scripts/heavy cargo nextest run -p talia-server --no-capture boot
//!
//! `docs/upstream/12-client-calls-and-socket-server.md` lists the calls.

use serde_json::json;
use talia_contracts_rpc::{
    OrchestrationSubscribeShellRpc, ServerProbeRpc, ServerReportClientActivityRpc,
    SubscribeAuthAccessRpc, SubscribeResourceTelemetryRpc, SubscribeServerConfigRpc,
    SubscribeServerLifecycleRpc,
};

use crate::client::Client;
use crate::server::{Home, Server};

/// `apps/web/src/connection/runtime.ts`, and `session.ts` up to `ready`.
async fn connect(client: &mut Client) {
    client
        .open::<SubscribeServerConfigRpc>(json!({
            "keybindingsOverridesOnly": true,
            "sparseSettings": true,
            "environmentThemes": true,
            "usageLimitSources": true,
            "hostPressure": true,
            "usageLimitsCommand": true,
            "providerCatalogsOnDemand": true,
            "providerCatalogDigests": true,
            "providerStatusDeltas": true,
            "modelCapabilityProfiles": true,
        }))
        .await;
    client.call::<ServerProbeRpc>(json!({})).await;
}

/// What the app's frame subscribes to: `state/server.ts`, `state/auth.ts`,
/// `state/environmentShells.ts`, `rpc/backgroundActivity.ts`.
async fn open_app(client: &mut Client) {
    client.open::<SubscribeServerLifecycleRpc>(json!({})).await;
    client.open::<SubscribeAuthAccessRpc>(json!({})).await;
    client
        .open::<OrchestrationSubscribeShellRpc>(json!({
            "compactShell": true,
            "compactIds": true,
            "acceptShellDeltas": true,
            "requestCompletionMarker": true,
        }))
        .await;
    client
        .call::<ServerReportClientActivityRpc>(json!({
            "clientId": "client-1",
            "clientKind": "web",
            "visible": true,
            "focused": true,
            "recentlyInteracted": true,
            "appState": "active",
            "scopes": [],
            "observedAt": "2026-01-01T00:00:00.000Z",
        }))
        .await;
    client
        .open::<SubscribeResourceTelemetryRpc>(json!({}))
        .await;
}

#[tokio::test]
async fn boot() {
    let home = Home::new();
    let server = Server::start(&home).await;
    let mut client = Client::connect(&server).await;
    connect(&mut client).await;
    open_app(&mut client).await;

    let report = client.report.clone();
    let problems = server.log.method_problems().join("\n");
    println!(
        "What the web app gets when it opens:\n\n{report}\nThe server's log of it:\n\n{problems}\n"
    );
    assert!(
        report.failures().is_empty(),
        "{report}\n{}",
        server.log.text()
    );
    server.stop().await;
}
