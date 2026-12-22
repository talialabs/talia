//! Finding an instance's agent and saying how to run it
//! (`AcpRegistrySupport.inspect` and `resolve`, for a local command).

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use talia_claude::settings::set;
use talia_claude_cli::Command;
use talia_claude_cli::executable::find_on_path;

use crate::settings::{Instance, Source};
use crate::snapshot::Inspection;

const NO_REGISTRY: &str = "Agents from the ACP Registry cannot be installed on this server yet. Add the agent by its own command instead.";
const NO_COMMAND: &str = "Local ACP provider requires an executable.";
const NOT_THERE: &str = "Local ACP executable is not available on this environment's PATH.";

/// The local command, as an absolute path.
fn executable(instance: &Instance) -> Option<PathBuf> {
    let command = instance.expanded(&instance.command_path);
    let found = find_on_path(&command, &instance.env)?;
    Some(std::path::absolute(&found).unwrap_or(found))
}

/// Looks at files, so not on a thread that must not wait.
#[must_use]
pub fn inspect(instance: &Instance) -> Inspection {
    match &instance.source {
        Source::Local if instance.command_path.is_empty() => Inspection::Unconfigured,
        Source::Local if executable(instance).is_none() => Inspection::Missing,
        Source::Local => Inspection::Ready,
        Source::Registry(agent) if agent.is_empty() => Inspection::Unconfigured,
        Source::Registry(_) => Inspection::Unsupported(NO_REGISTRY.to_owned()),
    }
}

/// The agent's process in `cwd`. `extra` is set over the instance's
/// environment.
pub fn command(
    instance: &Instance,
    cwd: &Path,
    extra: &[(String, String)],
) -> Result<Command, &'static str> {
    if instance.source != Source::Local {
        return Err(NO_REGISTRY);
    }
    if instance.command_path.is_empty() {
        return Err(NO_COMMAND);
    }
    let program = executable(instance).ok_or(NOT_THERE)?;
    let mut env = instance.env.clone();
    for (name, value) in extra {
        set(&mut env, name, value.as_str());
    }
    Ok(Command {
        program: program.display().to_string(),
        args: instance.command_args.clone(),
        env,
        cwd: Some(cwd.to_owned()),
    })
}

/// What the agent is told of its client.
#[must_use]
pub fn client_info() -> Value {
    json!({"name": "t3-code", "version": "0.0.0"})
}

/// What a thread's session offers the agent.
#[must_use]
pub fn client_capabilities() -> Value {
    json!({
        "fs": {"readTextFile": false, "writeTextFile": false},
        "terminal": false,
        "plan": {},
        "elicitation": {"form": {}, "url": {}},
        "session": {"notices": {}, "compaction": {}},
    })
}
