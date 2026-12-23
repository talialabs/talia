//! What the server counts of itself (`observability/Metrics.ts`), for whoever
//! sends it to a collector. A feature says what happened; nothing in the server
//! reads it back, and without a meter it goes nowhere.
//!
//! The meter is the one thing here that is not handed in: it only takes, as the
//! log does, and every part of the server has something to say.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

/// One of upstream's metrics, by its name and its description.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Instrument {
    pub name: &'static str,
    pub description: &'static str,
    /// Of a gauge; a counter has none and a timer counts milliseconds.
    pub unit: &'static str,
}

macro_rules! instruments {
    ($($id:ident = $name:literal, $unit:literal, $description:literal;)*) => {
        $(pub const $id: Instrument = Instrument {
            name: $name,
            description: $description,
            unit: $unit,
        };)*
    };
}

instruments! {
    RPC_REQUESTS = "t3_rpc_requests_total", "",
        "Total RPC requests handled by the websocket RPC server.";
    RPC_DURATION = "t3_rpc_request_duration", "",
        "RPC request handling duration.";
    COMMANDS = "t3_orchestration_commands_total", "",
        "Total orchestration commands dispatched, by outcome.";
    COMMAND_DURATION = "t3_orchestration_command_duration", "",
        "Orchestration command handling duration, excluding thread dispatch lock wait.";
    EFFECT_CLAIMS = "t3_orchestration_effect_claims_total", "",
        "Total completed orchestration effect outbox claim attempts by result.";
    EFFECT_QUEUE_WAIT = "t3_orchestration_effect_queue_wait", "",
        "Time from an orchestration effect's temporal availability until claim, including same-thread blocking.";
    EXPORT_FAILURES = "t3_otlp_export_attempt_failures_total", "",
        "Failed OTLP export attempts by signal and reason. Retries count too, so a dropped batch counts up to four.";
    PROVIDER_SESSIONS = "t3_provider_sessions_total", "",
        "Total provider session lifecycle operations.";
    PROVIDER_TURNS = "t3_provider_turns_total", "",
        "Total provider turn lifecycle operations.";
    PROVIDER_TURN_DURATION = "t3_provider_turn_duration", "",
        "Time for the provider adapter to start a turn, not how long the turn runs.";
    RESIDENT_BYTES = "t3_server_resident_bytes", "By",
        "Resident memory of the server process.";
    CPU_UTILIZATION = "t3_server_cpu_utilization", "",
        "CPU time the server used per second over the last sample; 1 is one full core.";
    LOOP_UTILIZATION = "t3_server_event_loop_utilization", "",
        "Share of the last sample the server's event loop spent busy.";
    LOOP_DELAY_MAX = "t3_server_event_loop_delay_max", "ms",
        "Longest event loop delay over the last sample.";
    RUNS = "t3_runs_total", "",
        "Runs that finished, by outcome. A later rollback does not count again.";
    RUN_DURATION = "t3_run_duration", "",
        "Wall time of a run, from when it started to its terminal status.";
    RUN_QUEUE_WAIT = "t3_run_queue_wait", "",
        "Time a run waited between being requested and starting.";
    GIT_COMMANDS = "t3_git_commands_total", "",
        "Total git commands executed by the server runtime.";
    GIT_DURATION = "t3_git_command_duration", "",
        "Git command execution duration.";
    TERMINAL_SESSIONS = "t3_terminal_sessions_total", "",
        "Total terminal sessions started.";
    WEBHOOK_DELIVERIES = "t3_webhook_deliveries_total", "",
        "Webhook requests handled, by outcome and source.";
    WEBHOOK_DELIVERY_DURATION = "t3_webhook_delivery_duration", "",
        "Time to verify, log, and enqueue one webhook request.";
    WEBHOOK_HELD_DELAY = "t3_webhook_held_delay", "",
        "Time between the relay receiving a webhook request and the environment handling it.";
    WEBHOOK_RUNS = "t3_webhook_runs_total", "",
        "Runs started from webhook deliveries, by outcome.";
    SECRET_REQUESTS = "t3_secret_requests_total", "",
        "Secrets agents asked users for, by how each request ended.";
    SECRET_REFS = "t3_secret_refs_consumed_total", "",
        "Secret refs tools tried to use, by result.";
    GROUP_RESIDENT = "t3_process_group_resident_bytes", "By",
        "Resident memory of the server's processes, summed by group.";
    GROUP_CPU = "t3_process_group_cpu_percent", "%",
        "CPU use of the server's processes, summed by group; 100 is one full core.";
    GROUP_COUNT = "t3_process_group_count", "{process}",
        "Processes in each group.";
}

