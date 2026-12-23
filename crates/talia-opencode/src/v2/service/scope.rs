//! Where the new service runs. It is the user's and stays when talia ends, but
//! as a service of systemd talia takes along whatever its control group holds.
//! Agents get scopes only where that is switched on (`talia-agent-scope`), so
//! this one asks for its own.

use std::ffi::OsStr;
use std::time::Duration;

use talia_prims::timeout;

use crate::adapter::Instance;
use crate::process::{self, Env};

const PROBE: Duration = Duration::from_secs(5);

const REFUSED: &str = "The new service would end with this server, as systemd gives it no scope of its own; the old one runs on.";

/// `command` in a scope of its own, or as it is where it outlives talia without
/// one. Nothing may be stopped after an error.
pub(super) async fn apart(
    instance: &Instance,
    command: Vec<String>,
    env: &Env,
) -> Result<Vec<String>, String> {
    if let Some(mut scoped) = scope(instance, env).await {
        scoped.extend(command);
        return Ok(scoped);
    }
    if is_a_unit(&instance.host.process_env) {
        return Err(REFUSED.to_owned());
    }
    Ok(command)
}

/// What goes before a command for a scope, if one can be made: the command
/// takes the place of `systemd-run` and keeps its process id.
async fn scope(instance: &Instance, env: &Env) -> Option<Vec<String>> {
    if env.get(OsStr::new("XDG_RUNTIME_DIR"))?.is_empty() {
        return None;
    }
    let program = super::resolve("systemd-run", &instance.host.process_env)?;
    let id = instance.host.env.uuids.v4();
    let unit = format!(
        "--unit=talia-opencode-service-{}",
        id.get(..8).unwrap_or(&id)
    );
    let args = [
        "--user",
        "--scope",
        "--quiet",
        "--collect",
        "--no-ask-password",
    ];
    let probe = [&args[..], &["--", "echo", "made"]].concat();
    let probe = process::run(&program, &probe, env);
    let made = timeout(&*instance.host.env.clock, PROBE, probe).await;
    if !matches!(&made, Some(Ok(said)) if said.trim() == "made") {
        tracing::warn!(?made, "systemd made no scope for the OpenCode service");
        return None;
    }
    let args = args.into_iter().chain([unit.as_str(), "--"]);
    Some(
        std::iter::once(program)
            .chain(args.map(str::to_owned))
            .collect(),
    )
}

/// Whether systemd started this process as a unit's own, whose end ends all
/// that it left. What such a process starts inherits the variables, but not
/// the process id; before systemd 248 it is not told apart.
fn is_a_unit(process_env: &Env) -> bool {
    process_env.contains_key(OsStr::new("INVOCATION_ID"))
        && process_env
            .get(OsStr::new("SYSTEMD_EXEC_PID"))
            .is_none_or(|pid| *pid == *std::process::id().to_string())
}
