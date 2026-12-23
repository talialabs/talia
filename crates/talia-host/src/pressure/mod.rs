//! Whether memory, the processors, the disk or its IO hold work up
//! (`resourceTelemetry/HostResources.ts`), for the warning in the sidebar
//! (`hostPressureUpdated`) and for `t3_environment_read`.

mod agents;
mod levels;
mod monitor;
mod sampler;

use std::path::PathBuf;
use std::sync::Arc;

use futures_util::stream::{BoxStream, StreamExt as _};
use serde_json::{Map, Value, json};
use talia_agent_scope::AgentScopes;
use talia_app::{ClientSession, ConfigPart, Need, ServerOptions, Want};
use talia_kernel::Env;

use crate::limits::Under;

pub(crate) use monitor::Monitor;

/// Where `/proc` and `/sys` are read from instead of `/`, for tests of a whole
/// server with a made-up load. The agents' processes are always read from the
/// real `/proc`.
pub(crate) const ROOT: &str = "TALIA_PRESSURE_ROOT";

/// The monitor of this machine, `root` standing in for `/`.
pub(crate) fn monitor(
    root: Option<String>,
    env: Need<Env>,
    options: Need<ServerOptions>,
    scopes: Want<AgentScopes>,
) -> Monitor {
    let root = root.filter(|root| !root.is_empty()).map(PathBuf::from);
    let sampler = sampler::Sampler::new(
        Arc::new(Under(root.unwrap_or_else(|| PathBuf::from("/")))),
        Arc::new(sampler::Volumes),
        Arc::new(agents::Here {
            processes: agents::Processes::below(std::process::id()),
            scopes,
        }),
    );
    Monitor::new(sampler, env, options)
}

/// The events of `subscribeServerConfig` for a client that asks with
/// `hostPressure`; nothing is in the snapshot.
pub(crate) struct Events(pub Monitor);

impl ConfigPart for Events {
    fn current(&self, _: &ClientSession, _: &Value) -> Map<String, Value> {
        Map::new()
    }

    fn events(&self, _: &ClientSession, input: &Value) -> BoxStream<'static, Value> {
        if input["hostPressure"] != true {
            return futures_util::stream::empty().boxed();
        }
        self.0
            .readings()
            .map(|payload| json!({"version": 1, "type": "hostPressureUpdated", "payload": payload}))
            .boxed()
    }
}

#[cfg(test)]
mod tests;
