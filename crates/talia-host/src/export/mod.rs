//! Export of traces, metrics and logs over OTLP
//! (`observability/Observability.ts`, `serverLogger.ts`), and the
//! `observability` part of the config. The server's trace recorder hands
//! [`Exports`] what it writes.
//!
//! The addresses and headers can hold secrets; only [`send`] sends them.

mod browser;
mod environment;
mod metrics;
mod otlp;
mod proto;
mod sample;
mod send;
#[cfg(test)]
mod tests;

use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use serde_json::{Map, Value, json};
use talia_app::{ClientSession, ConfigPart, Need, Registry, ServerOptions};
use talia_kernel::{Env, Exporting, SettingsReader, SignalExport};
use talia_prims::Clock;
use talia_prims::meter::{self, Instrument, Labels, Meter};
use talia_settings::redact_url;
use tokio_util::sync::CancellationToken;

pub use browser::BrowserRecords;
pub use environment::check_export_environment;
use environment::{Protocol, Resolved, Saved, Signal};
use metrics::Metrics;
use send::{Exporter, Snapshot, With, Wrap};

/// `package.json` of the upstream server talia matches.
const VERSION: &str = "0.1.17";
/// Kept until the settings say where it goes.
const EARLY: usize = 1000;

#[derive(Default)]
enum State {
    /// Spans and log records that came before the start.
    Waiting([Vec<Value>; 2]),
    Running([Option<Arc<Exporter>>; 3]),
    #[default]
    Unused,
}

/// Where each queued kind stands among the waiting items, and among the
/// exporters.
const SPANS: (usize, Signal) = (0, Signal::Traces);
const LOGS: (usize, Signal) = (1, Signal::Logs);

/// What goes to the collectors. A clone is the same one. Until
/// [`HostFeature`](crate::HostFeature) has started, it keeps the first items.
#[derive(Clone)]
pub struct Exports {
    state: Arc<Mutex<State>>,
    metrics: Arc<Mutex<Metrics>>,
}

impl Default for Exports {
    fn default() -> Self {
        Self {
            state: Arc::new(Mutex::new(State::Waiting(Default::default()))),
            metrics: Arc::default(),
        }
    }
}

impl Exports {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn push(&self, (waiting, signal): (usize, Signal), item: impl FnOnce() -> Value) {
        match &mut *self.state() {
            State::Waiting(early) if early[waiting].len() < EARLY => early[waiting].push(item()),
            State::Running(exporters) => {
                if let Some(exporter) = &exporters[signal as usize] {
                    exporter.push(item());
                }
            }
            State::Waiting(_) | State::Unused => {}
        }
    }

    /// Takes a batch of spans the web app sent of itself (`http.ts:755-812`):
    /// passes it on to the traces collector as it came and answers with the
    /// records the trace file gets, which may still hold secrets. Call it
    /// within the async runtime; it reads the whole batch first, so not on a
    /// thread that runs tasks.
    #[must_use]
    pub fn browser(&self, batch: &[u8]) -> BrowserRecords {
        let data = talia_json::from_slice::<Value>(batch).unwrap_or_default();
        let collector = match &*self.state() {
            State::Running(exporters) => exporters[Signal::Traces as usize].clone(),
            State::Waiting(_) | State::Unused => None,
        };
        if let Some(collector) = collector
            && !data.is_null()
        {
            collector.forward(&data);
        }
        browser::records(data)
    }

    fn metrics(&self) -> std::sync::MutexGuard<'_, Metrics> {
        self.metrics.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Counts a call a client made: how it ended (`success`, `failure` or
    /// `interrupt`) and how long it took.
    pub fn call(&self, method: &str, outcome: &str, took: Duration) {
        let mut metrics = self.metrics();
        let method = ("method", method);
        metrics.count(&meter::RPC_REQUESTS, &[method, ("outcome", outcome)]);
        metrics.time(&meter::RPC_DURATION, &[method], took);
    }

    /// A record of the trace file, which is already without secrets.
    pub fn span(&self, record: &Value) {
        self.push(SPANS, || otlp::span(record));
    }

    /// A line of the log: `level` is `INFO`, `WARN` or `ERROR`, and `text`
    /// must already be without secrets.
    pub fn log(&self, level: &str, at_millis: i64, text: &str) {
        self.push(LOGS, || {
            let (severity, name) = match level {
                "ERROR" => (17, "Error"),
                "WARN" => (13, "Warn"),
                _ => (9, "Info"),
            };
            let nanos = (i128::from(at_millis) * 1_000_000).to_string();
            json!({
                "severityNumber": severity,
                "severityText": name,
                "timeUnixNano": nanos,
                "observedTimeUnixNano": nanos,
                "attributes": [],
                "body": {"stringValue": text},
                "droppedAttributesCount": 0,
            })
        });
    }

    fn running(&self) -> Vec<Arc<Exporter>> {
        match &*self.state() {
            State::Running(exporters) => exporters.iter().flatten().cloned().collect(),
            State::Waiting(_) | State::Unused => Vec::new(),
        }
    }
}

/// The counting of the whole server, as [`meter::install`] takes it.
struct Metering {
    exports: Exports,
    clock: Arc<dyn Clock>,
}

impl Meter for Metering {
    fn monotonic(&self) -> Duration {
        self.clock.monotonic()
    }

