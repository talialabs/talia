//! Running `ssh` as upstream does (`packages/ssh/src/command.ts`): the options
//! it is given, and what is said when it fails.

use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use talia_contracts::SshDeviceHostConfig;
use talia_git::RunError;
use tokio_util::sync::CancellationToken;

use crate::env::{HostEnv, RunOptions};

const ERROR_OUTPUT_LIMIT: usize = 4_000;

/// The machine a host's settings name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    pub(crate) destination: String,
    pub(crate) port: Option<u64>,
    pub(crate) identity_file: Option<String>,
}

impl Target {
    /// `None` for a target `ssh` could read as an option or as more than one
    /// word, which the settings' schema refuses too.
    pub(crate) fn of(config: &SshDeviceHostConfig) -> Option<Self> {
        let destination = config.target.to_string();
        if destination.is_empty()
            || destination.starts_with('-')
            || destination.contains(char::is_whitespace)
        {
            return None;
        }
        Some(Self {
            destination,
            port: config.port.flatten(),
            identity_file: config
                .identity_file
                .clone()
                .flatten()
                .map(|file| file.to_string()),
        })
    }

    pub(crate) fn identity_args(&self) -> Vec<String> {
        match &self.identity_file {
            Some(file) => vec!["-i".to_owned(), file.clone()],
            None => Vec::new(),
        }
    }

    /// `baseSshArgs`.
    pub(crate) fn base_args(&self) -> Vec<String> {
        let mut args: Vec<String> = [
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=10",
            // A command of our own is always given or ports are forwarded, so a
            // host alias's RemoteCommand or RequestTTY must not take over.
            "-o",
            "RemoteCommand=none",
            "-o",
            "RequestTTY=no",
        ]
        .map(str::to_owned)
        .into();
        if let Some(port) = self.port {
            args.extend(["-p".to_owned(), port.to_string()]);
        }
        args
    }
}

/// One `ssh` run that is waited for.
pub(crate) struct Run {
    /// Options before the host.
    pub(crate) options: Vec<String>,
    /// What the host is told to run.
    pub(crate) remote: Vec<String>,
    pub(crate) stdin: Option<String>,
    pub(crate) timeout: Duration,
    pub(crate) max_output_bytes: usize,
    /// Ends `ssh` and waits for it.
    pub(crate) cancel: CancellationToken,
    /// Keep the end of a long output, where the final cause usually is.
    pub(crate) keep_tail: bool,
}

