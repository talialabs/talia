//! The `machine` of `t3_environment_read`: `HostResources.read` and one sample
//! of `readPressure`, so the levels are those of a first reading, without the
//! hysteresis of a watched one.

use std::fs;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Need, ServerOptions};
use talia_kernel::{Env, HostMachine};

use crate::resources::Resources;

const GIB: f64 = (1u64 << 30) as f64;

pub(crate) struct Load {
    pub resources: Arc<Resources>,
    pub options: Need<ServerOptions>,
    pub env: Need<Env>,
}

#[async_trait]
impl HostMachine for Load {
    async fn machine(&self) -> Option<Value> {
        let resources = Arc::clone(&self.resources);
        let now = self.env.get().clock.now_millis();
        let state = self.options.get().state_dir.clone();
        let read = move || {
            let snapshot = resources.read(now, &state).ok()?;
            let psi = |kind: &str| fs::read_to_string(format!("/proc/pressure/{kind}")).ok();
            let pressure = [psi("memory"), psi("cpu"), psi("io")];
            let load = fs::read_to_string("/proc/loadavg").ok();
            Some(summary(&snapshot, &pressure, load.as_deref()))
        };
        tokio::task::spawn_blocking(read).await.ok().flatten()
    }
}

/// The average of a line of a `/proc/pressure` file.
fn average(text: Option<&str>, kind: &str, window: &str) -> Option<f64> {
    let line = text?.lines().find(|line| line.starts_with(kind))?;
    let mut fields = line.split_ascii_whitespace();
    let value = fields.find_map(|field| field.strip_prefix(window)?.strip_prefix('='))?;
    value.parse().ok()
}

/// 0 none, 1 elevated, 2 severe.
fn grade(value: Option<f64>, elevated: f64, severe: f64) -> usize {
    match value {
        Some(value) if value >= severe => 2,
        Some(value) if value >= elevated => 1,
        _ => 0,
    }
}

/// Upstream `nextPressureLevels` from a calm start. It has no slice of the
/// agents here.
fn summary(snapshot: &Value, pressure: &[Option<String>; 3], load: Option<&str>) -> Value {
    let [memory, cpu, io] = pressure.each_ref().map(Option::as_deref);
    let number = |key: &str| snapshot[key].as_f64();
    let available = number("availableMemoryBytes");
    let total = number("totalMemoryBytes");
    let cpus = number("cpuCount").unwrap_or_default();
    let used = number("cpuUtilization");

    let share = available.zip(total).map(|(free, all)| free / all);
    // Host pressure also rises for a group stalled at a limit of its own.
    let short = share.is_none_or(|share| share < 0.1);
    let memory = match short {
        true => {
            let some = grade(average(memory, "some", "avg10"), 10.0, f64::INFINITY);
            some.max(grade(average(memory, "full", "avg10"), 2.0, 10.0))
        }
        false => 0,
    };

    let waiting = match average(cpu, "some", "avg60") {
        Some(some) => Some(grade(Some(some), 25.0, 60.0)),
        None => {
            let first = load.and_then(|load| load.split(' ').next()?.parse::<f64>().ok());
            let per_cpu = first.filter(|_| cpus > 0.0).map(|load| load / cpus);
            used.and(per_cpu).map(|load| grade(Some(load), 1.5, 3.0))
        }
    };
    // Waiting work is overload only while the CPUs are nearly all busy.
    let idle = used.is_some_and(|used| 1.0 - used >= 0.1);
    let cpu = if idle { 0 } else { waiting.unwrap_or(0) };

    let io = grade(average(io, "full", "avg60"), 10.0, 30.0);
    let free = number("diskFreeBytes");
    let disk = match free.zip(number("diskTotalBytes")) {
        Some((free, all)) if free < (5.0 * GIB).min(all * 0.05) => 2,
        Some((free, all)) if free < (20.0 * GIB).min(all * 0.15) => 1,
        _ => 0,
    };

    let level = |it: usize| ["none", "elevated", "severe"][it];
    let gigabytes = |bytes: f64| (bytes / 1e8).round() / 10.0;
    json!({
        "pressure": {
            "memory": level(memory),
            "cpu": level(cpu),
            "io": level(io),
            "disk": level(disk),
        },
        "cpuCount": snapshot["cpuCount"],
        "cpuUsedPercent": used.map(|used| (used * 100.0).round() as u64),
        "memoryAvailableGb": available.map(gigabytes),
        "memoryTotalGb": total.map(gigabytes),
        "diskFreeGb": free.map(gigabytes),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn psi(some: &str, full: &str) -> Option<String> {
        Some(format!(
            "some avg10={some} avg60={some} avg300=0.00 total=1\nfull avg10={full} avg60={full} avg300=0.00 total=1\n"
        ))
    }

    #[test]
    fn a_busy_machine_reads_as_such() {
        let gib = 1u64 << 30;
        let snapshot = json!({
            "cpuCount": 8, "cpuUtilization": 0.95,
            "availableMemoryBytes": 2 * gib, "totalMemoryBytes": 32 * gib,
            "diskFreeBytes": 10 * gib, "diskTotalBytes": 500 * gib,
        });
        let pressure = [
            psi("20.00", "3.00"),
            psi("70.00", "0.00"),
            psi("0.00", "1.00"),
        ];
        assert_eq!(
            summary(&snapshot, &pressure, None),
            json!({
                "pressure": { "memory": "elevated", "cpu": "severe", "io": "none", "disk": "elevated" },
                "cpuCount": 8,
                "cpuUsedPercent": 95,
                "memoryAvailableGb": 2.1,
                "memoryTotalGb": 34.4,
                "diskFreeGb": 10.7,
            })
        );
        // Idle CPUs: the same waiting is no overload, and plenty of memory
        // leaves the host's memory pressure out.
        let calm = json!({
            "cpuCount": 8, "cpuUtilization": 0.5,
            "availableMemoryBytes": 16 * gib, "totalMemoryBytes": 32 * gib,
        });
        let summed = summary(&calm, &pressure, None);
        assert_eq!(summed["pressure"]["cpu"], "none");
        assert_eq!(summed["pressure"]["memory"], "none");
    }
}
