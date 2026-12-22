//! What the app asks about the machine the server runs on.

mod agent_mcp;

use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::Arc;

use talia_app::{Feature, Registry, RpcError, RpcRequest};
use talia_kernel::SettingsReader;

/// The environment and home of the server's process, handed in so that tests
/// never touch the real ones.
#[derive(Clone, Debug)]
pub struct Machine {
    pub env: std::collections::BTreeMap<std::ffi::OsString, std::ffi::OsString>,
    pub home: PathBuf,
}

impl Machine {
    /// This process's.
    pub fn current() -> Self {
        Self::from_env(std::env::vars_os().collect())
    }

    pub fn from_env(
        env: std::collections::BTreeMap<std::ffi::OsString, std::ffi::OsString>,
    ) -> Self {
        let home = env
            .get(OsStr::new("HOME"))
            .filter(|home| !home.is_empty())
            .map(PathBuf::from)
            .or_else(std::env::home_dir)
            .unwrap_or_else(|| PathBuf::from("/"));
        Self { env, home }
    }

    fn var(&self, name: &str) -> Option<String> {
        let value = self.env.get(OsStr::new(name))?;
        value.to_str().map(str::to_owned)
    }
}

pub struct HostFeature(pub Machine);

impl Default for HostFeature {
    fn default() -> Self {
        Self(Machine::current())
    }
}

fn lost(error: tokio::task::JoinError) -> RpcError {
    RpcError::Die(error.to_string())
}

impl Feature for HostFeature {
    fn name(&self) -> &'static str {
        "host"
    }

    fn register(&self, app: &mut Registry) {
        let settings = app.needs::<dyn SettingsReader>();
        let machine = Arc::new(self.0.clone());
        app.unary("tools.agentMcpServers", move |_: RpcRequest| {
            let (settings, machine) = (settings.clone(), Arc::clone(&machine));
            async move {
                let settings = settings.get().current();
                tokio::task::spawn_blocking(move || agent_mcp::list(&settings, &machine))
                    .await
                    .map_err(lost)
            }
        });
    }
}
