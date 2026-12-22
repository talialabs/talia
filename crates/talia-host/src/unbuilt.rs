//! What the diagnostics page asks and talia cannot tell: upstream's answers
//! for a server whose resource monitor is not available and that has no trace
//! files, with the reason in upstream's own error fields.

use serde_json::{Value, json};
use talia_app::{Answer, Items, Need, Placeholder, Registry, RpcError, ServerOptions};
use talia_kernel::Env;
use talia_store::StateDir;

use crate::storage::compact_command;

const NO_MONITOR: &str = "The native process monitor is not built into this server yet.";

/// `config.ts`, `traceMaxFiles`.
const TRACE_FILES: u32 = 10;

fn none() -> Value {
    json!({"_tag": "None"})
}

fn some(value: impl Into<Value>) -> Value {
    json!({"_tag": "Some", "value": value.into()})
}

fn health() -> Value {
    let unavailable = |error: &str| {
        json!({"status": "unavailable", "lastSampleAt": none(), "lastError": some(error)})
    };
    json!({
        "native": unavailable(NO_MONITOR),
        // The app reads "Desktop only" off this sentence.
        "desktop": unavailable("Desktop telemetry descriptor is unavailable in 'web' mode."),
        "sidecarVersion": none(),
        "sidecarPid": none(),
        "restartCount": 0,
        "collectionDurationMicros": 0,
        "scannedProcessCount": 0,
        "retainedProcessCount": 0,
        "inaccessibleProcessCount": 0,
    })
}

fn telemetry(read_at: Value) -> Value {
    let aggregate = json!({
        "processCount": 0, "currentCpuPercent": 0, "cpuTimeMs": 0, "currentRssBytes": 0,
        "peakRssBytes": 0, "ioReadBytes": 0, "ioWriteBytes": 0, "ioReadBytesPerSecond": 0,
        "ioWriteBytesPerSecond": 0, "processStarts": 0, "processExits": 0,
    });
    json!({
        "readAt": read_at,
        "sampleIntervalMs": 0,
        "processes": [],
        "groups": {
            "backend": aggregate, "electron": aggregate, "monitor": aggregate,
            "allT3": aggregate,
        },
        "power": {
            "source": "unknown", "idle": "unknown", "idleSeconds": null, "locked": "unknown",
            "suspended": false, "onBattery": "unknown", "lowPowerMode": "unknown",
            "thermalState": "unknown", "stale": true, "updatedAt": read_at,
        },
        "speedLimitPercent": none(),
        "attribution": {"readAt": read_at, "entries": []},
        "health": health(),
    })
}

fn telemetry_history(payload: &Value, read_at: Value) -> Value {
    json!({
        "readAt": read_at,
        "windowMs": payload["windowMs"],
        "bucketMs": payload["bucketMs"],
        "sampleIntervalMs": 0,
        "retainedSampleCount": 0,
        "buckets": [],
        "topProcesses": [],
        "health": health(),
    })
}

fn process_history(payload: &Value, read_at: Value) -> Value {
    let error = json!({
        "failureTag": "ProcessDiagnosticsQueryFailedError",
        "message": "Process resource history is not recorded by this server yet.",
    });
    json!({
        "readAt": read_at,
        "windowMs": payload["windowMs"],
        "bucketMs": payload["bucketMs"],
        "sampleIntervalMs": 0,
        "retainedSampleCount": 0,
        "totalCpuSecondsApprox": 0,
        "buckets": [],
        "topProcesses": [],
        "error": some(error),
    })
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

pub(crate) fn register(app: &mut Registry) {
    let env = app.needs::<Env>();
    let options = app.needs::<ServerOptions>();
    let now = |env: &Need<Env>| json!(env.get().now());

    let clock = env.clone();
    app.placeholder(
        "subscribeResourceTelemetry",
        Placeholder::ThenOpenWith(Items::new(move |_| vec![telemetry(now(&clock))])),
    );
    let mut answer = |method: &str, make: Box<dyn Fn(&Value) -> Value + Send + Sync>| {
        let answer = Answer::new(move |payload| Ok(make(payload)));
        app.placeholder(method, Placeholder::AnswerWith(answer));
    };
    let clock = env.clone();
    answer(
        "server.getResourceTelemetryHistory",
        Box::new(move |payload| telemetry_history(payload, now(&clock))),
    );
    let clock = env.clone();
    answer(
        "server.retryResourceTelemetry",
        // Nothing to restart.
        Box::new(move |_| json!({"accepted": false, "snapshot": telemetry(now(&clock))})),
    );
    let clock = env.clone();
    answer(
        "server.getProcessResourceHistory",
        Box::new(move |payload| process_history(payload, now(&clock))),
    );
    let state = options.clone();
    answer(
        "server.getTraceDiagnostics",
        Box::new(move |_| traces(&StateDir::new(&state.get().state_dir), now(&env))),
    );
    answer(
        "server.signalProcess",
        Box::new(|payload| {
            let pid = &payload["pid"];
            let message = format!(
                "Stopping a process from here is not built yet. Run `kill {pid}` on the server's \
                 machine."
            );
            json!({
                "pid": pid,
                "signal": payload["signal"],
                "signaled": false,
                "message": some(message),
            })
        }),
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
