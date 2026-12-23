//! The resource monitor (`resourceTelemetry/ResourceTelemetry.ts`, and the job
//! of its sidecar): the server and what it started, read once a second while
//! the Diagnostics page is open, and kept for an hour. Closed, nothing is read.
//!
//! Upstream also records what its own services read and write (its
//! "attribution"); talia records none, so that list is empty.

mod groups;
mod history;
mod model;
#[cfg(test)]
mod parity;
mod sample;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;
use talia_app::{Need, RpcError, RpcRequest, RpcSink, Streaming};
use talia_contracts::{EffectOption, TrimmedNonEmptyString};
use talia_contracts_rpc::{
    BackgroundBooleanState, HostPowerSnapshot, HostPowerSource, HostPowerThermalState,
    ResourceAttributionSnapshot, ResourceTelemetryHealth, ResourceTelemetryHistory,
    ResourceTelemetryHistoryInput, ResourceTelemetryRetryResult, ResourceTelemetrySnapshot,
    ResourceTelemetrySourceHealth, ResourceTelemetrySourceStatus as Status,
    ServerProcessResourceHistoryBucket, ServerProcessResourceHistoryFailureTag,
    ServerProcessResourceHistoryInput, ServerProcessResourceHistoryResult,
    ServerProcessResourceHistoryResultErrorValue, ServerProcessResourceHistorySummary,
};
use talia_kernel::Env;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

pub(crate) use groups::export_until as export_groups_until;
use history::Ring;
use model::{Counters, Previous, Sample};
pub use sample::{ProcSampler, RawProcess, Reading, Sampler, SystemSampler};

const SAMPLE_INTERVAL: Duration = Duration::from_millis(1_000);
const SAMPLE_INTERVAL_MS: u64 = 1_000;
/// How many readings a slow client may fall behind before it skips some.
const BACKLOG: usize = 8;

/// What a reading leaves behind for the next one.
struct Core {
    sampler: Box<dyn Sampler>,
    previous: Previous,
    counters: Counters,
    sequence: u64,
}

struct State {
    status: Status,
    last_sample_at: Option<i64>,
    last_error: Option<TrimmedNonEmptyString>,
    restarts: u64,
    /// The last reading's cost and counts.
    micros: u64,
    scanned: u64,
    retained: u64,
    inaccessible: u64,
    latest: Option<ResourceTelemetrySnapshot>,
    ring: Ring,
    subscribers: usize,
    /// Stops the reading that goes on while somebody subscribes.
    live: Option<CancellationToken>,
}

pub struct Monitor {
    env: Need<Env>,
    server_pid: u32,
    /// Held for a whole reading: readings do not overlap.
    core: Mutex<Core>,
    state: Mutex<State>,
    changes: broadcast::Sender<ResourceTelemetrySnapshot>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn die(error: impl std::fmt::Display) -> RpcError {
    RpcError::Die(error.to_string())
}

fn encoded(value: impl serde::Serialize) -> Result<Value, RpcError> {
    serde_json::to_value(value).map_err(die)
}

/// Upstream learns this from its desktop app; without one it is unknown.
fn unknown_power(read_at: i64) -> HostPowerSnapshot {
    HostPowerSnapshot {
        source: HostPowerSource::Unknown,
        idle: BackgroundBooleanState::Unknown,
        idle_seconds: None,
        locked: BackgroundBooleanState::Unknown,
        suspended: false,
        on_battery: BackgroundBooleanState::Unknown,
        low_power_mode: BackgroundBooleanState::Unknown,
        thermal_state: HostPowerThermalState::Unknown,
        stale: true,
        updated_at: model::instant(read_at),
    }
}

impl State {
    fn health(&self) -> ResourceTelemetryHealth {
        ResourceTelemetryHealth {
            native: ResourceTelemetrySourceHealth {
                status: self.status,
                last_sample_at: EffectOption(self.last_sample_at.map(model::instant)),
                last_error: EffectOption(self.last_error.clone()),
            },
            desktop: ResourceTelemetrySourceHealth {
                status: Status::Unavailable,
                last_sample_at: EffectOption(None),
                // The app reads "Desktop only" off this sentence.
                last_error: EffectOption(
                    TrimmedNonEmptyString::new(
                        "Desktop telemetry descriptor is unavailable in 'web' mode.",
                    )
                    .ok(),
                ),
            },
            sidecar_version: EffectOption(None),
            sidecar_pid: EffectOption(None),
            restart_count: self.restarts,
            collection_duration_micros: self.micros,
            scanned_process_count: self.scanned,
            retained_process_count: self.retained,
            inaccessible_process_count: self.inaccessible,
        }
    }