/// A metric's labels. The values are what upstream writes: never free text of a
/// user or an agent, but for the name the user gave a provider instance, which
/// upstream's run metrics carry too.
pub type Labels<'a> = &'a [(&'static str, &'a str)];

/// Takes what happens. It must return at once.
pub trait Meter: Send + Sync {
    /// The clock that durations are measured with.
    fn monotonic(&self) -> Duration;
    fn count(&self, instrument: &'static Instrument, labels: Labels<'_>);
    fn time(&self, instrument: &'static Instrument, labels: Labels<'_>, took: Duration);
    /// The value of a gauge, until it is said again.
    fn set(&self, instrument: &'static Instrument, labels: Labels<'_>, value: f64);
}

static METER: OnceLock<Arc<dyn Meter>> = OnceLock::new();

/// From now on the server's counts go to `meter`. The first one stays.
pub fn install(meter: Arc<dyn Meter>) {
    let _ = METER.set(meter);
}

/// Whether anyone listens, for what costs something to find out.
#[must_use]
pub fn installed() -> bool {
    METER.get().is_some()
}

pub fn count(instrument: &'static Instrument, labels: Labels<'_>) {
    if let Some(meter) = METER.get() {
        meter.count(instrument, labels);
    }
}

pub fn time(instrument: &'static Instrument, labels: Labels<'_>, took: Duration) {
    if let Some(meter) = METER.get() {
        meter.time(instrument, labels, took);
    }
}

pub fn set(instrument: &'static Instrument, labels: Labels<'_>, value: f64) {
    if let Some(meter) = METER.get() {
        meter.set(instrument, labels, value);
    }
}

/// How a measured piece of work ended; dropped before its end, it was
/// interrupted.
struct Measured {
    meter: &'static dyn Meter,
    counter: Option<&'static Instrument>,
    timer: Option<&'static Instrument>,
    labels: Vec<(&'static str, String)>,
    started: Duration,
    outcome: &'static str,
}

impl Drop for Measured {
    fn drop(&mut self) {
        let mut labels: Vec<(&'static str, &str)> = self
            .labels
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        if let Some(timer) = self.timer {
            let took = self.meter.monotonic().saturating_sub(self.started);
            self.meter.time(timer, &labels, took);
        }
        if let Some(counter) = self.counter {
            labels.push(("outcome", self.outcome));
            self.meter.count(counter, &labels);
        }
    }
}

/// `withMetrics`: `work`, counted by how it ends (`outcome`) and, if there is a
/// timer, timed. The timer's labels are without the outcome.
///
/// # Errors
///
/// Those of `work`.
pub async fn measured<T, E>(
    counter: &'static Instrument,
    timer: Option<&'static Instrument>,
    labels: Vec<(&'static str, String)>,
    work: impl Future<Output = Result<T, E>>,
) -> Result<T, E> {
    let Some(meter) = METER.get() else {
        return work.await;
    };
    let meter = &**meter;
    let mut measured = Measured {
        meter,
        counter: Some(counter),
        timer,
        labels,
        started: meter.monotonic(),
        outcome: "interrupt",
    };
    let result = work.await;
    measured.outcome = if result.is_ok() { "success" } else { "failure" };
    result
}

/// `withMetrics` with a timer alone: how long `work` took, however it ended.
pub async fn timed<T>(timer: &'static Instrument, work: impl Future<Output = T>) -> T {
    let Some(meter) = METER.get() else {
        return work.await;
    };
    let meter = &**meter;
    let _measured = Measured {
        meter,
        counter: None,
        timer: Some(timer),
        labels: Vec::new(),
        started: meter.monotonic(),
        outcome: "interrupt",
    };
    work.await
}

/// `normalizeModelMetricLabel`: the family of a model, so that the labels stay
/// few. Nothing for no model.
#[must_use]
pub fn model_family(model: &str) -> Option<&'static str> {
    let model = model.trim().to_lowercase();
    Some(match () {
        () if model.is_empty() => return None,
        () if model.contains("gpt") => "gpt",
        () if model.contains("claude") => "claude",
        // Antigravity's default alias names no model; its default is a Gemini one.
        () if model.contains("gemini") || model == "antigravity-default" => "gemini",
        () => "other",
    })
}
