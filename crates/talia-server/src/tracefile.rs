//! `<state dir>/logs/server.trace.ndjson`: one record for each call of a
//! client, as upstream's tracer writes them (`shared/observability.ts`,
//! `RpcInstrumentation.ts`), which the diagnostics page reads. Rotated and
//! kept private as `talia.log` is, and secrets are cut out of what a failure
//! says.

use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use talia_app::RpcError;
use talia_kernel::Env;

use crate::logfile::{Redactor, Rotating};

/// `config.ts`, `traceMaxBytes` and `traceMaxFiles`.
const MAX_BYTES: u64 = 10 * 1024 * 1024;
const OLDER: u32 = 10;
/// `RPC_METHODS_WITH_TRACING_DISABLED`: the diagnostics page's own.
const UNTRACED: [&str; 4] = [
    "server.getTraceDiagnostics",
    "server.getProcessDiagnostics",
    "server.getProcessResourceHistory",
    "server.signalProcess",
];
/// Of a cause; a longer one is cut.
const MAX_CAUSE: usize = 4096;

pub struct Traces {
    file: Mutex<Rotating>,
    redactor: Redactor,
    env: Env,
}

impl Traces {
    pub fn open(state_dir: &Path, env: Env) -> anyhow::Result<Self> {
        let folder = state_dir.join("logs");
        fs::create_dir_all(&folder)?;
        let file = Rotating::open(folder.join("server.trace.ndjson"), MAX_BYTES, OLDER)?;
        Ok(Self {
            file: Mutex::new(file),
            redactor: Redactor::new()?,
            env,
        })
    }

    fn write(&self, record: &Value) {
        let line = format!("{}\n", talia_json::stringify(record));
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        // A full disk must not stop the server.
        let _ = file.write(line.as_bytes());
    }
}

/// A call that is being made. Dropped before [`Span::end`], it was interrupted:
/// the client left.
#[must_use]
pub struct Span(Option<Open>);

struct Open {
    traces: Arc<Traces>,
    method: String,
    started_millis: i64,
    started: Duration,
}

impl Span {
    /// Starts the record of a call, if `method` has one.
    pub fn start(traces: Option<&Arc<Traces>>, method: &str) -> Self {
        let traces = traces.filter(|_| !UNTRACED.contains(&method));
        Self(traces.map(|traces| Open {
            started_millis: traces.env.clock.now_millis(),
            started: traces.env.clock.monotonic(),
            method: method.to_owned(),
            traces: Arc::clone(traces),
        }))
    }

    pub fn end(mut self, error: Option<&RpcError>) {
        let Some(open) = self.0.take() else { return };
        let exit = match error {
            None => json!({"_tag": "Success"}),
            Some(RpcError::Interrupted) => interrupted(),
            Some(RpcError::Die(text)) => open.failure(text),
            Some(RpcError::Fail(error)) => {
                let tag = error.get("_tag").and_then(Value::as_str);
                let message = error.get("message").and_then(Value::as_str);
                match (tag, message) {
                    (Some(tag), Some(message)) => open.failure(&format!("{tag}: {message}")),
                    // Not the error's fields: they can hold what a user wrote.
                    (Some(tag), None) => open.failure(tag),
                    _ => open.failure("Failure"),
                }
            }
        };
        open.write(&exit);
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        if let Some(open) = self.0.take() {
            open.write(&interrupted());
        }
    }
}

fn interrupted() -> Value {
    json!({"_tag": "Interrupted", "cause": "All fibers interrupted without error"})
}

impl Open {
    fn failure(&self, cause: &str) -> Value {
        let mut cause = self.traces.redactor.clean(cause);
        if cause.len() > MAX_CAUSE {
            let cut = (0..=MAX_CAUSE).rev().find(|at| cause.is_char_boundary(*at));
            cause.truncate(cut.unwrap_or(0));
        }
        json!({"_tag": "Failure", "cause": cause})
    }

    fn write(&self, exit: &Value) {
        let env = &self.traces.env;
        let took = env.clock.monotonic().saturating_sub(self.started);
        let start = i128::from(self.started_millis) * 1_000_000;
        let end = start + i128::try_from(took.as_nanos()).unwrap_or(0);
        let hex = || env.uuids.v4().replace('-', "");
        let span_id: String = hex().chars().take(16).collect();
        self.traces.write(&json!({
            "type": "effect-span",
            "name": format!("ws.rpc.{}", self.method),
            "kind": "internal",
            "traceId": hex(),
            "spanId": span_id,
            "sampled": true,
            "startTimeUnixNano": start.to_string(),
            "endTimeUnixNano": end.to_string(),
            "durationMs": took.as_secs_f64() * 1000.0,
            "attributes": {
                "rpc.transport": "websocket",
                "rpc.system": "effect-rpc",
                "rpc.method": self.method,
            },
            "events": [],
            "links": [],
            "exit": exit,
        }));
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use talia_prims::{ManualClock, SeededRandom, Uuids};

    use super::*;

    fn records(folder: &Path) -> Vec<Value> {
        let file = folder.join("logs/server.trace.ndjson");
        let mode = fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let text = fs::read_to_string(file).unwrap();
        text.lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[tokio::test]
    async fn each_call_is_a_record_with_how_it_ended() {
        let folder = tempfile::tempdir().unwrap();
        let clock = Arc::new(ManualClock::at(1_780_000_000_000));
        let uuids = Uuids::new(Arc::new(SeededRandom::from_number(1)), clock.clone());
        let env = Env {
            clock: clock.clone(),
            uuids: Arc::new(uuids),
        };
        let traces = Arc::new(Traces::open(folder.path(), env).unwrap());
        let start = |method| Span::start(Some(&traces), method);

        let span = start("server.getConfig");
        clock.advance(Duration::from_millis(1500)).await;
        span.end(None);
        let error = json!({
            "_tag": "GitCommandError",
            "message": "could not read https://me:hunter2@example.com/a.git",
        });
        start("vcs.pull").end(Some(&RpcError::Fail(error)));
        drop(start("subscribeServerConfig"));
        start("server.getTraceDiagnostics").end(None);
        Span::start(None, "server.getConfig").end(None);

        let records = records(folder.path());
        assert_eq!(records.len(), 3);
        assert_eq!(records[0]["name"], "ws.rpc.server.getConfig");
        assert_eq!(records[0]["durationMs"], 1500.0);
        assert_eq!(records[0]["startTimeUnixNano"], "1780000000000000000");
        assert_eq!(records[0]["endTimeUnixNano"], "1780000001500000000");
        assert_eq!(records[0]["exit"], json!({"_tag": "Success"}));
        assert_eq!(records[0]["traceId"].as_str().unwrap().len(), 32);
        assert_eq!(records[0]["spanId"].as_str().unwrap().len(), 16);
        assert_eq!(
            records[1]["exit"],
            json!({
                "_tag": "Failure",
                "cause": "GitCommandError: could not read https://<redacted>@example.com/a.git",
            })
        );
        assert_eq!(records[2]["exit"]["_tag"], "Interrupted");
    }
}
