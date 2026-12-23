//! The machine the local devices are on, as the server sees it, and running
//! programs on it. Injected, so a test names its own platform, `PATH` and
//! programs.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use talia_git::{Output, OutputMode, RunError, Spec};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Darwin,
    Linux,
    Other,
}

impl Os {
    pub const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::Darwin
        } else if cfg!(target_os = "linux") {
            Self::Linux
        } else {
            Self::Other
        }
    }
}

#[derive(Clone, Debug)]
pub struct HostEnv {
    pub os: Os,
    pub vars: BTreeMap<OsString, OsString>,
    pub cwd: PathBuf,
}

/// What a finished program said (`DeviceHostReady.run`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ran {
    pub stdout: String,
    pub stderr: String,
    pub code: i64,
}

#[derive(Clone, Debug)]
pub struct RunOptions {
    /// `None` for what the host gives a command that names no limit: 20 s on
    /// this machine, 60 s over `ssh`, as upstream has it.
    pub timeout: Option<Duration>,
    pub stdin: Option<Vec<u8>>,
    pub max_output_bytes: usize,
    /// Ends the program's whole group and waits for it, which dropping the
    /// call does not.
    pub cancel: CancellationToken,
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            timeout: None,
            stdin: None,
            max_output_bytes: 8 * 1024 * 1024,
            cancel: CancellationToken::new(),
        }
    }
}

impl HostEnv {
    pub fn var(&self, name: &str) -> Option<String> {
        self.vars
            .get(OsStr::new(name))
            .map(|value| value.to_string_lossy().into_owned())
    }

    pub fn home(&self) -> String {
        self.var("HOME")
            .or_else(|| self.var("USERPROFILE"))
            .unwrap_or_default()
    }

    /// The first executable file called `command` on `PATH`.
    pub fn which(&self, command: &str) -> Option<PathBuf> {
        if command.contains('/') {
            let path = PathBuf::from(command);
            return is_executable(&path).then_some(path);
        }
        let path = self.var("PATH")?;
        path.split(':')
            .filter(|directory| !directory.is_empty())
            .map(|directory| Path::new(directory).join(command))
            .find(|candidate| is_executable(candidate))
    }

    /// `node` on `PATH`, which upstream's packaged server looks for the same
    /// way. Absolute, as a relative `PATH` entry would otherwise name another
    /// program in whatever folder a launcher is run from.
    pub fn node(&self) -> Option<PathBuf> {
        std::path::absolute(self.which("node")?).ok()
    }

    /// Runs a program and keeps what it said. A program that cannot be started
    /// is code 127, one that runs out of time code 124, as upstream's
    /// `LocalDeviceHost.run` has it.
    pub async fn run(
        &self,
        env: &BTreeMap<OsString, OsString>,
        command: &str,
        args: &[&str],
        options: RunOptions,
    ) -> Ran {
        match self.try_run(env, command, args, options).await {
            Ok(output) => Ran {
                stdout: output.stdout,
                stderr: output.stderr,
                code: output.code.map_or(127, i64::from),
            },
            Err(RunError::Timeout(_)) => Ran {
                stdout: String::new(),
                stderr: String::new(),
                code: 124,
            },
            Err(error) => Ran {
                stdout: String::new(),
                stderr: match error {
                    RunError::Spawn(_) => {
                        format!("ProcessSpawnError: Failed to spawn process {command}")
                    }
                    other => format!("{other:?}"),
                },
                code: 127,
            },
        }
    }

    pub async fn try_run(
        &self,
        env: &BTreeMap<OsString, OsString>,
        command: &str,
        args: &[&str],
        options: RunOptions,
    ) -> Result<Output, RunError> {
        let program = if command.contains('/') {
            PathBuf::from(command)
        } else {
            // Looked up on the child's own `PATH`, which may have the SDK first.
            let scoped = Self {
                vars: env.clone(),
                ..self.clone()
            };
            scoped.which(command).ok_or_else(|| {
                RunError::Spawn(std::io::Error::from(std::io::ErrorKind::NotFound))
            })?
        };
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        talia_git::run(Spec {
            program: &program,
            args: &args,
            env,
            cwd: Some(&self.cwd),
            stdin: options.stdin.as_deref(),
            timeout: Some(options.timeout.unwrap_or(Duration::from_secs(20))),
            max_output_bytes: options.max_output_bytes,
            output_mode: OutputMode::Error,
            truncated_marker: "",
            stop_at_limit: false,
            cancel: &options.cancel,
            on_stdout: None,
            on_stderr: None,
            on_spawn: None,
            ends_group: false,
        })
        .await
    }
}

pub fn is_executable(path: &Path) -> bool {
    std::fs::metadata(path)
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Component, PathBuf};

    use super::{HostEnv, Os};

    #[test]
    fn a_relative_path_entry_gives_an_absolute_node() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let node = dir.path().join("node");
        std::fs::write(&node, "")?;
        std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o755))?;
        // The temporary folder, as it is named from where the tests run.
        let up = std::env::current_dir()?
            .components()
            .filter(|part| matches!(part, Component::Normal(_)))
            .map(|_| "..")
            .collect::<PathBuf>();
        let relative = up.join(dir.path().strip_prefix("/")?);
        let env = HostEnv {
            os: Os::current(),
            vars: BTreeMap::from([("PATH".into(), relative.into())]),
            cwd: dir.path().to_owned(),
        };
        let found = env.node().ok_or_else(|| anyhow::anyhow!("no node"))?;
        assert!(found.is_absolute(), "{}", found.display());
        assert_eq!(found.canonicalize()?, node.canonicalize()?);
        Ok(())
    }
}
