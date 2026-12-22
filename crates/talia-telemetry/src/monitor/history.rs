//! The readings of the last hour and what the Diagnostics page shows of them
//! (`ResourceTelemetryHistory.ts`, and the ring of
//! `NativeTelemetryClient.ts`). Nothing is written to disk.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use talia_contracts_rpc::{
    ResourceTelemetryHistoryBucket as Bucket, ResourceTelemetryProcess,
    ResourceTelemetryProcessSummary as Summary,
};

use super::model::{self, Counters, Identity, MAX_DELTA_INTERVAL_MS, Previous, Sample};

const MAX_WINDOW_MS: u64 = 60 * 60_000;
const RETENTION_MS: i64 = 60 * 60_000;
const MAX_SAMPLES: usize = 3_600;
/// Processes over all samples, which bounds the memory.
const MAX_ENTRIES: usize = 20_000;

#[derive(Default)]
pub struct Ring {
    samples: VecDeque<Arc<Sample>>,
    entries: usize,
}

impl Ring {
    pub fn push(&mut self, sample: Arc<Sample>) {
        let now = sample.sampled_at_unix_ms;
        // After the clock went back, what was read in what is now the future
        // goes.
        if self
            .samples
            .back()
            .is_some_and(|last| last.sampled_at_unix_ms > now)
        {
            self.samples.retain(|old| old.sampled_at_unix_ms <= now);
            self.entries = self.samples.iter().map(|old| old.processes.len()).sum();
        }
        self.entries += sample.processes.len();
        self.samples.push_back(sample);
        while let Some(oldest) = self.samples.front() {
            let evict = oldest.sampled_at_unix_ms < now - RETENTION_MS
                || self.samples.len() > MAX_SAMPLES
                || self.entries > MAX_ENTRIES;
            if !evict {
                break;
            }
            self.entries -= oldest.processes.len();
            self.samples.pop_front();
        }
    }

    /// The readings of the last `window_ms`.
    pub fn window(&self, window_ms: u64, now: i64) -> Vec<Arc<Sample>> {
        let from = now - i64::try_from(window_ms.min(MAX_WINDOW_MS)).unwrap_or(0);
        let inside = |sample: &&Arc<Sample>| {
            sample.sampled_at_unix_ms >= from && sample.sampled_at_unix_ms <= now
        };
        self.samples.iter().filter(inside).cloned().collect()
    }

    pub fn clear(&mut self) {
        self.samples.clear();
        self.entries = 0;
    }
}

/// `normalizeResourceTelemetryHistoryInput`: the window and the bucket.
pub fn normalize(window_ms: u64, bucket_ms: u64) -> (u64, u64) {
    let window = window_ms.clamp(1_000, MAX_WINDOW_MS);
    (window, bucket_ms.clamp(1_000, window))
}

pub struct History {
    pub window_ms: u64,
    pub bucket_ms: u64,
    pub retained_sample_count: u64,
    pub buckets: Vec<Bucket>,
    pub top_processes: Vec<Summary>,
    /// Only the buckets that can have changed since the time asked about.
    pub incremental: bool,
}

/// All processes of one reading in the window.
struct Total {
    at: i64,
    cpu_percent: f64,
    rss_bytes: u64,
    process_count: u64,
    io_read_bytes: u64,
    io_write_bytes: u64,
}

struct Accumulator {
    first_seen_at: talia_contracts::DateTimeUtc,
    latest: ResourceTelemetryProcess,
    cpu_percent_total: f64,
    max_cpu_percent: f64,
    cpu_time_ms: u64,
    peak_rss_bytes: u64,
    io_read_bytes: u64,
    io_write_bytes: u64,
    sample_count: u64,
}

fn aligned(millis: i64, bucket_ms: i64) -> i64 {
    millis.div_euclid(bucket_ms) * bucket_ms
}

