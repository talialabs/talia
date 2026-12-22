//! The only code here that deletes installs (`deviceToolMaintenance.ts`):
//! upstream's own script, run with `node` as upstream runs it. It keeps the
//! required version, the newest other one and whatever a running program still
//! uses, under a lock folder, and does nothing before the required one is
//! complete.

use std::path::Path;
use std::time::Duration;

use serde_json::json;

use crate::env::{HostEnv, RunOptions};
use crate::toolchain::Tool;

/// `apps/server/src/device/deviceToolMaintenance.raw.cjs` of the pin (MIT).
const SCRIPT: &str = include_str!("deviceToolMaintenance.cjs");

/// Removes versions of `tool` below `<base>/tools` that nothing needs. A
/// failure is ignored: an old install left behind costs only disk.
pub async fn prune(env: &HostEnv, node: &str, base_dir: &Path, tool: Tool) {
    let root = json!(base_dir.join("tools").to_string_lossy());
    let specs = json!([[tool.name(), tool.version()]]);
    let script = format!(
        "{SCRIPT}\npruneTools({root}, {specs}, false).catch(error => {{ console.error(error.message); process.exitCode = 1; }});"
    );
    let ran = env
        .run(
            &env.vars,
            node,
            &["-e", &script],
            RunOptions {
                timeout: Duration::from_secs(60),
                ..RunOptions::default()
            },
        )
        .await;
    if ran.code != 0 {
        tracing::warn!(
            tool = tool.name(),
            code = ran.code,
            "device tool maintenance failed"
        );
    }
}