    fn interval(&self) -> u64 {
        match self.subscribers {
            0 => 0,
            _ => SAMPLE_INTERVAL_MS,
        }
    }

    fn snapshot(
        &self,
        read_at: i64,
        deltas: &[model::Delta],
        counters: Counters,
    ) -> ResourceTelemetrySnapshot {
        ResourceTelemetrySnapshot {
            read_at: model::instant(read_at),
            sample_interval_ms: self.interval(),
            processes: deltas.iter().map(|delta| delta.process.clone()).collect(),
            groups: model::groups(deltas, counters),
            power: unknown_power(read_at),
            speed_limit_percent: EffectOption(None),
            attribution: ResourceAttributionSnapshot {
                read_at: model::instant(read_at),
                entries: Vec::new(),
            },
            health: self.health(),
        }
    }

    /// What was last read, or before the first reading an empty one.
    fn latest(&mut self, now: i64) -> ResourceTelemetrySnapshot {
        if let Some(latest) = &self.latest {
            return latest.clone();
        }
        let empty = self.snapshot(now, &[], Counters::default());
        self.latest = Some(empty.clone());
        empty
    }
}

impl Monitor {
    pub fn new(env: Need<Env>, server_pid: u32, sampler: Box<dyn Sampler>) -> Arc<Self> {
        Arc::new(Self {
            env,
            server_pid,
            core: Mutex::new(Core {
                sampler,
                previous: Previous::new(),
                counters: Counters::default(),
                sequence: 0,
            }),
            state: Mutex::new(State {
                status: Status::Healthy,
                last_sample_at: None,
                last_error: None,
                restarts: 0,
                micros: 0,
                scanned: 0,
                retained: 0,
                inaccessible: 0,
                latest: None,
                ring: Ring::default(),
                subscribers: 0,
                live: None,
            }),
            changes: broadcast::channel(BACKLOG).0,
        })
    }

    /// Tells subscribers the health of a reading that gave nothing new.
    fn publish_health(&self, state: &mut State) {
        let health = state.health();
        let now = self.env.get().clock.now_millis();
        let mut latest = state.latest(now);
        latest.health = health;
        state.latest = Some(latest.clone());
        if state.subscribers > 0 {
            let _ = self.changes.send(latest);
        }
    }

    /// Reads the machine once. Gives nothing when it could not be read.
    /// Reads files: not for an async worker.
    fn sample_now(&self) -> Option<ResourceTelemetrySnapshot> {
        let clock = &self.env.get().clock;
        let mut core = lock(&self.core);
        let started = clock.monotonic();
        let reading = match core.sampler.read(self.server_pid) {
            Ok(reading) => reading,
            Err(error) => {
                tracing::warn!(%error, "the processes could not be read");
                let mut state = lock(&self.state);
                state.status = Status::Degraded;
                state.last_error = TrimmedNonEmptyString::new(error).ok();
                self.publish_health(&mut state);
                return None;
            }
        };
        let now = clock.now_millis();
        core.sequence += 1;
        let sample = Sample {
            sequence: core.sequence,
            sampled_at_unix_ms: now,
            collection_duration_micros: u64::try_from((clock.monotonic() - started).as_micros())
                .unwrap_or(u64::MAX),
            scanned_process_count: reading.scanned,
            inaccessible_process_count: reading.inaccessible,
            processes: reading.processes,
        };
        let (deltas, next) = model::merge(self.server_pid, &sample, &core.previous);
        let previous = std::mem::replace(&mut core.previous, next);
        let Core {
            previous: next,
            counters,
            ..
        } = &mut *core;
        model::count(counters, &deltas, next, &previous);

        let mut state = lock(&self.state);
        state.status = Status::Healthy;
        state.last_error = None;
        state.last_sample_at = Some(now);
        state.micros = sample.collection_duration_micros;
        state.scanned = sample.scanned_process_count;
        state.retained = sample.processes.len() as u64;
        state.inaccessible = sample.inaccessible_process_count;
        state.ring.push(Arc::new(sample));
        let snapshot = state.snapshot(now, &deltas, core.counters);
        state.latest = Some(snapshot.clone());
        if state.subscribers > 0 {
            let _ = self.changes.send(snapshot.clone());
        }
        Some(snapshot)
    }