#[allow(clippy::cast_precision_loss)]
fn summaries(found: Vec<Accumulator>) -> Vec<Summary> {
    let mut top: Vec<Summary> = found
        .into_iter()
        .map(|one| {
            let latest = one.latest;
            Summary {
                identity: latest.identity,
                ppid: latest.ppid,
                depth: latest.depth,
                name: latest.name,
                command: latest.command,
                category: latest.category,
                first_seen_at: one.first_seen_at,
                last_seen_at: latest.last_seen_at,
                current_cpu_percent: latest.cpu_percent,
                avg_cpu_percent: (one.cpu_percent_total / one.sample_count as f64).into(),
                max_cpu_percent: one.max_cpu_percent.into(),
                cpu_time_ms: one.cpu_time_ms,
                current_rss_bytes: latest.resident_bytes,
                peak_rss_bytes: one.peak_rss_bytes,
                io_read_bytes: one.io_read_bytes,
                io_write_bytes: one.io_write_bytes,
                io_semantics: latest.io_semantics,
                sample_count: one.sample_count,
            }
        })
        .collect();
    top.sort_by_key(|one| std::cmp::Reverse((one.cpu_time_ms, one.peak_rss_bytes)));
    top
}

/// The grid of buckets over the window. The totals are in time order.
#[allow(clippy::cast_precision_loss)]
fn buckets(totals: &[Total], from: i64, now: i64, bucket_ms: i64) -> Vec<Bucket> {
    let mut found = Vec::new();
    let mut index = 0;
    let mut start = from;
    while start < now {
        let end = now.min(aligned(start, bucket_ms) + bucket_ms);
        let last = end == now;
        while totals.get(index).is_some_and(|total| total.at < start) {
            index += 1;
        }
        let (mut count, mut cpu_total, mut max_cpu) = (0_u32, 0.0, 0.0_f64);
        let (mut max_rss, mut max_processes, mut read, mut written) = (0, 0, 0, 0);
        while let Some(total) = totals.get(index) {
            let beyond = match last {
                true => total.at > end,
                false => total.at >= end,
            };
            if beyond {
                break;
            }
            count += 1;
            cpu_total += total.cpu_percent;
            max_cpu = max_cpu.max(total.cpu_percent);
            max_rss = max_rss.max(total.rss_bytes);
            max_processes = max_processes.max(total.process_count);
            read += total.io_read_bytes;
            written += total.io_write_bytes;
            index += 1;
        }
        let average = match count {
            0 => 0.0,
            count => cpu_total / f64::from(count),
        };
        found.push(Bucket {
            started_at: model::instant(start),
            ended_at: model::instant(end),
            avg_cpu_percent: average.into(),
            max_cpu_percent: max_cpu.into(),
            max_rss_bytes: max_rss,
            io_read_bytes: read,
            io_write_bytes: written,
            max_process_count: max_processes,
        });
        start = end;
    }
    found
}

/// `Math.round` of a part of a counter's rise.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn part(value: u64, fraction: f64) -> u64 {
    (value as f64 * fraction).round() as u64
}

