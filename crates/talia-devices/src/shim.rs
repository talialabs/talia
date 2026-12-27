//! The command agents drive a device with (`AgentDeviceShim.ts`): a script
//! that runs `agentDeviceLauncher.mjs`, which is upstream's file, with the
//! session and its target flags built in. Everything written or removed here is
//! below `<state>/device`.

use std::collections::HashSet;
use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::json;

use crate::agent_target::{config_path, write_config};
use crate::directory;
use crate::env::{HostEnv, RunOptions};
use crate::error::{DeviceError, OperationReason, defect};
use crate::host::{AgentBinding, node_unavailable};
use crate::model::{LOCAL_HOST_ID, LOCAL_HOST_LABEL};
use crate::service::Launchers;
use crate::toolchain::{self, Tool};

const LAUNCHER: &str = include_str!("agentDeviceLauncher.mjs");
const SCRIPT: &str = "agent-device-launcher.mjs";

const STALE_RUNTIME: &str = "This agent-device command is out of date because talia moved or \
                             updated its runtime. Call device_open again for a fresh one.";

/// `agent-device`'s flags that take a value, so the launcher can find the
/// command past them.
const VALUE_FLAGS: &[&str] = &[
    "--activity",
    "--all",
    "--android-device-allowlist",
    "--app",
    "--app-url",
    "--appium-version",
    "--artifact",
    "--artifacts-dir",
    "--aws-app-arn",
    "--aws-device-arn",
    "--aws-interaction-mode",
    "--aws-project-arn",
    "--aws-region",
    "-b",
    "--baseline",
    "--bearer-token",
    "--bundle-url",
    "--button",
    "--capture-backend",
    "--config",
    "--count",
    "--crop-on",
    "--custom-network",
    "-d",
    "--daemon-auth-token",
    "--daemon-base-url",
    "--daemon-server-mode",
    "--daemon-transport",
    "--delay-ms",
    "--depth",
    "--device",
    "--device-baseline",
    "--device-mode",
    "--device-orientation",
    "--dsym",
    "--duration-ms",
    "-e",
    "--env",
    "--form",
    "--fps",
    "--from",
    "--geo-location",
    "--header",
    "--hold-ms",
    "--host",
    "--image-tag",
    "--in-app",
    "--include",
    "--interval-ms",
    "--ios-simulator-device-set",
    "--ios-xctest-derived-data-path",
    "--ios-xctest-env-dir",
    "--ios-xctestrun-file",
    "--jitter-px",
    "--keyframes",
    "--kind",
    "--language",
    "--launch-args",
    "--launch-console",
    "--launch-url",
    "--lease-backend",
    "--lease-id",
    "--level",
    "--listen-host",
    "--locale",
    "--max-minutes",
    "--max-passes",
    "--max-steps",
    "--max-usd",
    "--metro-host",
    "--metro-kind",
    "--metro-port",
    "--needs",
    "--network-profile",
    "--on-error",
    "--os",
    "--os-version",
    "--out",
    "--pattern",
    "--pause-ms",
    "--pick",
    "--pixel-density",
    "--pixels",
    "--plan-digest",
    "--platform",
    "--pointer-count",
    "--port",
    "--probe-timeout-ms",
    "--project-root",
    "--provider",
    "--provider-app",
    "--provider-appium-version",
    "--provider-build",
    "--provider-custom-network",
    "--provider-device-orientation",
    "--provider-device-type",
    "--provider-geo-location",
    "--provider-language",
    "--provider-locale",
    "--provider-network-hosts",
    "--provider-network-profile",
    "--provider-os-version",
    "--provider-project",
    "--provider-session",
    "--provider-session-name",
    "--provider-timezone",
    "--proxy-base-url",
    "--public-base-url",
    "--public-origin",
    "--quality",
    "--reason",
    "--record-as",
    "--remote-config",
    "--reporter",
    "--report-junit",
    "--retention-ms",
    "--retries",
    "--run-id",
    "--runtime-file",
    "-s",
    "--scale",
    "--scope",
    "--screen-mask",
    "--search-path",
    "--serial",
    "--session",
    "--session-isolation",
    "--session-lock",
    "--settle-quiet",
    "--shard-all",
    "--shard-split",
    "--startup-timeout-ms",
    "--state-dir",
    "--status-host",
    "--steps",
    "--steps-file",
    "--surface",
    "--system",
    "--target",
    "--target-app",
    "--template",
    "--tenant",
    "--threshold",
    "--timeout",
    "--timezone",
    "--ttl-ms",
    "--udid",
    "--until",
    "--vendor",
    "--wait",
];

fn quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', r#"'"'"'"#))
}