    /// The processes as they are now, or nothing if they cannot be read.
    pub(crate) async fn refresh(self: &Arc<Self>) -> Option<ResourceTelemetrySnapshot> {
        let monitor = Arc::clone(self);
        tokio::task::spawn_blocking(move || monitor.sample_now())
            .await
            .inspect_err(|error| tracing::warn!(%error, "a reading of the processes failed"))
            .ok()
            .flatten()
    }

    pub(crate) fn server_pid(&self) -> u32 {
        self.server_pid
    }

    async fn read_live(self: Arc<Self>, stop: CancellationToken) {
        while !stop.is_cancelled() {
            self.refresh().await;
            tokio::select! {
                () = stop.cancelled() => return,
                () = self.env.get().clock.sleep(SAMPLE_INTERVAL) => {}
            }
        }
    }

    /// Keeps the readings coming until the answer is dropped.
    fn watch(
        self: &Arc<Self>,
    ) -> (
        Watching,
        ResourceTelemetrySnapshot,
        broadcast::Receiver<ResourceTelemetrySnapshot>,
    ) {
        let mut state = lock(&self.state);
        // Before the first reading this subscriber causes.
        let changes = self.changes.subscribe();
        let latest = state.latest(self.env.get().clock.now_millis());
        state.subscribers += 1;
        if state.subscribers == 1 {
            let stop = CancellationToken::new();
            state.live = Some(stop.clone());
            tokio::spawn(Arc::clone(self).read_live(stop));
        }
        (Watching(Arc::clone(self)), latest, changes)
    }

    /// The window of the ring with what the page is told beside it.
    async fn build(
        &self,
        window_ms: u64,
        bucket_ms: u64,
        since: Option<u64>,
    ) -> Result<(i64, history::History, u64, ResourceTelemetryHealth), RpcError> {
        let now = self.env.get().clock.now_millis();
        let (window_ms, bucket_ms) = history::normalize(window_ms, bucket_ms);
        let (samples, interval, health) = {
            let state = lock(&self.state);
            let samples = state.ring.window(window_ms, now);
            (samples, state.interval(), state.health())
        };
        let server = self.server_pid;
        let build = move || history::build(now, window_ms, bucket_ms, since, server, &samples);
        let built = tokio::task::spawn_blocking(build).await.map_err(die)?;
        Ok((now, built, interval, health))
    }

    /// `server.getResourceTelemetryHistory`.
    pub async fn history(&self, request: RpcRequest) -> Result<Value, RpcError> {
        let input: ResourceTelemetryHistoryInput =
            serde_json::from_value(request.payload).map_err(die)?;
        let since = input.since_timestamp.flatten();
        let (now, built, interval, health) =
            self.build(input.window_ms, input.bucket_ms, since).await?;
        encoded(telemetry_history(now, built, interval, health))
    }

    /// `server.getProcessResourceHistory` (`ProcessResourceMonitor.ts`).
    pub async fn process_history(&self, request: RpcRequest) -> Result<Value, RpcError> {
        let input: ServerProcessResourceHistoryInput =
            serde_json::from_value(request.payload).map_err(die)?;
        let since = input.since_timestamp.flatten();
        let (now, built, interval, health) =
            self.build(input.window_ms, input.bucket_ms, since).await?;
        encoded(process_history(now, built, interval, health))
    }