/// `buildResourceTelemetryHistory`. The readings need not be in order.
#[allow(clippy::cast_precision_loss)]
pub fn build(
    read_at: i64,
    window_ms: u64,
    bucket_ms: u64,
    since: Option<u64>,
    server_pid: u32,
    samples: &[Arc<Sample>],
) -> History {
    let (window_ms, bucket_ms) = normalize(window_ms, bucket_ms);
    let bucket = i64::try_from(bucket_ms).unwrap_or(1_000);
    let from = read_at - i64::try_from(window_ms).unwrap_or(0);
    let mut eligible: Vec<&Sample> = samples
        .iter()
        .map(Arc::as_ref)
        .filter(|sample| sample.sampled_at_unix_ms <= read_at)
        .collect();
    eligible.sort_by_key(|sample| sample.sampled_at_unix_ms);
    let first_inside = eligible.partition_point(|sample| sample.sampled_at_unix_ms < from);
    // One reading before the window is what the first inside is compared with.
    let start = first_inside.saturating_sub(1);
    let replayed = eligible.get(start..).unwrap_or_default();
    let earliest = replayed.first().map(|sample| sample.sampled_at_unix_ms);
    let latest = replayed.last().map(|sample| sample.sampled_at_unix_ms);
    let continuous = eligible.len() > first_inside
        && replayed
            .windows(2)
            .all(|pair| pair[1].sequence == pair[0].sequence + 1);

    let horizon = earliest.unwrap_or(from);
    let uncovered = earliest
        .filter(|_| first_inside == 0)
        .map(|at| aligned(at, bucket));
    let latest_slot = latest.map(|at| aligned(at, bucket));
    let mut recomputed = HashSet::from([aligned(from, bucket)]);

    let mut previous = Previous::new();
    let mut totals = Vec::new();
    let mut found: Vec<Accumulator> = Vec::new();
    let mut places: HashMap<Identity, usize> = HashMap::new();
    let mut process_samples = 0_u64;
    let mut before_at: Option<i64> = None;
    for sample in replayed {
        let at = sample.sampled_at_unix_ms;
        // The part of the rise since a reading before the window that falls
        // inside it.
        let fraction = match before_at {
            Some(before) if before < from && at > before => {
                ((at - from) as f64 / (at - before) as f64).clamp(0.0, 1.0)
            }
            _ => 1.0,
        };
        before_at = Some(at);
        let inside = at >= from;
        if inside {
            let slot = aligned(at, bucket);
            let near = at - horizon <= MAX_DELTA_INTERVAL_MS;
            let unseen = || {
                sample
                    .processes
                    .iter()
                    .any(|raw| !previous.contains_key(&(raw.pid, raw.start_time_ms)))
            };
            if !recomputed.contains(&slot) && (fraction < 1.0 || near && unseen()) {
                recomputed.insert(slot);
            }
        }
        let (deltas, next) = model::merge(server_pid, sample, &previous);
        // A process absent from a reading keeps what it was compared with.
        previous.extend(next);
        if !inside {
            continue;
        }
        let all = model::groups(&deltas, Counters::default()).all_t3;
        let (mut read, mut written) = (0, 0);
        let scaled = |value: u64| match fraction < 1.0 {
            true => part(value, fraction),
            false => value,
        };
        process_samples += deltas.len() as u64;
        for delta in deltas {
            let cpu_time_ms = scaled(delta.cpu_time_ms);
            let io_read_bytes = scaled(delta.io_read_bytes);
            let io_write_bytes = scaled(delta.io_write_bytes);
            read += io_read_bytes;
            written += io_write_bytes;
            let process = delta.process;
            let key = model::identity(&process);
            let cpu_percent = process.cpu_percent.get();
            match places.get(&key).and_then(|&at| found.get_mut(at)) {
                Some(one) => {
                    one.cpu_percent_total += cpu_percent;
                    one.max_cpu_percent = one.max_cpu_percent.max(cpu_percent);
                    one.cpu_time_ms += cpu_time_ms;
                    one.peak_rss_bytes = one.peak_rss_bytes.max(process.resident_bytes);
                    one.io_read_bytes += io_read_bytes;
                    one.io_write_bytes += io_write_bytes;
                    one.sample_count += 1;
                    one.latest = process;
                }
                None => {
                    places.insert(key, found.len());
                    found.push(Accumulator {
                        first_seen_at: process.first_seen_at,
                        cpu_percent_total: cpu_percent,
                        max_cpu_percent: cpu_percent,
                        cpu_time_ms,
                        peak_rss_bytes: process.resident_bytes,
                        io_read_bytes,
                        io_write_bytes,
                        sample_count: 1,
                        latest: process,
                    });
                }
            }
        }
        totals.push(Total {
            at,
            cpu_percent: all.current_cpu_percent.get(),
            rss_bytes: all.current_rss_bytes,
            process_count: all.process_count,
            io_read_bytes: read,
            io_write_bytes: written,
        });
    }

    let since = since
        .and_then(|since| i64::try_from(since).ok())
        .filter(|since| (from..=read_at).contains(since));
    let tail = since.map_or(from, |since| from.max(aligned(since, bucket)));
    let full = buckets(&totals, from, read_at, bucket);
    let whole = full.len();
    let mut shown = full;
    if since.is_some() && continuous {
        shown.retain(|one| {
            let started = one.started_at.epoch_millis();
            let slot = aligned(started, bucket);
            uncovered.is_some_and(|end| slot <= end)
                || latest_slot.is_some_and(|last| slot >= last)
                || recomputed.contains(&slot)
                || started >= tail
        });
    }
    History {
        window_ms,
        bucket_ms,
        retained_sample_count: totals.len() as u64 + process_samples,
        incremental: shown.len() < whole,
        buckets: shown,
        top_processes: summaries(found),
    }
}