impl Run {
    pub(crate) fn new(timeout: Duration) -> Self {
        Self {
            options: Vec::new(),
            remote: Vec::new(),
            stdin: None,
            timeout,
            max_output_bytes: RunOptions::default().max_output_bytes,
            cancel: CancellationToken::new(),
            keep_tail: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SshError {
    pub(crate) exit_code: Option<i64>,
    /// Without the tokens a host's answer holds.
    pub(crate) stdout: String,
    pub(crate) stderr: String,
    pub(crate) message: String,
}

pub(crate) async fn run(env: &HostEnv, target: &Target, run: Run) -> Result<String, SshError> {
    let mut args = target.base_args();
    // Cold installs need a long command budget; a lost connection must fail
    // sooner.
    args.extend(
        [
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=3",
        ]
        .map(str::to_owned),
    );
    args.extend(run.options);
    args.push("--".to_owned());
    args.push(target.destination.clone());
    args.extend(run.remote);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let options = RunOptions {
        timeout: Some(run.timeout),
        stdin: run.stdin.map(String::into_bytes),
        max_output_bytes: run.max_output_bytes,
        cancel: run.cancel,
    };
    let failed = |message: String| SshError {
        exit_code: None,
        stdout: String::new(),
        stderr: String::new(),
        message,
    };
    let output = match env.try_run(&env.vars, "ssh", &args, options).await {
        Ok(output) => output,
        Err(RunError::Timeout(_)) => {
            tracing::warn!(
                host = %target.destination,
                timeout_ms = run.timeout.as_millis(),
                "ssh.command.timedOut"
            );
            return Err(failed(format!(
                "SSH command timed out after {}ms.",
                run.timeout.as_millis()
            )));
        }
        Err(RunError::Spawn(_)) => return Err(failed("spawn ssh ENOENT".to_owned())),
        Err(_) => {
            return Err(failed(format!(
                "Failed to run SSH command for {}.",
                target.destination
            )));
        }
    };
    let code = output.code.map_or(127, i64::from);
    if code == 0 {
        return Ok(output.stdout);
    }
    let stdout = redact(&output.stdout, run.keep_tail);
    // Without this nobody can find out why a first try at a host fails.
    tracing::warn!(
        host = %target.destination,
        exit_code = code,
        stderr = %redact(&output.stderr, run.keep_tail),
        %stdout,
        "ssh.command.failed"
    );
    let message = host_key_message(target, &output.stderr).unwrap_or_else(|| {
        [output.stderr.trim(), stdout.trim()]
            .into_iter()
            .find(|text| !text.is_empty())
            .map_or_else(
                || {
                    format!(
                        "SSH command failed for {} (exit {code}).",
                        target.destination
                    )
                },
                str::to_owned,
            )
    });
    Err(SshError {
        exit_code: Some(code),
        stdout,
        stderr: output.stderr,
        message,
    })
}

/// `redactSshErrorOutput`.
fn redact(output: &str, keep_tail: bool) -> String {
    static SECRET: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(
            r#"(?i)("(?:access_token|bearerToken|credential|pairingToken|token|hubToken)"\s*:\s*")[^"]+(")"#,
        )
        .ok()
    });
    let Some(secret) = SECRET.as_ref() else {
        return String::new();
    };
    let redacted = secret.replace_all(output, "${1}[redacted]${2}");
    let length = redacted.chars().count();
    if length <= ERROR_OUTPUT_LIMIT {
        return redacted.into_owned();
    }
    if keep_tail {
        let tail: String = redacted.chars().skip(length - ERROR_OUTPUT_LIMIT).collect();
        format!("[truncated]\n{tail}")
    } else {
        let head: String = redacted.chars().take(ERROR_OUTPUT_LIMIT).collect();
        format!("{head}\n[truncated]")
    }
}

fn single_quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

fn terminal_arg(value: &str) -> String {
    let safe = !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c));
    if safe {
        value.to_owned()
    } else {
        single_quoted(value)
    }
}

/// `ssh` says this for unknown and changed host keys when it cannot ask. The
/// app never answers host key prompts: the user checks the key in a terminal.
fn host_key_message(target: &Target, stderr: &str) -> Option<String> {
    if !stderr.contains("Host key verification failed") {
        return None;
    }
    let spec = &target.destination;
    let mut command = vec!["ssh".to_owned()];
    if let Some(port) = target.port {
        command.extend(["-p".to_owned(), port.to_string()]);
    }
    command.push(spec.clone());
    let command = command
        .iter()
        .map(|arg| terminal_arg(arg))
        .collect::<Vec<_>>()
        .join(" ");
    let guidance = if stderr.contains("REMOTE HOST IDENTIFICATION HAS CHANGED") {
        format!(
            "The host key for {spec} has changed since it was trusted. Only if you expect this \
             change, remove the old key with the `ssh-keygen -R` command in the output below, run \
             `{command}` in a terminal, check that the new host key fingerprint is the one you \
             expect, then try again."
        )
    } else {
        format!(
            "SSH could not verify the host key for {spec}. Run `{command}` in a terminal, check \
             that the host key fingerprint is the one you expect, then try again."
        )
    };
    Some(format!("{guidance}\n\n{}", stderr.trim()))
}

#[cfg(test)]
mod tests {
    use super::redact;

    #[test]
    fn a_failed_command_shows_no_token() {
        let shown = redact(r#"{"hubToken":"secret","token": "other","port":1}"#, false);
        assert_eq!(
            shown,
            r#"{"hubToken":"[redacted]","token": "[redacted]","port":1}"#
        );
    }
}
