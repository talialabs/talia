//! The two programs talia downloads for devices, and the only code here that
//! installs anything (`DeviceToolchain.ts`): `expo-device-hub` and
//! `agent-device`, at pinned versions, with `npm` into
//! `<base>/tools/<name>/<version>`. npm publishes entry files before it has
//! unpacked everything, so an install counts once its sentinel says so.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::env::{HostEnv, RunOptions};
use crate::model::{ToolVersion, ToolVersions};

pub const HUB_PACKAGE: &str = "expo-device-hub";
/// `device/deviceToolVersions.json` of the pin.
pub const HUB_VERSION: &str = "0.26.1";
pub const AGENT_PACKAGE: &str = "agent-device";
pub const AGENT_VERSION: &str = "0.22.0";

const INSTALL_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const SENTINEL: &str = ".install-complete";

/// One install at a time, whoever asks.
static INSTALLING: Mutex<()> = Mutex::const_new(());

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tool {
    Hub,
    Agent,
}

impl Tool {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Hub => HUB_PACKAGE,
            Self::Agent => AGENT_PACKAGE,
        }
    }

    pub const fn version(self) -> &'static str {
        match self {
            Self::Hub => HUB_VERSION,
            Self::Agent => AGENT_VERSION,
        }
    }

    fn entry(self) -> &'static [&'static str] {
        match self {
            Self::Hub => &["dist", "server", "cli.mjs"],
            Self::Agent => &["bin", "agent-device.mjs"],
        }
    }

    pub const fn message_name(self) -> &'static str {
        match self {
            Self::Hub => "device hub",
            Self::Agent => "agent tools",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolPaths {
    pub install_dir: PathBuf,
    pub entry_path: PathBuf,
    pub sentinel_path: PathBuf,
}

pub fn paths(base_dir: &Path, tool: Tool, version: &str) -> ToolPaths {
    let install_dir = base_dir.join("tools").join(tool.name()).join(version);
    let mut entry_path = install_dir.join("node_modules").join(tool.name());
    entry_path.extend(tool.entry());
    ToolPaths {
        sentinel_path: install_dir.join(SENTINEL),
        install_dir,
        entry_path,
    }
}

pub fn agent_state_dir(state_dir: &Path) -> PathBuf {
    state_dir.join("device").join("agent-device")
}

fn is_installed_at(paths: &ToolPaths, version: &str) -> bool {
    paths.entry_path.exists()
        && std::fs::read_to_string(&paths.sentinel_path)
            .is_ok_and(|sentinel| sentinel.trim() == version)
}

pub fn is_installed(base_dir: &Path, tool: Tool) -> bool {
    is_installed_at(&paths(base_dir, tool, tool.version()), tool.version())
}

/// The entry of the first installed agent-device among `versions`; never
/// installs.
pub fn installed_agent_entry(base_dir: &Path, versions: &[&str]) -> Option<PathBuf> {
    versions.iter().find_map(|version| {
        let paths = paths(base_dir, Tool::Agent, version);
        is_installed_at(&paths, version).then_some(paths.entry_path)
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallError {
    pub tool: Tool,
    pub step: &'static str,
    pub exit_code: Option<i64>,
    pub npm_not_found: bool,
}

impl InstallError {
    fn new(tool: Tool, step: &'static str) -> Self {
        Self {
            tool,
            step,
            exit_code: None,
            npm_not_found: false,
        }
    }

    pub fn message(&self) -> String {
        if self.npm_not_found {
            return "Device support needs npm, which is not on the T3 server's PATH. Install npm \
                    (it comes with Node.js from nodejs.org), restart T3 Code, then retry."
                .to_owned();
        }
        let suffix = self
            .exit_code
            .map(|code| format!(" (exit code {code})"))
            .unwrap_or_default();
        format!(
            "Installing {} failed while {}{suffix}.",
            self.tool.name(),
            self.step
        )
    }
}

/// Waits for installs that were given up to have ended what they started and
/// removed what they unpacked.
pub async fn settled() {
    drop(INSTALLING.lock().await);
}

/// Installs the pinned version unless it is there already, and says where.
pub async fn ensure(env: &HostEnv, base_dir: &Path, tool: Tool) -> Result<ToolPaths, InstallError> {
    // A task of its own: who stops waiting cancels it, and it removes what it
    // has unpacked only once `npm` and what `npm` started are gone.
    let cancel = CancellationToken::new();
    let _stop = cancel.clone().drop_guard();
    let installing = install(env.clone(), base_dir.to_owned(), tool, cancel);
    let installed = tokio::spawn(installing).await;
    installed.unwrap_or_else(|_| Err(InstallError::new(tool, "running npm install")))
}

async fn install(
    env: HostEnv,
    base_dir: PathBuf,
    tool: Tool,
    cancel: CancellationToken,
) -> Result<ToolPaths, InstallError> {
    let base_dir = base_dir.as_path();
    let _one = tokio::select! {
        one = INSTALLING.lock() => one,
        () = cancel.cancelled() => return Err(InstallError::new(tool, "running npm install")),
    };
    let target = paths(base_dir, tool, tool.version());
    if is_installed_at(&target, tool.version()) {
        return Ok(target);
    }
    let fail = |step: &'static str| move |_: io::Error| InstallError::new(tool, step);
    let parent = target
        .install_dir
        .parent()
        .ok_or_else(|| InstallError::new(tool, "preparing the install directory"))?;
    match std::fs::remove_dir_all(&target.install_dir) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            return Err(InstallError::new(tool, "removing an incomplete install"));
        }
        _ => {}
    }
    std::fs::create_dir_all(parent).map_err(fail("preparing the install directory"))?;
    // Removed with whatever is in it when this returns, unless renamed away.
    let staging = tempfile::Builder::new()
        .prefix(".staging-")
        .tempdir_in(parent)
        .map_err(fail("preparing the install directory"))?;

    let staging_path = staging.path().to_string_lossy().into_owned();
    let package = format!("{}@{}", tool.name(), tool.version());
    let install = [
        "install",
        "--prefix",
        &staging_path,
        "--no-fund",
        "--no-audit",
        &package,
    ];
    let options = || RunOptions {
        timeout: Some(INSTALL_TIMEOUT),
        cancel: cancel.clone(),
        ..RunOptions::default()
    };
    let not_found = |error: &talia_git::RunError| {
        matches!(error, talia_git::RunError::Spawn(source)
            if source.kind() == io::ErrorKind::NotFound)
    };
    let mut result = env.try_run(&env.vars, "npm", &install, options()).await;
    if result.as_ref().is_err_and(not_found) {
        let mut through_pnpm = vec!["--package=npm@11", "dlx", "npm"];
        through_pnpm.extend(install);
        result = env
            .try_run(&env.vars, "pnpm", &through_pnpm, options())
            .await;
    }
    let output = result.map_err(|error| InstallError {
        npm_not_found: not_found(&error),
        ..InstallError::new(tool, "running npm install")
    })?;
    if output.code != Some(0) {
        return Err(InstallError {
            exit_code: output.code.map(i64::from),
            ..InstallError::new(tool, "running npm install")
        });
    }
    let mut staged_entry = staging.path().join("node_modules").join(tool.name());
    staged_entry.extend(tool.entry());
    if !staged_entry.exists() {
        return Err(InstallError::new(
            tool,
            "verifying the installed entry point",
        ));
    }
    std::fs::write(
        staging.path().join(SENTINEL),
        format!("{}\n", tool.version()),
    )
    .map_err(fail("recording the completed install"))?;
    if std::fs::rename(staging.path(), &target.install_dir).is_err()
        && !is_installed_at(&target, tool.version())
    {
        return Err(InstallError::new(tool, "publishing the install"));
    }
    Ok(target)
}

fn is_version(name: &str) -> bool {
    let (numbers, suffix) = match name.split_once('-') {
        Some((numbers, suffix)) => (numbers, Some(suffix)),
        None => (name, None),
    };
    let mut parts = numbers.split('.');
    let three = (0..3).all(|_| {
        parts
            .next()
            .is_some_and(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
    });
    three
        && parts.next().is_none()
        && suffix.is_none_or(|suffix| {
            !suffix.is_empty()
                && suffix
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        })
}

fn versions_of(base_dir: &Path, tool: Tool) -> io::Result<Vec<String>> {
    let entries = match std::fs::read_dir(base_dir.join("tools").join(tool.name())) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut versions = Vec::new();
    for entry in entries {
        let Ok(name) = entry?.file_name().into_string() else {
            continue;
        };
        if is_version(&name) && is_installed_at(&paths(base_dir, tool, &name), &name) {
            versions.push(name);
        }
    }
    versions.sort();
    Ok(versions)
}

/// What the panel shows about the two tools; `None` when the folders cannot be
/// read.
pub fn versions(
    base_dir: &Path,
    hub_running: Option<&str>,
    agent_running: Option<&str>,
) -> Option<ToolVersions> {
    let inspect = |tool: Tool, running: Option<&str>| {
        Some(ToolVersion {
            required_version: tool.version().to_owned(),
            installed_versions: versions_of(base_dir, tool).ok()?,
            running_version: running.map(str::to_owned),
        })
    };
    Some(ToolVersions {
        hub: inspect(Tool::Hub, hub_running)?,
        agent: inspect(Tool::Agent, agent_running)?,
    })
}

/// `deviceToolInstallMessage`.
pub fn install_message(name: &str, tool: Option<&ToolVersion>) -> String {
    let Some(tool) = tool else {
        return format!("Installing {name}…");
    };
    let newest = tool.installed_versions.iter().max_by_key(|version| {
        version
            .split(['.', '-'])
            .map(|part| part.parse::<u64>().unwrap_or(0))
            .collect::<Vec<_>>()
    });
    match tool.running_version.as_ref().or(newest) {
        Some(previous) if !tool.installed_versions.contains(&tool.required_version) => {
            format!(
                "Updating {name} from {previous} to {}…",
                tool.required_version
            )
        }
        _ => format!("Installing {name} {}…", tool.required_version),
    }
}

/// `DeviceToolchain.test.ts`.
#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;

    use super::{HUB_VERSION, INSTALLING, Tool, ensure, is_installed, versions};
    use crate::env::{HostEnv, Os};

    #[tokio::test]
    async fn a_failed_install_cleans_up_and_says_only_what_is_safe() -> anyhow::Result<()> {
        let base = tempfile::tempdir()?;
        let npm = base.path().join("npm");
        fs::write(
            &npm,
            "#!/bin/sh\necho 'registry rejected https://private:credential@example.test' >&2\nexit 1\n",
        )?;
        fs::set_permissions(&npm, fs::Permissions::from_mode(0o755))?;
        let env = HostEnv {
            os: Os::current(),
            vars: [("PATH".into(), base.path().into())].into(),
            cwd: base.path().to_owned(),
        };
        let Err(error) = ensure(&env, base.path(), Tool::Hub).await else {
            anyhow::bail!("the install did not fail");
        };
        assert_eq!(
            error.message(),
            "Installing expo-device-hub failed while running npm install (exit code 1)."
        );
        assert!(!is_installed(base.path(), Tool::Hub));
        let left = fs::read_dir(base.path().join("tools/expo-device-hub"))?;
        assert_eq!(left.count(), 0);
        Ok(())
    }

    #[tokio::test]
    async fn a_cancelled_install_ends_npm_before_it_cleans_up() -> anyhow::Result<()> {
        let base = tempfile::tempdir()?;
        let npm = base.path().join("npm");
        // Keeps unpacking, as npm does, until it is ended.
        fs::write(
            &npm,
            "#!/bin/sh\nd=$3\n: > \"${0%/*}/started\"\ni=0\nwhile /bin/sleep 0.01; do i=$((i+1)); : > \"$d/$i\" \\\n\
             || exit; done\n",
        )?;
        fs::set_permissions(&npm, fs::Permissions::from_mode(0o755))?;
        let env = HostEnv {
            os: Os::current(),
            vars: [("PATH".into(), base.path().into())].into(),
            cwd: base.path().to_owned(),
        };
        let folder = base.path().join("tools/expo-device-hub");
        let installing = tokio::spawn({
            let (env, base) = (env.clone(), base.path().to_owned());
            async move { ensure(&env, &base, Tool::Hub).await }
        });
        while !base.path().join("started").exists() {
            tokio::task::yield_now().await;
        }
        installing.abort();
        let _ = installing.await;
        // The next install waits for the cancelled one to let go.
        let _ = INSTALLING.lock().await;
        assert_eq!(fs::read_dir(folder)?.count(), 0);
        Ok(())
    }

    #[test]
    fn only_completed_versions_are_counted() -> anyhow::Result<()> {
        let base = tempfile::tempdir()?;
        for (version, sentinel) in [
            ("0.9.0", "0.9.0"),
            (HUB_VERSION, "wrong"),
            (".staging-123", ".staging-123"),
        ] {
            let install = base.path().join("tools/expo-device-hub").join(version);
            let server = install.join("node_modules/expo-device-hub/dist/server");
            fs::create_dir_all(&server)?;
            fs::write(server.join("cli.mjs"), "")?;
            fs::write(install.join(".install-complete"), sentinel)?;
        }
        let tools = versions(base.path(), None, None).ok_or_else(|| anyhow::anyhow!("unread"))?;
        assert_eq!(tools.hub.required_version, HUB_VERSION);
        assert_eq!(tools.hub.installed_versions, ["0.9.0"]);
        assert_eq!(tools.hub.running_version, None);
        assert_eq!(tools.agent.installed_versions, Vec::<String>::new());
        assert!(!is_installed(base.path(), Tool::Hub));
        Ok(())
    }
}
