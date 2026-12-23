//! `<state dir>/logs/server.trace.ndjson`: one record for each call of a
//! client, as upstream's tracer writes them (`shared/observability.ts`,
//! `RpcInstrumentation.ts`), which the diagnostics page reads. Rotated and
//! kept private as `talia.log` is, and secrets are cut out of what a failure
//! or a log line says.
//!
//! What the server logs while it answers a call is an event of that call's
//! record, as Effect's tracer logger makes it. Upstream traces its background
//! work too; here a warning from there is a record of its own, named after the
//! module that logged it.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use talia_app::RpcError;
use talia_host::Exports;
use talia_kernel::Env;
use tracing::field::{Field, Visit};
use tracing::{Level, Subscriber};
use tracing_subscriber::layer::{Context, Layer};

use crate::logfile::Rotating;
use talia_provider_logs::Redactor;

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
/// Log lines kept for one call; the latest stay.
const MAX_EVENTS: usize = 50;
/// The target of the lines that say a call failed: its record says so already.
pub(crate) const FAILED: &str = "methods::failed";

type Events = Arc<Mutex<VecDeque<Value>>>;

tokio::task_local! {
    /// The log lines of the call that is being answered.
    static CALL: Events;
}

/// Where the log's [`TraceLines`] writes, once a server has opened its trace
/// file.
#[derive(Clone, Default)]
pub struct Recorder(Arc<OnceLock<Arc<Traces>>>);

impl std::fmt::Debug for Recorder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Recorder")
    }
}

impl Recorder {
    pub(crate) fn attach(&self, traces: &Arc<Traces>) {
        // One server for each program.
        let _ = self.0.set(Arc::clone(traces));
    }

    /// The part of the log that goes into the trace file.
    #[must_use]
    pub fn layer(&self) -> TraceLines {
        TraceLines(self.clone())
    }
}

/// See [`Recorder::layer`].
pub struct TraceLines(Recorder);

#[derive(Default)]
struct Line {
    message: String,
    fields: String,
}

impl Line {
    /// The text of the line comes first; a field that is also named `message`
    /// stands among the others, as the log file writes it.
    fn say(&mut self, text: String) {
        if self.message.is_empty() {
            self.message = text;
        } else {
            self.fields.push(' ');
            self.fields.push_str(&text);
        }
    }
}

impl Visit for Line {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.say(value.to_owned());
        } else {
            let _ = write!(self.fields, " {}={value}", field.name());
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.say(format!("{value:?}"));
        } else {
            let _ = write!(self.fields, " {}={value:?}", field.name());
        }
    }
}

impl<S: Subscriber> Layer<S> for TraceLines {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        let level = *event.metadata().level();
        let target = event.metadata().target();
        let Some(traces) = self.0.0.get() else { return };
        if level > Level::INFO || target.starts_with(FAILED) {
            return;
        }
        let mut line = Line::default();
        event.record(&mut line);
        let name = traces.clean(&format!("{}{}", line.message, line.fields));
        let millis = traces.env.clock.now_millis();
        traces.exports.log(level.as_str(), millis, &name);
        let call = CALL.try_with(Arc::clone).ok();
        // More severe levels are the lesser ones.
        if call.is_none() && level > Level::WARN {
            return;
        }
        let nanos = i128::from(millis) * 1_000_000;
        let level = level.as_str();
        let logged = json!({
            "name": name,
            "timeUnixNano": nanos.to_string(),
            "attributes": { "effect.logLevel": level },
        });
        match call {
            Some(events) => {
                let mut events = events.lock().unwrap_or_else(PoisonError::into_inner);
                if events.len() == MAX_EVENTS {
                    events.pop_front();
                }
                events.push_back(logged);
            }
            None => traces.background(target, nanos, &logged),
        }
    }
}