    fn count(&self, instrument: &'static Instrument, labels: Labels<'_>) {
        self.exports.metrics().count(instrument, labels);
    }

    fn time(&self, instrument: &'static Instrument, labels: Labels<'_>, took: Duration) {
        self.exports.metrics().time(instrument, labels, took);
    }

    fn set(&self, instrument: &'static Instrument, labels: Labels<'_>, value: f64) {
        self.exports.metrics().set(instrument, labels, value);
    }
}

/// What the environment and the settings say, read once, as upstream reads
/// them when it starts.
struct Plan {
    machine: Arc<crate::Machine>,
    settings: Need<dyn SettingsReader>,
    options: Need<ServerOptions>,
    env: Need<Env>,
    resolved: OnceLock<Resolved>,
}

impl Plan {
    fn resolved(&self) -> &Resolved {
        self.resolved.get_or_init(|| {
            let settings = self.settings.get().current();
            let saved = &settings.observability;
            environment::resolve(
                &|name| self.machine.var(name),
                &Saved {
                    traces: saved.otlp_traces_url.as_str(),
                    metrics: saved.otlp_metrics_url.as_str(),
                    logs: saved.otlp_logs_url.as_str(),
                },
            )
        })
    }

    fn observability(&self) -> Value {
        let mut all = Map::new();
        let logs = self.options.get().state_dir.join("logs");
        all.insert(
            "logsDirectoryPath".to_owned(),
            json!(logs.to_string_lossy()),
        );
        all.insert("localTracingEnabled".to_owned(), json!(true));
        let resolved = self.resolved();
        // With a collector, which gets all of them, the app samples none away.
        let collected = resolved.endpoints[Signal::Traces as usize].is_some();
        all.insert(
            "browserTraceUpload".to_owned(),
            json!({"gzip": true, "sampleRoutineSpans": !collected}),
        );
        for signal in Signal::ALL {
            let title = match signal {
                Signal::Traces => "otlpTraces",
                Signal::Metrics => "otlpMetrics",
                Signal::Logs => "otlpLogs",
            };
            let endpoint = resolved.endpoints[signal as usize].as_ref();
            if let Some(endpoint) = endpoint {
                all.insert(format!("{title}Url"), json!(redact_url(&endpoint.url)));
                all.insert(format!("{title}Source"), json!(endpoint.source.name()));
                if let Some(variable) = &endpoint.variable {
                    all.insert(format!("{title}Variable"), json!(variable));
                }
            }
            all.insert(format!("{title}Enabled"), json!(endpoint.is_some()));
        }
        all.insert("relayTracingAllowed".to_owned(), json!(false));
        Value::Object(all)
    }

    fn metering(&self, exports: &Exports) -> Metering {
        Metering {
            exports: exports.clone(),
            clock: Arc::clone(&self.env.get().clock),
        }
    }

    /// Counts from here on, if the metrics have somewhere to go: nothing is
    /// counted for nobody. The settings must have been read.
    fn count(&self, exports: &Exports) {
        if self.resolved().endpoints[Signal::Metrics as usize].is_some() {
            meter::install(Arc::new(self.metering(exports)));
        }
    }

