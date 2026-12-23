//! The switch, and what the server does at its start and its end.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use talia_app::{Feature, Phase, Registry, ServerOptions};
use talia_kernel::Env;

use crate::{AgentScopes, Host};

/// The environment variable that turns scopes off. Not set, or `1`, they are on,
/// on Linux; empty or `0`, off; any other value, off with a warning. Agents and
/// terminals get it only where it turns them off: see [`is_passed_on`].
pub const SWITCH: &str = "TALIA_AGENT_SCOPES";

/// Whether a program that this server starts gets the switch as the server has
/// it. Where somebody turned the scopes off, by any value but `1`, that holds
/// for all that is started in there too. `1` says nothing that a talia without
/// the variable does not do by itself.
pub fn is_passed_on(value: &OsStr) -> bool {
    value != "1"
}

/// Provides [`AgentScopes`]. First in the list of features: it then starts
/// before any agent and ends after all of them.
pub struct AgentScopeFeature;

/// Whether scopes are on, which they are where nothing is set. Only Linux has
/// systemd.
fn is_on(value: Option<&OsStr>) -> bool {
    let is_on = value.is_none_or(|it| it == "1");
    if !is_on && value.is_some_and(|it| !it.is_empty() && it != "0") {
        tracing::warn!("Agent scopes are off: {SWITCH} is neither 1 nor 0 nor empty");
    }
    is_on && cfg!(target_os = "linux")
}

impl Feature for AgentScopeFeature {
    fn name(&self) -> &'static str {
        "agent-scope"
    }

    fn register(&self, app: &mut Registry) {
        if !is_on(std::env::var_os(SWITCH).as_deref()) {
            crate::owner::take_usual_score(Path::new("/proc"), std::process::id());
            app.provides(Arc::new(AgentScopes::default()));
            return;
        }
        let options = app.needs::<ServerOptions>();
        let env = app.needs::<Env>();
        let scopes = AgentScopes::on(move || Host {
            env: std::env::vars_os().collect(),
            state_dir: options.get().state_dir.clone(),
            cgroups: PathBuf::from("/sys/fs/cgroup"),
            proc: PathBuf::from("/proc"),
            pid: std::process::id(),
            clock: Arc::clone(&env.get().clock),
            uuids: Arc::clone(&env.get().uuids),
        });
        app.provides(Arc::new(scopes.clone()));
        let starting = scopes.clone();
        // Before anything recovers the threads that the agents worked for.
        app.on_start(Phase::Configure, move |_| {
            let scopes = starting.clone();
            async move {
                scopes.start().await;
                Ok(())
            }
        });
        app.on_stop(move || {
            let scopes = scopes.clone();
            async move {
                scopes.close().await;
                Ok(())
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_unless_something_else_than_one_is_set() {
        for value in ["", "0", "true", "yes", "1 "] {
            assert!(!is_on(Some(OsStr::new(value))), "{value:?}");
        }
        for value in [None, Some("1")] {
            assert_eq!(
                is_on(value.map(OsStr::new)),
                cfg!(target_os = "linux"),
                "{value:?}"
            );
        }
    }
}
