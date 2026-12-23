//! What the server counted (`talia_prims::meter`), written as effect's
//! `OtlpMetrics.js` writes it: cumulative since the start.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{Value, json};
use talia_prims::meter::{Instrument, Labels};

/// Effect's timer buckets: 0.5 ms doubling, 34 bounds and what is over them.
const BOUNDS: usize = 34;
/// Of all the label sets of one kind. The labels are few by design; this only
/// keeps a mistake from filling the memory.
const MOST_SERIES: usize = 2000;

type Series = (&'static Instrument, Vec<(&'static str, String)>);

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

/// The entry of `series`, unless there is no room for a new one.
fn entry<'a, T: Default>(
    all: &'a mut BTreeMap<Series, T>,
    instrument: &'static Instrument,
    labels: Labels<'_>,
) -> Option<&'a mut T> {
    let labels = labels
        .iter()
        .map(|(name, value)| (*name, (*value).to_owned()))
        .collect();
    let series = (instrument, labels);
    if all.len() >= MOST_SERIES && !all.contains_key(&series) {
        return None;
    }
    Some(all.entry(series).or_default())
}

#[derive(Default)]
pub(crate) struct Metrics {
    counters: BTreeMap<Series, u64>,
    histograms: BTreeMap<Series, Histogram>,
    gauges: BTreeMap<Series, f64>,
}

impl Metrics {
    pub(crate) fn count(&mut self, instrument: &'static Instrument, labels: Labels<'_>) {
        if let Some(count) = entry(&mut self.counters, instrument, labels) {
            *count += 1;
        }
    }

    pub(crate) fn time(
        &mut self,
        instrument: &'static Instrument,
        labels: Labels<'_>,
        took: Duration,
    ) {
        let millis = took.as_secs_f64() * 1000.0;
        let Some(histogram) = entry(&mut self.histograms, instrument, labels) else {
            return;
        };
        let bucket = (0..BOUNDS).find(|at| millis <= bound(*at));
        histogram.buckets[bucket.unwrap_or(BOUNDS)] += 1;
        histogram.count += 1;
        histogram.sum += millis;
        histogram.min = histogram.min.min(millis);
        histogram.max = histogram.max.max(millis);
    }

    pub(crate) fn set(&mut self, instrument: &'static Instrument, labels: Labels<'_>, value: f64) {
        if let Some(gauge) = entry(&mut self.gauges, instrument, labels) {
            *gauge = value;
        }
    }

    /// Every series so far. `start` and `now` are nanoseconds since the epoch.
    pub(crate) fn snapshot(&self, start: &str, now: &str) -> Vec<Value> {
        let point = |labels: &[(&str, String)]| {
            let attributes: Vec<Value> = labels
                .iter()
                .map(|(key, value)| json!({"key": key, "value": {"stringValue": value}}))
                .collect();
            json!({"attributes": attributes, "startTimeUnixNano": start, "timeUnixNano": now})
        };
        let mut metrics: Vec<Value> = Vec::new();
        // Series of one name come one after another, so the last metric takes them.
        let mut add = |instrument: &Instrument, unit: &str, kind: &str, value: Value| {
            if let Some(last) = metrics.last_mut()
                && last["name"] == instrument.name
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
            metrics.push(json!({"name": instrument.name, "description": instrument.description, "unit": unit, kind: data}));
        };
        for ((instrument, labels), count) in &self.counters {
            let mut value = point(labels);
            value["asDouble"] = json!(count);
            add(instrument, "", "sum", value);
        }
        for ((instrument, labels), histogram) in &self.histograms {
            let mut all = vec![("time_unit", "milliseconds".to_owned())];
            all.extend(labels.iter().cloned());
            let mut value = point(&all);
            value["count"] = json!(histogram.count);
            value["min"] = json!(histogram.min);
            value["max"] = json!(histogram.max);
            value["sum"] = json!(histogram.sum);
            value["bucketCounts"] = json!(histogram.buckets.as_slice());
            value["explicitBounds"] = json!((0..BOUNDS).map(bound).collect::<Vec<_>>());
            add(instrument, "ms", "histogram", value);
        }
        for ((instrument, labels), gauge) in &self.gauges {
            let mut all = Vec::new();
            if !instrument.unit.is_empty() {
                all.push(("unit", instrument.unit.to_owned()));
            }
            all.extend(labels.iter().cloned());
            let mut value = point(&all);
            value["asDouble"] = json!(gauge);
            add(instrument, instrument.unit, "gauge", value);
        }
        metrics
    }
}