    /// Starts a sender for each signal that has an address.
    fn start(&self, exports: &Exports, stop: &CancellationToken) {
        let resolved = self.resolved();
        for warning in &resolved.warnings {
            tracing::warn!("{warning}");
        }
        let env = self.env.get().clone();
        let instance = env.uuids.v4();
        let host = rustix::system::uname()
            .nodename()
            .to_string_lossy()
            .into_owned();
        let resource = otlp::resource(&otlp::Sender {
            version: VERSION,
            channel: if cfg!(debug_assertions) {
                "dev"
            } else {
                "latest"
            },
            instance: &instance,
            host: &host,
            operator: &resolved.attributes,
        });
        let client = send::client();
        let exporters = Signal::ALL.map(|signal| {
            let endpoint = resolved.endpoints[signal as usize].as_ref()?;
            let resource = resource.clone();
            let mut snapshot: Option<Snapshot> = None;
            let wrap: Wrap = match signal {
                Signal::Traces => Box::new(move |items| otlp::traces(&resource, VERSION, items)),
                Signal::Logs => Box::new(move |items| otlp::logs(&resource, VERSION, items)),
                Signal::Metrics => {
                    snapshot = Some(snapshots(Arc::clone(&exports.metrics), Env::clone(&env)));
                    Box::new(move |items| otlp::metrics(&resource, items))
                }
            };
            let exporter = Exporter::new(
                signal.name(),
                endpoint,
                VERSION,
                client.clone()?,
                With {
                    clock: Arc::clone(&env.clock),
                    wrap,
                    snapshot,
                    metrics: Arc::clone(&exports.metrics),
                },
            );
            if exporter.is_none() {
                tracing::warn!(
                    signal = signal.name(),
                    "this address cannot be sent to, so nothing is exported"
                );
            }
            exporter
        });
        for exporter in exporters.iter().flatten() {
            tokio::spawn(Arc::clone(exporter).run(stop.clone()));
        }
        if exporters[Signal::Metrics as usize].is_some() {
            let metering = self.metering(exports);
            let stop = stop.clone();
            tokio::spawn(async move { sample::run(&metering, stop).await });
        }
        let mut state = exports.state();
        if let State::Waiting(early) = std::mem::take(&mut *state) {
            let [traces, _, logs] = &exporters;
            for (items, exporter) in early.into_iter().zip([traces, logs]) {
                if let Some(exporter) = exporter {
                    for item in items {
                        exporter.push(item);
                    }
                }
            }
        }
        *state = State::Running(exporters);
    }
}

/// The metrics as they stand, each time they are asked for.
fn snapshots(metrics: Arc<Mutex<Metrics>>, env: Env) -> Snapshot {
    let nanos = |millis: i64| (i128::from(millis) * 1_000_000).to_string();
    let start = nanos(env.clock.now_millis());
    Box::new(move || {
        let metrics = metrics.lock().unwrap_or_else(PoisonError::into_inner);
        let now = nanos(env.clock.now_millis());
        metrics.snapshot(&start, &now)
    })
}

impl Exporting for Plan {
    fn signal(&self, signal: &str) -> SignalExport {
        let resolved = self.resolved();
        let endpoint = Signal::ALL
            .into_iter()
            .find(|one| one.name() == signal)
            .and_then(|one| resolved.endpoints[one as usize].as_ref());
        let protocol = endpoint.map_or(resolved.protocol, |endpoint| endpoint.protocol);
        SignalExport {
            url: endpoint.map(|endpoint| endpoint.url.clone()),
            headers: endpoint.map_or_else(Vec::new, |endpoint| endpoint.headers.clone()),
            protobuf: protocol == Protocol::Protobuf,
        }
    }
}

struct Config(Arc<Plan>);

impl ConfigPart for Config {
    fn current(&self, _: &ClientSession, _: &Value) -> Map<String, Value> {
        let mut all = Map::new();
        all.insert("observability".to_owned(), self.0.observability());
        all
    }
}

/// The config part, and the senders started once the settings are read and
/// emptied when the server stops.
pub(crate) fn register(app: &mut Registry, machine: Arc<crate::Machine>) {
    let exports = app.slot::<Exports>().clone();
    let plan = Arc::new(Plan {
        machine,
        settings: app.needs::<dyn SettingsReader>(),
        options: app.needs::<ServerOptions>(),
        env: app.needs::<Env>(),
        resolved: OnceLock::new(),
    });
    app.provides::<dyn Exporting>(Arc::clone(&plan) as Arc<dyn Exporting>);
    app.slot::<talia_app::ConfigParts>()
        .0
        .push(Arc::new(Config(Arc::clone(&plan))));
    // Before the recovery, whose work is what an operator looks for after a
    // crash; upstream counts from its first moment.
    let (counting, counted) = (Arc::clone(&plan), exports.clone());
    app.on_start(talia_app::Phase::Configure, move |_| {
        counting.count(&counted);
        async { Ok(()) }
    });
    let started = exports.clone();
    app.on_start(talia_app::Phase::Background, move |stop| {
        plan.start(&started, &stop);
        async { Ok(()) }
    });
    app.on_stop(move || {
        let exporters = exports.running();
        async move {
            futures_util::future::join_all(exporters.iter().map(|exporter| exporter.flush())).await;
            Ok(())
        }
    });
}