/// Writes a launcher into `dir` and returns the executable agents run.
fn write(
    state_dir: &Path,
    dir: &Path,
    node: &str,
    entry: &str,
    bound: &[String],
) -> io::Result<PathBuf> {
    directory::ensure(state_dir, dir)?;
    let launcher = dir.join(SCRIPT);
    let options = talia_json::stringify(&json!({
        "entry": entry,
        "bound": bound,
        "valueFlags": VALUE_FLAGS,
        "staleRuntime": STALE_RUNTIME,
        "node": node,
        "platform": if cfg!(target_os = "macos") { "darwin" } else { "linux" },
    }));
    // What it says is read by the agent that runs it.
    let said = talia_agent_names::text(LAUNCHER);
    std::fs::write(&launcher, said.replacen("__options__", &options, 1))?;
    let script = format!(
        "#!/bin/sh\n[ -x {node} ] || {{ echo {stale} >&2; exit 1; }}\nexport \
         ELECTRON_RUN_AS_NODE=1\nexec {node} {launcher} \"$@\"\n",
        node = quoted(node),
        stale = quoted(STALE_RUNTIME),
        launcher = quoted(&launcher.to_string_lossy()),
    );
    let path = dir.join("agent-device");
    std::fs::write(&path, script)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
    Ok(path)
}

/// The launchers of this server's sessions.
pub struct ShimLaunchers {
    pub env: HostEnv,
    pub base_dir: PathBuf,
    pub state_dir: PathBuf,
}

impl ShimLaunchers {
    fn node(&self) -> Result<String, DeviceError> {
        let node = self.env.node().ok_or_else(|| {
            DeviceError::labelled(
                LOCAL_HOST_ID,
                LOCAL_HOST_LABEL,
                node_unavailable("Device automation"),
            )
        })?;
        Ok(node.to_string_lossy().into_owned())
    }

    fn targets(&self) -> PathBuf {
        targets_of(&self.state_dir)
    }
}

fn targets_of(state_dir: &Path) -> PathBuf {
    state_dir.join("device").join("targets")
}

/// Removes every launcher of a server that is starting: sessions live in
/// memory, so each one there is belongs to a previous run.
pub(crate) fn clear_launchers(state_dir: &Path) {
    remove_targets(&targets_of(state_dir), &HashSet::new());
}

/// Removes what `targets` holds but for the `live` sessions. Links are removed,
/// never followed, `targets` itself included.
fn remove_targets(targets: &Path, live: &HashSet<String>) {
    if !std::fs::symlink_metadata(targets).is_ok_and(|meta| meta.is_dir()) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(targets) else {
        return;
    };
    for entry in entries.flatten() {
        if live.contains(&*entry.file_name().to_string_lossy()) {
            continue;
        }
        let removed = match entry.file_type() {
            Ok(kind) if kind.is_dir() => std::fs::remove_dir_all(entry.path()),
            _ => std::fs::remove_file(entry.path()),
        };
        if let Err(error) = removed {
            tracing::debug!(%error, "could not remove an old agent-device launcher");
        }
    }
}

#[async_trait]
impl Launchers for ShimLaunchers {
    async fn configure(
        &self,
        host_id: &str,
        device_id: Option<&str>,
        daemon: &AgentBinding,
    ) -> Result<String, DeviceError> {
        let file = config_path(&self.state_dir, host_id, device_id);
        write_config(
            &self.state_dir,
            &file,
            &daemon.base_url,
            &daemon.token,
            daemon.state_dir.as_deref(),
        )
        .map_err(|error| {
            DeviceError::operation(
                "configure agent",
                OperationReason::SettingsFailed,
                defect("PlatformError", &error.to_string()),
            )
        })?;
        Ok(file.to_string_lossy().into_owned())
    }

    async fn bind(&self, session: &str, target_args: &[String]) -> Result<String, DeviceError> {
        let node = self.node()?;
        let tool = toolchain::ensure(&self.env, &self.base_dir, Tool::Agent)
            .await
            .map_err(|error| {
                DeviceError::operation(
                    "install agent CLI",
                    OperationReason::CommandFailed,
                    defect("DeviceToolInstallError", &error.message()),
                )
            })?;
        let entry = tool.entry_path.to_string_lossy();
        let device = self.state_dir.join("device");
        // The unbound launcher stays current for agents that still call it with
        // flags.
        write(&self.state_dir, &device.join("bin"), &node, &entry, &[])
            .and_then(|_| {
                let dir = self.targets().join(session);
                write(&self.state_dir, &dir, &node, &entry, target_args)
            })
            .map(|path| path.to_string_lossy().into_owned())
            .map_err(|error| {
                tracing::warn!(%error, "could not prepare the agent-device launcher");
                DeviceError::labelled(
                    LOCAL_HOST_ID,
                    LOCAL_HOST_LABEL,
                    "Could not prepare the agent-device launcher.",
                )
            })
    }

    /// Removes the folders of sessions that are over; a link is removed, not
    /// followed.
    async fn prune(&self, live: &HashSet<String>) {
        remove_targets(&self.targets(), live);
    }

