//! The script a device host is sent over `ssh` (`sshDeviceScript.ts`), and
//! what is made of its answer and its failures (`SshDeviceHost.ts`).

use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use talia_contracts::SshDeviceHostConfig;

use crate::env::HostEnv;
use crate::error::{DeviceError, OperationReason, defect};
use crate::model::{Availability, HostKind, HostSummary, ToolVersions};
use crate::toolchain::{AGENT_VERSION, HUB_VERSION};

use super::command::{Run, SshError, Target, run};

/// `remoteDeviceEnvironment`: what a non-interactive shell does not set up.
const ENVIRONMENT: &str = r#"export PATH="$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
if [ -z "$ANDROID_HOME" ]; then
  if [ -n "$ANDROID_SDK_ROOT" ]; then export ANDROID_HOME="$ANDROID_SDK_ROOT";
  elif [ -d "$HOME/Library/Android/sdk" ]; then export ANDROID_HOME="$HOME/Library/Android/sdk";
  elif [ -d "$HOME/Android/Sdk" ]; then export ANDROID_HOME="$HOME/Android/Sdk"; fi
fi
if [ -n "$ANDROID_HOME" ]; then export PATH="$ANDROID_HOME/platform-tools:$ANDROID_HOME/emulator:$PATH"; fi
if [ -z "$JAVA_HOME" ] && ! java -version >/dev/null 2>&1; then
  for device_java_home in "$HOME/.local/opt/android-studio/jbr" /opt/android-studio/jbr /Applications/Android\ Studio.app/Contents/jbr/Contents/Home "$HOME/Applications/Android Studio.app/Contents/jbr/Contents/Home"; do
    if [ -x "$device_java_home/bin/java" ]; then export JAVA_HOME="$device_java_home"; break; fi
  done
fi
if [ -n "$JAVA_HOME" ]; then export PATH="$JAVA_HOME/bin:$PATH"; fi
"#;

/// Upstream's `sshDevice.raw.cjs`, which installs, starts and stops on the host.
const SCRIPT: &str = include_str!("sshDevice.cjs");

const START_NODE: &str = r#"command -v node >/dev/null 2>&1 || { echo "Node is missing from the non-interactive SSH PATH" >&2; exit 1; }; exec node"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Probe,
    Start,
    AgentStart,
    StopAgent,
    Stop,
}

impl Mode {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Probe => "probe",
            Self::Start => "start",
            Self::AgentStart => "agent-start",
            Self::StopAgent => "stop-agent",
            Self::Stop => "stop",
        }
    }
}

/// `quoteRemoteArg`.
pub(crate) fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

pub(crate) fn command_args(script: &str) -> Vec<String> {
    vec![
        "sh".to_owned(),
        "-c".to_owned(),
        quote(&format!("{ENVIRONMENT}{script}")),
    ]
}

/// `remoteDeviceScript`.
pub(crate) fn remote_script(owner: &str, mode: Mode) -> String {
    let text = |value: &str| talia_json::stringify(&json!(value));
    format!(
        "\nconst owner = {};\nconst mode = {};\nconst hubVersion = {};\nconst agentVersion = {};\n{}{SCRIPT}",
        text(owner),
        text(mode.as_str()),
        text(HUB_VERSION),
        text(AGENT_VERSION),
        crate::maintenance::SCRIPT,
    )
}