    /// `server.retryResourceTelemetry`: there is something to try again only
    /// after a reading failed.
    pub fn retry(self: &Arc<Self>) -> Result<Value, RpcError> {
        let now = self.env.get().clock.now_millis();
        let (accepted, snapshot) = {
            let mut state = lock(&self.state);
            let accepted = !matches!(state.status, Status::Healthy | Status::Starting);
            let snapshot = state.latest(now);
            if accepted {
                state.restarts += 1;
                state.status = Status::Healthy;
                state.last_error = None;
                // As after a restart of upstream's sidecar.
                state.ring.clear();
                self.publish_health(&mut state);
            }
            (accepted, snapshot)
        };
        if accepted {
            let monitor = Arc::clone(self);
            tokio::spawn(async move { monitor.refresh().await });
        }
        encoded(ResourceTelemetryRetryResult { accepted, snapshot })
    }
}

fn telemetry_history(
    now: i64,
    built: history::History,
    interval: u64,
    health: ResourceTelemetryHealth,
) -> ResourceTelemetryHistory {
    ResourceTelemetryHistory {
        read_at: model::instant(now),
        window_ms: built.window_ms,
        bucket_ms: built.bucket_ms,
        sample_interval_ms: interval,
        retained_sample_count: built.retained_sample_count,
        buckets: built.buckets,
        top_processes: built.top_processes,
        health,
        incremental: built.incremental.then_some(Some(true)),
    }
}

fn process_history(
    now: i64,
    built: history::History,
    interval: u64,
    health: ResourceTelemetryHealth,
) -> ServerProcessResourceHistoryResult {
    let top: Vec<ServerProcessResourceHistorySummary> = built
        .top_processes
        .into_iter()
        .filter_map(|one| {
            let pid = one.identity.pid;
            let key = format!("{pid}:{}", one.identity.start_time_ms);
            let command = [one.command.as_str(), one.name.as_str(), "unknown"]
                .into_iter()
                .find_map(|text| TrimmedNonEmptyString::new(text).ok())?;
            #[allow(clippy::cast_precision_loss)]
            let seconds = one.cpu_time_ms as f64 / 1_000.0;
            Some(ServerProcessResourceHistorySummary {
                process_key: TrimmedNonEmptyString::new(key).ok()?,
                pid,
                ppid: one.ppid,
                command: command.clone(),
                name: Some(command),
                depth: one.depth,
                is_server_root: one.category
                    == talia_contracts_rpc::ResourceTelemetryProcessCategory::Server,
                first_seen_at: one.first_seen_at,
                last_seen_at: one.last_seen_at,
                current_cpu_percent: one.current_cpu_percent,
                avg_cpu_percent: one.avg_cpu_percent,
                max_cpu_percent: one.max_cpu_percent,
                cpu_seconds_approx: seconds.into(),
                current_rss_bytes: one.current_rss_bytes,
                max_rss_bytes: one.peak_rss_bytes,
                sample_count: one.sample_count,
            })
        })
        .collect();
    let seconds = top
        .iter()
        .fold(0.0, |total, one| total + one.cpu_seconds_approx.get());
    let buckets = built
        .buckets
        .into_iter()
        .map(|one| ServerProcessResourceHistoryBucket {
            started_at: one.started_at,
            ended_at: one.ended_at,
            avg_cpu_percent: one.avg_cpu_percent,
            max_cpu_percent: one.max_cpu_percent,
            max_rss_bytes: one.max_rss_bytes,
            max_process_count: one.max_process_count,
        })
        .collect();
    let error =
        health
            .native
            .last_error
            .0
            .map(|message| ServerProcessResourceHistoryResultErrorValue {
                failure_tag:
                    ServerProcessResourceHistoryFailureTag::ProcessDiagnosticsQueryFailedError,
                message,
            });
    ServerProcessResourceHistoryResult {
        read_at: model::instant(now),
        window_ms: built.window_ms,
        bucket_ms: built.bucket_ms,
        sample_interval_ms: interval,
        retained_sample_count: built.retained_sample_count,
        total_cpu_seconds_approx: seconds.into(),
        buckets,
        top_processes: top,
        error: EffectOption(error),
        incremental: built.incremental.then_some(Some(true)),
    }
}

/// Counts a subscriber off; the last one stops the readings.
struct Watching(Arc<Monitor>);

impl Drop for Watching {
    fn drop(&mut self) {
        let mut state = lock(&self.0.state);
        state.subscribers = state.subscribers.saturating_sub(1);
        if state.subscribers == 0
            && let Some(stop) = state.live.take()
        {
            stop.cancel();
        }
    }
}

/// `subscribeResourceTelemetry`: what was last read, then every reading.
pub struct Subscribe(pub Arc<Monitor>);

#[async_trait]
impl Streaming for Subscribe {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let (_watching, latest, mut changes) = self.0.watch();
        sink.send(vec![encoded(latest)?]).await?;
        loop {
            let changed = tokio::select! {
                () = request.cancelled.cancelled() => return Err(RpcError::Interrupted),
                changed = changes.recv() => changed,
            };
            match changed {
                Ok(snapshot) => sink.send(vec![encoded(snapshot)?]).await?,
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return Ok(()),
            }
        }
    }
}
