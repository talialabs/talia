//! Export of traces and logs over OTLP (`observability/Observability.ts`,
//! `serverLogger.ts`), and the `observability` part of the config. The server's
//! trace recorder hands [`Exports`] what it writes.
//!
//! The addresses and headers can hold secrets; only [`send`] sends them.

mod environment;
mod otlp;
mod proto;
mod send;
#[cfg(test)]
mod tests;

use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use serde_json::{Map, Value, json};
use talia_app::{ClientSession, ConfigPart, Need, Registry, ServerOptions};
use talia_kernel::{Env, SettingsReader};
use talia_settings::redact_url;
use tokio_util::sync::CancellationToken;

use environment::{Resolved, Saved, Signal};
use send::{Exporter, Wrap};

/// `package.json` of the upstream server talia matches.
const VERSION: &str = "0.1.17";
/// Kept until the settings say where it goes.
const EARLY: usize = 1000;

#[derive(Default)]
enum State {
    /// Spans and log records that came before the start.
    Waiting([Vec<Value>; 2]),
    Running([Option<Arc<Exporter>>; 2]),
    #[default]
    Unused,
}

const SPANS: usize = 0;
const LOGS: usize = 1;

/// What goes to the collectors. A clone is the same one. Until
/// [`HostFeature`](crate::HostFeature) has started, it keeps the first items.
#[derive(Clone)]
pub struct Exports(Arc<Mutex<State>>);

impl Default for Exports {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(State::Waiting(Default::default()))))
    }
}

impl Exports {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn push(&self, kind: usize, item: impl FnOnce() -> Value) {
        match &mut *self.state() {
            State::Waiting(early) if early[kind].len() < EARLY => early[kind].push(item()),
            State::Running(exporters) => {
                if let Some(exporter) = &exporters[kind] {
                    exporter.push(item());
                }
            }
            State::Waiting(_) | State::Unused => {}
        }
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
        for signal in Signal::ALL {
            let title = match signal {
                Signal::Traces => "otlpTraces",
                Signal::Metrics => "otlpMetrics",
                Signal::Logs => "otlpLogs",
            };
            // Metrics are not sent yet.
            let endpoint = resolved.endpoints[signal as usize]
                .as_ref()
                .filter(|_| signal != Signal::Metrics);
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
        let exporters = [Signal::Traces, Signal::Logs].map(|signal| {
            let endpoint = resolved.endpoints[signal as usize].as_ref()?;
            let resource = resource.clone();
            let wrap: Wrap = match signal {
                Signal::Logs => Box::new(move |items| otlp::logs(&resource, VERSION, items)),
                _ => Box::new(move |items| otlp::traces(&resource, VERSION, items)),
            };
            let exporter = Exporter::new(
                signal.name(),
                endpoint,
                VERSION,
                client.clone()?,
                Arc::clone(&env.clock),
                wrap,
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
        let mut state = exports.state();
        if let State::Waiting(early) = std::mem::take(&mut *state) {
            for (items, exporter) in early.into_iter().zip(&exporters) {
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
    app.slot::<talia_app::ConfigParts>()
        .0
        .push(Arc::new(Config(Arc::clone(&plan))));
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
