//! The `machine` of `t3_environment_read`: `HostResources.read` and
//! `readPressure`.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Need, ServerOptions};
use talia_kernel::{Env, HostMachine};

use crate::pressure::Monitor;
use crate::resources::Resources;

pub(crate) struct Load {
    pub resources: Arc<Resources>,
    pub options: Need<ServerOptions>,
    pub env: Need<Env>,
    pub monitor: Monitor,
}

#[async_trait]
impl HostMachine for Load {
    async fn machine(&self) -> Option<Value> {
        let resources = Arc::clone(&self.resources);
        let now = self.env.get().clock.now_millis();
        let state = self.options.get().state_dir.clone();
        let read = move || resources.read(now, &state).ok();
        let snapshot = tokio::task::spawn_blocking(read).await.ok().flatten()?;
        Some(summary(&snapshot, &self.monitor.read().await))
    }
}

fn summary(snapshot: &Value, pressure: &Value) -> Value {
    let number = |key: &str| snapshot[key].as_f64();
    let gigabytes = |bytes: f64| (bytes / 1e8).round() / 10.0;
    json!({
        "pressure": {
            "memory": pressure["memory"],
            "cpu": pressure["cpu"],
            "io": pressure["io"],
            "disk": pressure["disk"],
        },
        "cpuCount": snapshot["cpuCount"],
        "cpuUsedPercent": number("cpuUtilization").map(|used| (used * 100.0).round() as u64),
        "memoryAvailableGb": number("availableMemoryBytes").map(gigabytes),
        "memoryTotalGb": number("totalMemoryBytes").map(gigabytes),
        "diskFreeGb": number("diskFreeBytes").map(gigabytes),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_machine_is_summed_up() {
        let gib = 1u64 << 30;
        let snapshot = json!({
            "cpuCount": 8, "cpuUtilization": 0.95,
            "availableMemoryBytes": 2 * gib, "totalMemoryBytes": 32 * gib,
            "diskFreeBytes": 10 * gib,
        });
        let pressure = json!({
            "memory": "elevated", "cpu": "severe", "io": "none", "disk": "elevated",
            "heaviestAgents": [],
        });
        assert_eq!(
            summary(&snapshot, &pressure),
            json!({
                "pressure": { "memory": "elevated", "cpu": "severe", "io": "none", "disk": "elevated" },
                "cpuCount": 8,
                "cpuUsedPercent": 95,
                "memoryAvailableGb": 2.1,
                "memoryTotalGb": 34.4,
                "diskFreeGb": 10.7,
            })
        );
    }
}
