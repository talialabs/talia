//! What the app asks and talia cannot tell: upstream's answers for a server
//! that has no trace files and no T3 Connect, with the reason in upstream's own
//! error fields, and one thing it cannot do yet.

use serde_json::{Value, json};
use talia_app::{Answer, Need, Placeholder, Registry, RpcError, ServerOptions};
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

pub(crate) fn register(app: &mut Registry) {
    guest_links(app);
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
