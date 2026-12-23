//! Finding an instance's agent and saying how to run it
//! (`AcpRegistrySupport.inspect` and `resolve`, for a local command).

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use talia_claude::settings::set;
use talia_claude_cli::Command;
use talia_claude_cli::executable::find_on_path;

use crate::agents::Shared;
use crate::claude;
use crate::settings::{Instance, Source};
use crate::snapshot::Inspection;
use crate::spawner::RUN_TEMP;

const NO_REGISTRY: &str = "This server has no ACP Registry.";
const NO_COMMAND: &str = "Local ACP provider requires an executable.";
const NOT_THERE: &str = "Local ACP executable is not available on this environment's PATH.";

/// The local command, as an absolute path.
fn executable(instance: &Instance) -> Option<PathBuf> {
    let command = instance.expanded(&instance.command_path);
    let found = find_on_path(&command, &instance.env)?;
    Some(std::path::absolute(&found).unwrap_or(found))
}

/// Looks at files, so not on a thread that must not wait. Of a registry agent
/// only whether one is named: the rest is [`Agents::inspect`]'s.
#[must_use]
pub fn inspect(instance: &Instance) -> Inspection {
    match &instance.source {
        Source::Local if instance.command_path.is_empty() => Inspection::Unconfigured,
        Source::Local if executable(instance).is_none() => Inspection::Missing,
        Source::Local => Inspection::Ready,
        Source::Registry(agent) if agent.is_empty() => Inspection::Unconfigured,
        Source::Registry(_) => Inspection::Registry {
            version: None,
            documentation: None,
            identity: String::new(),
        },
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
    env.remove(OsStr::new(RUN_TEMP));
    Ok(Command {
        program: program.display().to_string(),
        args: instance.command_args.clone(),
        env,
        cwd: Some(cwd.to_owned()),
    })
}

/// [`command`] for a local agent, else the registry agent's, which may have to
/// be installed first.
pub async fn start(
    shared: &Shared,
    instance: &Arc<Instance>,
    cwd: &Path,
    extra: Vec<(String, String)>,
) -> Result<Command, String> {
    let started = async {
        let Source::Registry(id) = &instance.source else {
            let (instance, cwd) = (Arc::clone(instance), cwd.to_owned());
            let looked = tokio::task::spawn_blocking(move || command(&instance, &cwd, &extra));
            return looked
                .await
                .map_err(|error| error.to_string())?
                .map_err(str::to_owned);
        };
        let agents = shared.agents().ok_or(NO_REGISTRY)?;
        let command = agents.command(instance, id, cwd, &extra).await;
        command.map_err(|refusal| refusal.message)
    };
    let mut command = started.await?;
    // Claude says its work and its subagents only in version 2.
    if instance.is_claude() && !command.env.contains_key(OsStr::new(claude::VERSION_2)) {
        set(&mut command.env, claude::VERSION_2, "1");
    }
    Ok(command)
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