    /// Best effort: an unreachable host fails fast in the launcher's connection
    /// check, and only a failed or timed out `close` can leave the device
    /// claimed.
    async fn release(&self, launcher: &str) {
        let (Ok(node), Some(dir)) = (self.node(), Path::new(launcher).parent()) else {
            tracing::warn!(launcher, "could not end the agent-device session");
            return;
        };
        let script = dir.join(SCRIPT).to_string_lossy().into_owned();
        let mut vars = self.env.vars.clone();
        vars.insert("ELECTRON_RUN_AS_NODE".into(), "1".into());
        let options = RunOptions {
            timeout: Some(Duration::from_secs(15)),
            ..RunOptions::default()
        };
        let ran = self
            .env
            .run(&vars, &node, &[&script, "close"], options)
            .await;
        if ran.code != 0 && (ran.code == 124 || !ran.stderr.contains("SESSION_NOT_FOUND")) {
            tracing::warn!(
                launcher,
                code = ran.code,
                "could not end the agent-device session"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashSet};
    use std::ffi::OsString;
    use std::fs;
    use std::path::Path;

    use super::*;

    /// What stands in for `agent-device`: it notes what it was asked.
    const ENTRY: &str = "import { appendFileSync } from 'node:fs';\n\
                         appendFileSync(new URL('asked', import.meta.url), \
                         JSON.stringify(process.argv.slice(2)) + '\\n');";

    fn launchers(base: &Path) -> Option<ShimLaunchers> {
        let vars: BTreeMap<OsString, OsString> = std::env::vars_os().collect();
        let env = HostEnv {
            os: crate::env::Os::current(),
            vars,
            cwd: base.to_owned(),
        };
        env.node()?;
        Some(ShimLaunchers {
            env,
            base_dir: base.to_owned(),
            state_dir: base.join("userdata"),
        })
    }

    #[test]
    fn a_start_removes_the_launchers_and_follows_no_link() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let device = dir.path().join("device");
        let targets = device.join("targets");
        let outside = dir.path().join("outside");
        fs::create_dir_all(targets.join("t3-old"))?;
        fs::create_dir_all(&outside)?;
        fs::write(outside.join("kept"), "")?;
        fs::write(device.join("kept"), "")?;
        std::os::unix::fs::symlink(&outside, targets.join("t3-link"))?;
        clear_launchers(dir.path());
        assert_eq!(fs::read_dir(&targets)?.count(), 0);
        assert!(outside.join("kept").exists() && device.join("kept").exists());
        fs::remove_dir(&targets)?;
        std::os::unix::fs::symlink(&outside, &targets)?;
        clear_launchers(dir.path());
        assert!(outside.join("kept").exists());
        Ok(())
    }

    #[tokio::test]
    async fn a_launcher_keeps_to_its_device_and_goes_with_its_session() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let base = dir.path().canonicalize()?;
        let Some(launchers) = launchers(&base) else {
            return Ok(());
        };
        let tool = toolchain::paths(&base, Tool::Agent, Tool::Agent.version());
        fs::create_dir_all(tool.entry_path.parent().unwrap_or(&base))?;
        fs::write(&tool.entry_path, ENTRY)?;
        fs::write(&tool.sentinel_path, Tool::Agent.version())?;
        fs::create_dir_all(base.join("userdata"))?;

        let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        let daemon = AgentBinding {
            base_url: format!("http://127.0.0.1:{}", listener.local_addr()?.port()),
            token: "secret".to_owned(),
            agent_device_id: None,
            session: None,
            state_dir: None,
            install_directory: None,
        };
        let config = launchers.configure("local", None, &daemon).await?;
        assert_eq!(
            fs::metadata(&config)?.permissions().mode() & 0o777,
            0o600,
            "the daemon's token is the user's alone"
        );

        let bound = ["--udid", "A 'b'", "--config", &config, "--session", "t3-x"];
        let bound: Vec<String> = bound.map(str::to_owned).into();
        let launcher = launchers.bind("t3-x", &bound).await?;
        let run = |args: &[&str]| std::process::Command::new(&launcher).args(args).output();
        let ran = run(&["snapshot", "-i"])?;
        assert!(
            ran.status.success(),
            "{}",
            String::from_utf8_lossy(&ran.stderr)
        );
        let refused = run(&["connect"])?;
        assert!(!refused.status.success());
        assert!(
            String::from_utf8_lossy(&refused.stderr)
                .contains("talia manages this command's connection")
        );
        launchers.release(&launcher).await;

        let asked = fs::read_to_string(tool.entry_path.with_file_name("asked"))?;
        let asked: Vec<Vec<String>> = asked
            .lines()
            .map(serde_json::from_str)
            .collect::<Result<_, _>>()?;
        let with_bound = |first: &[&str]| {
            let mut all: Vec<String> = first.iter().map(|&word| word.to_owned()).collect();
            all.extend(bound.clone());
            all
        };
        assert_eq!(
            asked,
            [with_bound(&["snapshot", "-i"]), with_bound(&["close"])]
        );

        // Pruning keeps the live sessions and follows no link out of its folder.
        let outside = base.join("outside");
        fs::create_dir_all(&outside)?;
        fs::write(outside.join("kept"), "")?;
        let targets = launchers.targets();
        std::os::unix::fs::symlink(&outside, targets.join("t3-link"))?;
        let gone = launchers.bind("t3-gone", &bound).await?;
        launchers.prune(&HashSet::from(["t3-x".to_owned()])).await;
        assert!(Path::new(&launcher).exists());
        assert!(!Path::new(&gone).exists());
        assert!(!targets.join("t3-link").exists());
        assert!(outside.join("kept").exists());
        Ok(())
    }
}