/// The folder on a host that is this server's and this host's.
pub(crate) fn owner(environment_id: &str, state_dir: &str, host_id: &str) -> String {
    Sha256::digest(format!("{environment_id}\0{state_dir}\0{host_id}").as_bytes())
        .iter()
        .take(12)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Runs the script in one mode and gives what it printed.
pub(crate) async fn bootstrap(
    env: &HostEnv,
    target: &Target,
    owner: &str,
    mode: Mode,
) -> Result<String, SshError> {
    let timeout = match mode {
        Mode::Start | Mode::AgentStart => Duration::from_millis(1_300_000),
        _ => Duration::from_millis(45_000),
    };
    let mut request = Run::new(timeout);
    request.options = target.identity_args();
    request.remote = command_args(START_NODE);
    request.stdin = Some(remote_script(owner, mode));
    run(env, target, request).await
}

/// Why a host could not be asked.
#[derive(Clone, Debug)]
pub(crate) enum Cause {
    Ssh(SshError),
    /// `ssh` itself refused the connection.
    Connect {
        message: String,
        ssh: SshError,
    },
    Windows(SshError),
    /// The host's answer was not the one the script gives.
    Decode,
}

#[derive(Clone, Debug)]
pub(crate) struct Failure {
    pub(crate) step: &'static str,
    pub(crate) cause: Cause,
}

const WINDOWS: &str = "Connected over SSH, but this host runs Windows, and SSH device hosts \
                       currently need macOS or Linux. To use this machine's devices, run T3 Code \
                       on it and connect to that environment.";

/// The lines the script itself prints, which alone are shown from `stderr`.
const PREREQUISITES: [(&str, &str); 3] = [
    (
        "Node is missing from the non-interactive SSH PATH",
        "Connected over SSH, but Node is not on this host's PATH for non-interactive SSH commands.",
    ),
    (
        "Node 22.12 or newer is required on the device host.",
        "Connected over SSH, but this host's Node is older than 22.12. Install Node 22.12 or newer.",
    ),
    (
        "npm is missing from the non-interactive SSH PATH.",
        "Connected over SSH, but npm is not on this host's PATH for non-interactive SSH commands.",
    ),
];

impl Failure {
    /// The error as upstream's `DeviceHostError` encodes it.
    fn wire(&self, host_id: &str) -> Value {
        let ssh = |error: &SshError| defect("SshCommandError", &error.message);
        let cause = match &self.cause {
            Cause::Ssh(error) => ssh(error),
            Cause::Connect {
                message,
                ssh: error,
            } => json!({
                "name": "SshConnectError", "message": message, "cause": ssh(error),
            }),
            Cause::Windows(error) => json!({
                "name": "SshWindowsHostError", "message": WINDOWS, "cause": ssh(error),
            }),
            Cause::Decode => defect("SchemaError", "Expected a valid JSON string"),
        };
        json!({
            "name": "DeviceHostError",
            "message": format!("Device host {host_id} failed while {}.", self.step),
            "cause": cause,
        })
    }

    /// `sshProbeFailureMessage`.
    fn reason(&self) -> Option<String> {
        let (error, windows) = match &self.cause {
            Cause::Decode => return None,
            Cause::Connect { message, .. } => return Some(message.clone()),
            Cause::Ssh(error) => (error, false),
            Cause::Windows(error) => (error, true),
        };
        let Some(code) = error.exit_code.filter(|code| remote_exit(*code)) else {
            return Some("Could not connect to this host over SSH.".to_owned());
        };
        let prerequisite = (code == 1)
            .then(|| {
                error.stderr.lines().find_map(|line| {
                    PREREQUISITES
                        .iter()
                        .find(|(printed, _)| *printed == line.trim())
                        .map(|(_, shown)| (*shown).to_owned())
                })
            })
            .flatten();
        Some(prerequisite.unwrap_or_else(|| {
            if windows {
                WINDOWS.to_owned()
            } else {
                format!("Connected over SSH, but the device host check failed (exit code {code}).")
            }
        }))
    }

    /// What `device.testHost` answers.
    pub(crate) fn device_error(&self, config: &SshDeviceHostConfig) -> DeviceError {
        let id = config.id.to_string();
        let cause = self.wire(&id);
        match self.reason() {
            Some(reason) => DeviceError::HostUnavailable {
                host_id: id,
                host_label: Some(config.label.to_string()),
                reason,
                cause: Some(cause),
            },
            None => DeviceError::operation("probe host", OperationReason::RequestFailed, cause),
        }
    }
}

/// Whether the exit status is the host's own: `ssh` exits 255 for its
/// failures, and Windows' `ssh.exe` keeps statuses such as 9009.
fn remote_exit(code: i64) -> bool {
    (1..=254).contains(&code) || code == 9009
}

static AUTH: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"^\S+: (?:Permission denied \(|No supported authentication methods)|: Too many authentication failures$",
    )
    .ok()
});

/// Names what `ssh` refused, from its diagnostic lines.
fn connect_failure(config: &SshDeviceHostConfig, error: &SshError) -> Option<String> {
    if error.exit_code != Some(255) {
        return None;
    }
    let lines: Vec<&str> = error.stderr.lines().map(str::trim).collect();
    let find = |matches: &dyn Fn(&str) -> bool| lines.iter().copied().find(|line| matches(line));
    let here = "the machine running this T3 Code server";
    let target = config.target.to_string();
    let plain = |detail: &str| detail.strip_suffix('.').unwrap_or(detail).to_owned();
    if find(&|line| line.contains("REMOTE HOST IDENTIFICATION HAS CHANGED")).is_some() {
        return Some(format!(
            "SSH encountered a changed host key while connecting to {target} from {here}. Connect \
             once with ssh from there to identify the affected host. If the change is expected, \
             remove that host's old key with `ssh-keygen -R`, then verify and accept its new key."
        ));
    }
    if find(&|line| line == "Host key verification failed.").is_some() {
        return Some(format!(
            "SSH encountered an untrusted host key while connecting to {target} from {here}. \
             Connect once with ssh from there to identify the host and verify its key before \
             accepting it."
        ));
    }
    if let Some(detail) = find(&|line| AUTH.as_ref().is_some_and(|pattern| pattern.is_match(line)))
    {
        return Some(format!(
            "SSH login failed while connecting to {target}: {}. SSH from {here} must log in \
             without a prompt.",
            plain(detail)
        ));
    }
    if let Some(detail) = find(&|line| line.starts_with("ssh: Could not resolve hostname ")) {
        return Some(format!(
            "Could not resolve the host name {target} from {here}: {}.",
            plain(detail)
        ));
    }
    let detail = find(&|line| line.starts_with("ssh: connect to host "))?;
    Some(format!(
        "Could not reach {target} from {here}: {}. Check that the host is on, its SSH server is \
         running, and the address and port are right.",
        plain(detail)
    ))
}

