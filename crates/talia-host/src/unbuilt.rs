//! What the app asks and talia cannot tell or do: upstream's answers for a
//! server that has no trace files and no T3 Connect, that was started by hand
//! and reads no password manager, with the reason in upstream's own error
//! fields.

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{
    Answer, Need, Placeholder, Registry, RpcError, RpcRequest, RpcSink, ServerOptions, Streaming,
};
use talia_kernel::{Env, SettingsReader};
use talia_store::StateDir;

use crate::storage::compact_command;

/// `config.ts`, `traceMaxFiles`.
const TRACE_FILES: u32 = 10;

fn none() -> Value {
    json!({"_tag": "None"})
}

fn some(value: impl Into<Value>) -> Value {
    json!({"_tag": "Some", "value": value.into()})
}

/// `makeEmptyDiagnostics` with no file found.
fn traces(state: &StateDir, read_at: Value) -> Value {
    let file = state.path().join("logs").join("server.trace.ndjson");
    let file = file.to_string_lossy();
    let scanned = (1..=TRACE_FILES)
        .rev()
        .map(|backup| format!("{file}.{backup}"))
        .chain([file.to_string()]);
    let error = json!({
        "kind": "trace-file-not-found",
        "message": "This server does not write trace files yet.",
    });
    json!({
        "traceFilePath": file,
        "scannedFilePaths": scanned.collect::<Vec<_>>(),
        "readAt": read_at,
        "recordCount": 0,
        "parseErrorCount": 0,
        "firstSpanAt": none(),
        "lastSpanAt": none(),
        "failureCount": 0,
        "interruptionCount": 0,
        "slowSpanThresholdMs": 1000,
        "slowSpanCount": 0,
        "logLevelCounts": {},
        "topSpansByCount": [],
        "slowestSpans": [],
        "commonFailures": [],
        "latestFailures": [],
        "latestWarningAndErrorLogs": [],
        "partialFailure": none(),
        "error": some(error),
    })
}

/// `guestShare.create` of a server without T3 Connect. A guest link lives on
/// the host Connect serves, so talia has none and nothing of
/// `apps/server/src/guest` is here.
fn guest_links(app: &mut Registry) {
    let settings = app.needs::<dyn SettingsReader>();
    let refused = Answer::new(move |_| {
        let reason = match settings.get().current().guest_sharing_enabled {
            true => "connect_unavailable",
            false => "disabled",
        };
        Err(RpcError::Fail(
            json!({"_tag": "GuestShareCreateError", "reason": reason}),
        ))
    });
    app.placeholder("guestShare.create", Placeholder::AnswerWith(refused));
}

/// The release upstream installs (`CLOUDFLARED_VERSION`).
const RELAY_CLIENT_VERSION: &str = "2026.12.2";

/// The reason upstream's error carries when this server may not update itself.
const CANNOT_UPDATE: &str = "talia cannot update itself. Update it on the server machine.";

/// A stream that only says why not.
struct Refused(Value);

#[async_trait]
impl Streaming for Refused {
    async fn run(&self, _: RpcRequest, _: &mut dyn RpcSink) -> Result<(), RpcError> {
        Err(RpcError::Fail(self.0.clone()))
    }
}

/// `server.updateServer` and its siblings. Upstream replaces itself only under
/// the desktop app or its own service; talia runs under neither and never
/// replaces a binary.
fn updates(app: &mut Registry) {
    let refusal = |reason: &str| json!({"_tag": "ServerSelfUpdateError", "reason": reason});
    for (method, reason) in [
        ("server.updateServer", CANNOT_UPDATE),
        (
            "server.commitDesktopUpdate",
            "This server cannot commit a desktop app update.",
        ),
    ] {
        let refused = refusal(reason);
        let answer = Answer::new(move |_| Err(RpcError::Fail(refused.clone())));
        app.placeholder(method, Placeholder::AnswerWith(answer));
    }
    app.stream(
        "server.updateServerWithProgress",
        Refused(refusal(CANNOT_UPDATE)),
    );
}

/// What a machine without the relay client answers (`RelayClient.resolve`).
/// Only T3 Connect would run it, so talia neither looks for one nor installs it.
fn relay_client(app: &mut Registry) {
    let status = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux" | "macos", "x86_64" | "aarch64") => {
            json!({"status": "missing", "version": RELAY_CLIENT_VERSION})
        }
        (platform, arch) => json!({
            "status": "unsupported", "platform": platform, "arch": arch,
            "version": RELAY_CLIENT_VERSION,
        }),
    };
    app.placeholder("cloud.getRelayClientStatus", Placeholder::Value(status));
    let refused = json!({
        "_tag": "RelayClientInstallFailedError",
        "reason": "unsupported_platform",
        "message": "talia has no T3 Connect, so it installs no relay client.",
    });
    app.stream("cloud.installRelayClient", Refused(refused));
}

/// `server.checkSecretSource` of a server that can read no secret provider
/// (`SecretCheck.ts`).
fn secret_check(app: &mut Registry) {
    let settings = app.needs::<dyn SettingsReader>();
    let check = Answer::new(move |payload| {
        let id = payload["source"]["provider"].as_str().unwrap_or_default();
        let current = settings.get().current();
        let named = current
            .secret_providers
            .iter()
            .find(|(held, _)| held.as_str() == id)
            .map(|(_, config)| config.label.as_str().trim());
        let label = named.filter(|label| !label.is_empty()).unwrap_or(id);
        let detail = format!(
            "Could not read this secret from \"{label}\". Check the provider's settings and that \
             its store is unlocked."
        );
        Ok(json!({"_tag": "Failed", "detail": detail}))
    });
    app.placeholder("server.checkSecretSource", Placeholder::AnswerWith(check));
}

pub(crate) fn register(app: &mut Registry) {
    guest_links(app);
    updates(app);
    relay_client(app);
    secret_check(app);
    let env = app.needs::<Env>();
    let options = app.needs::<ServerOptions>();
    let now = |env: &Need<Env>| json!(env.get().now());

    let state = options.clone();
    let traces = Answer::new(move |_| {
        let state = StateDir::new(&state.get().state_dir);
        Ok(traces(&state, now(&env)))
    });
    app.placeholder(
        "server.getTraceDiagnostics",
        Placeholder::AnswerWith(traces),
    );

    let reclaim = Answer::new(move |_| {
        let command = compact_command(&StateDir::new(&options.get().state_dir));
        let reason = format!("Stop talia on this machine, then run: {command}");
        Err(RpcError::Fail(
            json!({"_tag": "DatabaseReclaimError", "reason": reason}),
        ))
    });
    app.placeholder(
        "server.reclaimDatabaseSpace",
        Placeholder::AnswerWith(reclaim),
    );
}