pub struct Traces {
    file: Mutex<Rotating>,
    redactor: Redactor,
    env: Env,
    /// Gets what is written here.
    exports: Exports,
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
            exports: Exports::default(),
        })
    }

    /// Sends each record to `exports` as well.
    #[must_use]
    pub fn exporting(mut self, exports: Exports) -> Self {
        self.exports = exports;
        self
    }

    /// Without secrets, and no longer than a cause.
    fn clean(&self, text: &str) -> String {
        let mut text = self.redactor.clean(text);
        if text.len() > MAX_CAUSE {
            let cut = (0..=MAX_CAUSE).rev().find(|at| text.is_char_boundary(*at));
            text.truncate(cut.unwrap_or(0));
        }
        text
    }

    fn id(&self) -> String {
        self.env.uuids.v4().replace('-', "")
    }

    /// The record of a warning that no call was being answered for.
    fn background(&self, target: &str, nanos: i128, logged: &Value) {
        let span_id: String = self.id().chars().take(16).collect();
        self.write(&json!({
            "type": "effect-span",
            "name": target,
            "kind": "internal",
            "traceId": self.id(),
            "spanId": span_id,
            "sampled": true,
            "startTimeUnixNano": nanos.to_string(),
            "endTimeUnixNano": nanos.to_string(),
            "durationMs": 0.0,
            "attributes": {},
            "events": [logged],
            "links": [],
            "exit": {"_tag": "Success"},
        }));
    }

    /// The records of one batch of the web app's spans, without secrets. A
    /// batch writes no more than one file of the trace holds: the rest of a
    /// larger one would only push out everything else.
    pub(crate) fn browser(&self, records: impl Iterator<Item = Value>) {
        let mut written = 0;
        for mut record in records {
            self.redact(&mut record);
            written += self.append(&record);
            if written > MAX_BYTES {
                tracing::warn!("a batch of browser spans was too large to record whole");
                return;
            }
        }
    }

    /// Cuts secrets out of every text of a record somebody else made.
    fn redact(&self, value: &mut Value) {
        match value {
            Value::String(text) => *text = self.redactor.clean(text),
            Value::Array(items) => items.iter_mut().for_each(|item| self.redact(item)),
            Value::Object(fields) => fields.values_mut().for_each(|field| self.redact(field)),
            _ => {}
        }
    }

    fn write(&self, record: &Value) {
        self.exports.span(record);
        self.append(record);
    }

    /// Writes one line and says how long it is.
    fn append(&self, record: &Value) -> u64 {
        let line = format!("{}\n", talia_json::stringify(record));
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        // A full disk must not stop the server.
        let _ = file.write(line.as_bytes());
        line.len() as u64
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
    events: Events,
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
            events: Events::default(),
        }))
    }

    /// `answer`, with what is logged on the way kept for the record.
    pub async fn around<F: Future>(&self, answer: F) -> F::Output {
        match &self.0 {
            Some(open) => CALL.scope(Arc::clone(&open.events), answer).await,
            None => answer.await,
        }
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
        json!({"_tag": "Failure", "cause": self.traces.clean(cause)})
    }

    fn write(&self, exit: &Value) {
        let env = &self.traces.env;
        let took = env.clock.monotonic().saturating_sub(self.started);
        let outcome = match exit["_tag"].as_str() {
            Some("Success") => "success",
            Some("Interrupted") => "interrupt",
            _ => "failure",
        };
        self.traces.exports.call(&self.method, outcome, took);
        let start = i128::from(self.started_millis) * 1_000_000;
        let end = start + i128::try_from(took.as_nanos()).unwrap_or(0);
        let span_id: String = self.traces.id().chars().take(16).collect();
        let events = self.events.lock().unwrap_or_else(PoisonError::into_inner);
        let events: Vec<&Value> = events.iter().collect();
        self.traces.write(&json!({
            "type": "effect-span",
            "name": format!("ws.rpc.{}", self.method),
            "kind": "internal",
            "traceId": self.traces.id(),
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
            "events": events,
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

    #[tokio::test]
    async fn what_is_logged_is_part_of_the_call_or_a_record_of_its_own() {
        use tracing_subscriber::layer::SubscriberExt as _;

        let folder = tempfile::tempdir().unwrap();
        let clock = Arc::new(ManualClock::at(1_780_000_000_000));
        let uuids = Uuids::new(Arc::new(SeededRandom::from_number(1)), clock.clone());
        let env = Env {
            clock: clock.clone(),
            uuids: Arc::new(uuids),
        };
        let recorder = Recorder::default();
        let log = tracing_subscriber::registry().with(recorder.layer());
        let _log = tracing::subscriber::set_default(log);
        tracing::error!("before the trace file is open");
        let traces = Arc::new(Traces::open(folder.path(), env).unwrap());
        recorder.attach(&traces);

        let span = Span::start(Some(&traces), "vcs.pull");
        span.around(async {
            tracing::info!("fetching");
            tracing::debug!("not kept");
            tracing::warn!(
                remote = "https://me:hunter2@example.com/a.git",
                "slow remote"
            );
            tracing::warn!(target: FAILED, "failed   vcs.pull");
        })
        .await;
        span.end(None);
        tracing::info!("background news is not kept");
        tracing::error!(target: "talia_vcs::fetch", code = 128, message = %"gone", "git failed");

        let records = records(folder.path());
        assert_eq!(records.len(), 2);
        let events = |record: usize| {
            let events = records[record]["events"].as_array().unwrap();
            events
                .iter()
                .map(|event| {
                    let level = event["attributes"]["effect.logLevel"].as_str().unwrap();
                    (level.to_owned(), event["name"].as_str().unwrap().to_owned())
                })
                .collect::<Vec<_>>()
        };
        let said = |level: &str, name: &str| (level.to_owned(), name.to_owned());
        assert_eq!(
            events(0),
            [
                said("INFO", "fetching"),
                said(
                    "WARN",
                    "slow remote remote=https://<redacted>@example.com/a.git"
                ),
            ]
        );
        assert_eq!(records[1]["name"], "talia_vcs::fetch");
        assert_eq!(events(1), [said("ERROR", "git failed code=128 gone")]);
        assert_eq!(
            records[1]["events"][0]["timeUnixNano"],
            "1780000000000000000"
        );
    }
}