/// `cmd` expands only `%OS%` and PowerShell only `$env:OS`; a POSIX shell
/// expands neither to `Windows_NT`. Git Bash expands no Windows variable, but
/// its Node still says `win32`.
async fn is_windows(env: &HostEnv, target: &Target) -> bool {
    let ask = |remote: &[&str]| {
        let mut request = Run::new(Duration::from_secs(15));
        request.options = target.identity_args();
        request.remote = remote.iter().map(|arg| (*arg).to_owned()).collect();
        run(env, target, request)
    };
    let named = ask(&["echo %OS% $env:OS"])
        .await
        .is_ok_and(|said| said.split_whitespace().any(|word| word == "Windows_NT"));
    named
        || ask(&["node", "-p", "process.platform"])
            .await
            .is_ok_and(|said| said.trim() == "win32")
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Probed {
    pub(crate) node_path: String,
    pub(crate) tools: Option<ToolVersions>,
    pub(crate) platforms: Vec<Availability>,
}

/// The host's summary, or why it could not be asked.
pub(crate) async fn probe(
    env: &HostEnv,
    config: &SshDeviceHostConfig,
    owner: &str,
) -> Result<HostSummary, Failure> {
    const STEP: &str = "probe";
    let Some(target) = Target::of(config) else {
        return Err(Failure {
            step: STEP,
            cause: Cause::Ssh(SshError {
                exit_code: None,
                stdout: String::new(),
                stderr: String::new(),
                message: "SSH target is invalid.".to_owned(),
            }),
        });
    };
    let said = match bootstrap(env, &target, owner, Mode::Probe).await {
        Ok(said) => said,
        Err(error) => {
            let cause = if let Some(message) = connect_failure(config, &error) {
                Cause::Connect {
                    message,
                    ssh: error,
                }
            } else if error.exit_code.is_some_and(remote_exit) && is_windows(env, &target).await {
                Cause::Windows(error)
            } else {
                Cause::Ssh(error)
            };
            return Err(Failure { step: STEP, cause });
        }
    };
    let probed: Probed = serde_json::from_str(said.trim()).map_err(|_| Failure {
        step: "reading probe result",
        cause: Cause::Decode,
    })?;
    let installed = |pick: fn(&ToolVersions) -> &crate::model::ToolVersion| {
        probed.tools.as_ref().is_some_and(|tools| {
            let tool = pick(tools);
            tool.installed_versions.contains(&tool.required_version)
        })
    };
    let hub_installed = installed(|tools| &tools.hub);
    let agent_device_installed = installed(|tools| &tools.agent);
    Ok(HostSummary {
        id: config.id.to_string(),
        label: config.label.to_string(),
        kind: HostKind::Ssh,
        tools: probed.tools,
        tool_inspection_error: None,
        hub_installed,
        agent_device_installed,
        platforms: probed.platforms,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::Value;
    use sha2::{Digest as _, Sha256};

    use super::{Mode, owner, remote_script};

    /// The script upstream sends, byte for byte, and the folder it names.
    #[test]
    fn a_host_is_sent_what_upstream_sends() -> anyhow::Result<()> {
        let expected: Value = serde_json::from_str(include_str!("../../tests/expected/ssh.json"))?;
        for mode in [
            Mode::Probe,
            Mode::Start,
            Mode::AgentStart,
            Mode::StopAgent,
            Mode::Stop,
        ] {
            let script = remote_script("0123456789abcdef01234567", mode);
            let digest: String = Sha256::digest(script.as_bytes())
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            assert_eq!(
                expected["scripts"][mode.as_str()],
                digest,
                "{}",
                mode.as_str()
            );
        }
        let of = &expected["owner"];
        let text = |key: &str| of[key].as_str().unwrap_or_default();
        assert_eq!(
            owner(text("environmentId"), text("stateDir"), text("hostId")),
            text("owner")
        );
        Ok(())
    }
}
