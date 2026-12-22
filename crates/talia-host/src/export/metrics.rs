//! The metrics talia counts (`observability/Metrics.ts`), written as effect's
//! `OtlpMetrics.js` writes them: cumulative since the start.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{Value, json};

/// Effect's timer buckets: 0.5 ms doubling, 34 bounds and what is over them.
const BOUNDS: usize = 34;

pub(crate) const REQUESTS: (&str, &str) = (
    "t3_rpc_requests_total",
    "Total RPC requests handled by the websocket RPC server.",
);
pub(crate) const DURATION: (&str, &str) =
    ("t3_rpc_request_duration", "RPC request handling duration.");
pub(crate) const FAILURES: (&str, &str) = (
    "t3_otlp_export_attempt_failures_total",
    "Failed OTLP export attempts by signal and reason. Retries count too, so a dropped batch counts up to four.",
);
const RESIDENT: (&str, &str) = (
    "t3_server_resident_bytes",
    "Resident memory of the server process.",
);
const CPU: (&str, &str) = (
    "t3_server_cpu_utilization",
    "CPU time the server used per second over the last sample; 1 is one full core.",
);

/// A metric's name, description and attributes.
type Series = ((&'static str, &'static str), Vec<(&'static str, String)>);

struct Histogram {
    buckets: [u64; BOUNDS + 1],
    count: u64,
    sum: f64,
    min: f64,
    max: f64,
}

impl Default for Histogram {
    fn default() -> Self {
        Self {
            buckets: [0; BOUNDS + 1],
            count: 0,
            sum: 0.0,
            min: f64::MAX,
            max: f64::MIN,
        }
    }
}

fn bound(at: usize) -> f64 {
    0.5 * 2f64.powi(i32::try_from(at).unwrap_or(0))
}

/// What the process has used, as far as the machine tells.
#[derive(Clone, Copy, Default)]
pub(crate) struct Usage {
    pub resident_bytes: Option<u64>,
    /// Processor time since the process started.
    pub cpu: Option<Duration>,
}

impl Usage {
    /// This process's (Linux).
    pub(crate) fn of_self() -> Self {
        let read = |file: &str| std::fs::read_to_string(file).unwrap_or_default();
        let resident = read("/proc/self/statm")
            .split(' ')
            .nth(1)
            .and_then(|pages| pages.parse::<u64>().ok())
            .map(|pages| pages * rustix::param::page_size() as u64);
        let stat = read("/proc/self/stat");
        // The fields after the name, which may hold spaces; `utime` is the 14th.
        let ticks: Option<u64> = stat.rsplit_once(')').and_then(|(_, fields)| {
            let mut fields = fields.split_whitespace().skip(11);
            Some(fields.next()?.parse::<u64>().ok()? + fields.next()?.parse::<u64>().ok()?)
        });
        let per_second = rustix::param::clock_ticks_per_second().max(1);
        Self {
            resident_bytes: resident,
            cpu: ticks.map(|ticks| Duration::from_millis(ticks * 1000 / per_second)),
        }
    }
}

#[derive(Default)]
pub(crate) struct Metrics {
    counters: BTreeMap<Series, u64>,
    histograms: BTreeMap<Series, Histogram>,
    /// Processor time and the monotonic time at the last snapshot.
    cpu: Option<(Duration, Duration)>,
}

impl Metrics {
    pub(crate) fn count(
        &mut self,
        metric: (&'static str, &'static str),
        attributes: Vec<(&'static str, String)>,
    ) {
        *self.counters.entry((metric, attributes)).or_default() += 1;
    }

    pub(crate) fn time(
        &mut self,
        metric: (&'static str, &'static str),
        attributes: Vec<(&'static str, String)>,
        took: Duration,
    ) {
        let millis = took.as_secs_f64() * 1000.0;
        let histogram = self.histograms.entry((metric, attributes)).or_default();
        let bucket = (0..BOUNDS).find(|at| millis <= bound(*at));
        histogram.buckets[bucket.unwrap_or(BOUNDS)] += 1;
        histogram.count += 1;
        histogram.sum += millis;
        histogram.min = histogram.min.min(millis);
        histogram.max = histogram.max.max(millis);
    }

    /// Every series so far. `start` and `now` are nanoseconds since the epoch,
    /// `elapsed` the monotonic time.
    pub(crate) fn snapshot(
        &mut self,
        start: &str,
        now: &str,
        elapsed: Duration,
        usage: Usage,
    ) -> Vec<Value> {
        let point = |attributes: &[(&str, String)]| {
            let attributes: Vec<Value> = attributes
                .iter()
                .map(|(key, value)| json!({"key": key, "value": {"stringValue": value}}))
                .collect();
            json!({"attributes": attributes, "startTimeUnixNano": start, "timeUnixNano": now})
        };
        let mut metrics: Vec<Value> = Vec::new();
        // Series of one name come one after another, so the last metric takes them.
        let mut add = |name: &str, about: &str, unit: &str, kind: &str, value: Value| {
            if let Some(last) = metrics.last_mut()
                && last["name"] == name
                && let Some(points) = last[kind]["dataPoints"].as_array_mut()
            {
                points.push(value);
                return;
            }
            let mut data = json!({"dataPoints": [value]});
            if kind == "sum" {
                data = json!({"aggregationTemporality": 2, "isMonotonic": true, "dataPoints": data["dataPoints"]});
            } else if kind == "histogram" {
                data = json!({"aggregationTemporality": 2, "dataPoints": data["dataPoints"]});
            }
            metrics.push(json!({"name": name, "description": about, "unit": unit, kind: data}));
        };
        for (((name, about), attributes), count) in &self.counters {
            let mut value = point(attributes);
            value["asDouble"] = json!(count);
            add(name, about, "", "sum", value);
        }
        for (((name, about), attributes), histogram) in &self.histograms {
            let mut all = vec![("time_unit", "milliseconds".to_owned())];
            all.extend(attributes.iter().cloned());
            let mut value = point(&all);
            value["count"] = json!(histogram.count);
            value["min"] = json!(histogram.min);
            value["max"] = json!(histogram.max);
            value["sum"] = json!(histogram.sum);
            value["bucketCounts"] = json!(histogram.buckets.as_slice());
            value["explicitBounds"] = json!((0..BOUNDS).map(bound).collect::<Vec<_>>());
            add(name, about, "ms", "histogram", value);
        }
        if let Some(bytes) = usage.resident_bytes {
            let mut value = point(&[("unit", "By".to_owned())]);
            value["asDouble"] = json!(bytes);
            add(RESIDENT.0, RESIDENT.1, "By", "gauge", value);
        }
        if let Some(cpu) = usage.cpu {
            if let Some((cpu_before, then)) = self.cpu
                && elapsed > then
            {
                let used = cpu.saturating_sub(cpu_before).as_secs_f64();
                let mut value = point(&[]);
                value["asDouble"] = json!(used / (elapsed - then).as_secs_f64());
                add(CPU.0, CPU.1, "", "gauge", value);
            }
            self.cpu = Some((cpu, elapsed));
        }
        metrics
    }
}
