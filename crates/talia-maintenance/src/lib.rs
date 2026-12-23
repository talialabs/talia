//! How a provider's program was installed, what its newest release is, and the
//! update the settings offer (`maintenanceResolver.ts`,
//! `providerMaintenanceRunner.ts`).

mod auto;
mod install;
mod latest;
mod machine_lock;
mod managers;
mod muse;
mod run;
pub mod semver;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};
use talia_acp_registry::fetch::Fetch;
use talia_prims::Clock;

pub use auto::{Fleet, Seen, Unasked, run_unasked, sweep};
pub use install::{Action, CLAUDE, Install, Program, Source, Update};
pub use latest::{Downloads, Latest};
pub use machine_lock::{machine_has_work, publish_work};
pub use run::{Gate, Instances, Runner};

/// Node's `os.tmpdir()` for a process with this environment, so that T3 Code
/// looks where talia does.
#[must_use]
pub fn temporary(env: &talia_claude_cli::options::Env) -> std::path::PathBuf {
    let folder = ["TMPDIR", "TMP", "TEMP"].into_iter().find_map(|name| {
        let folder = env.get(std::ffi::OsStr::new(name));
        folder.filter(|folder| !folder.is_empty())
    });
    folder.map_or_else(|| "/tmp".into(), Into::into)
}

const UPDATE_NOW: &str = "Install the update now or review provider settings.";

/// The command an update to `latest` runs.
fn update_to(update: &Update, package: Option<&str>, latest: Option<&str>) -> Update {
    let mut update = update.clone();
    // pnpm holds back young releases from `@latest`, not from an exact one.
    if update.lock_key == "pnpm-global"
        && let Some(package) = package
        && let Some(latest) = latest
        && latest.split('.').count() == 3
        && latest.split('.').all(|part| part.parse::<u64>().is_ok())
    {
        let from = format!("{package}@latest");
        let to = format!("{package}@{latest}");
        for arg in update.args.iter_mut().filter(|arg| **arg == from) {
            arg.clone_from(&to);
        }
        update.command = update.command.replace(&from, &to);
    }
    update
}

/// The command that installs just `version` over an installation, where its
/// package manager takes one (`makeTargetedProviderUpdateAction`).
#[must_use]
pub fn targeted(update: &Update, package: Option<&str>, version: &str) -> Option<Update> {
    let number = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    let takes_one = update.lock_key.starts_with("npm-global:")
        || matches!(
            &*update.lock_key,
            "bun-global" | "pnpm-global" | "vite-plus-global" | "yarn-global" | "volta"
        );
    if !takes_one || version.split('.').count() != 3 || !version.split('.').all(number) {
        return None;
    }
    let package = package?;
    let latest = format!("{package}@latest");
    let mut update = update.clone();
    let chosen = format!("{package}@{version}");
    let arg = (update.args.iter_mut()).find(|arg| **arg == latest || *arg == package)?;
    let previous = std::mem::replace(arg, chosen.clone());
    if let Some(at) = update.command.rfind(&previous) {
        update
            .command
            .replace_range(at..at + previous.len(), &chosen);
    }
    Some(update)
}

/// Whether an installation of `package` is taken to that release. OpenCode
/// stays within the generation that is installed: `opencode-ai` is 1.x, which
/// is not taken to 2, whose first start converts the shared database for good,
/// and `@opencode/cli` is 2 and later.
fn runs(package: &str, version: &str) -> bool {
    let major = version
        .split('.')
        .next()
        .and_then(|major| major.parse::<u64>().ok());
    match package {
        "opencode-ai" => major.is_some_and(|major| major < 2),
        "@opencode/cli" => major.is_some_and(|major| major >= 2),
        _ => true,
    }
}

/// `manualUpdateMessage`
fn manual_update(latest: &str, path: Option<&str>) -> String {
    match path {
        Some(path) => format!(
            "Version {latest} is out. T3 Code runs {path}; update it with the app or tool that installed it."
        ),
        None => {
            format!("Version {latest} is out. Update it with the app or tool that installed it.")
        }
    }
}

/// The version of the program an update replaces. OpenCode behind a server
/// that somebody else runs has one of its own beside the server's `version`.
#[must_use]
pub fn installed_version(snapshot: &Value) -> Option<&str> {
    let version = snapshot.get("installedVersion");
    version.unwrap_or(&snapshot["version"]).as_str()
}

/// A snapshot's `versionAdvisory`.
#[must_use]
pub fn advisory(
    install: Option<&Install>,
    current: Option<&str>,
    latest: Option<&str>,
    checked_at: &str,
) -> Value {
    // A release talia cannot run is not offered, neither to be clicked nor to
    // be copied.
    let unusable = install
        .and_then(|install| install.package)
        .zip(latest)
        .is_some_and(|(package, latest)| !runs(package, latest));
    let latest = latest.filter(|_| !unusable);
    // A chosen version can be installed also where the newest cannot.
    let takes_a_version = install.is_some_and(|install| {
        matches!(&install.action, Action::Run(update)
            if targeted(update, install.package, "0.0.0").is_some())
    });
    let install = install.filter(|_| !unusable);
    // The server's download is compared with the one release it can move to.
    let download = match install.map(|install| &install.action) {
        Some(Action::Download {
            installed: Some(installed),
            newest,
            versions,
        }) => Some((installed, newest, *versions)),
        _ => None,
    };
    let current = download
        .map(|(installed, _, _)| installed.as_str())
        .or(current);
    let latest = match download {
        Some((_, newest, _)) => newest.as_deref(),
        None => latest,
    };
    let versions = download.is_none_or(|(_, _, versions)| versions);
    let behind = current.zip(latest).map(|(current, latest)| match install {
        Some(install) if download.is_none() => install.compare(current, latest).is_lt(),
        _ => install::behind(current, latest, versions),
    });
    let status = match behind {
        Some(true) => "behind_latest",
        Some(false) => "current",
        None => "unknown",
    };
    let command = install.and_then(|install| match &install.action {
        Action::Run(update) => Some(update_to(update, install.package, latest).command),
        Action::Download { .. } => None,
        Action::Manual { command, .. } => command.clone(),
    });
    // An installation talia does not know is asked no newest release for, so it
    // is never said to be behind.
    let message = (behind == Some(true))
        .then_some(install.zip(latest))
        .flatten()
        .map(|(install, latest)| match &install.action {
            Action::Run(_) | Action::Download { .. } => UPDATE_NOW.to_owned(),
            Action::Manual { path, .. } => manual_update(latest, path.as_deref()),
        });
    json!({
        "status": status,
        "currentVersion": current,
        "latestVersion": latest,
        "updateCommand": command,
        "canUpdate": install
            .is_some_and(|install| !matches!(install.action, Action::Manual { .. })),
        "canInstallVersion": takes_a_version,
        "checkedAt": checked_at,
        "message": message,
    })
}

/// How long an installation is taken to be what it was, as upstream keeps it.
/// Finding it out runs package managers, and a health check asks for it.
const RESOLVED_FOR: i64 = 60 * 60 * 1000;

pub struct Maintenance {
    latest: Latest,
    clock: Arc<dyn Clock>,
    /// Each program's installation, and until when it is kept.
    resolved: Mutex<HashMap<Program, (i64, Option<Install>)>>,
}

impl Maintenance {
    pub fn new(fetch: Arc<dyn Fetch>, clock: Arc<dyn Clock>) -> Self {
        Self {
            latest: Latest::new(fetch, Arc::clone(&clock)),
            clock,
            resolved: Mutex::default(),
        }
    }

    /// Where the channel of the server's own downloads is asked, and they are
    /// installed.
    pub fn downloads_from(&self, downloads: Arc<dyn Downloads>) {
        self.latest.downloads_from(downloads);
    }

    /// The program's installation, when talia knows how to update it.
    pub async fn resolve(&self, program: &Program) -> Option<Install> {
        self.resolution(program, false).await
    }

    /// The same, found out now: for an update, which acts on it.
    pub async fn resolve_now(&self, program: &Program) -> Option<Install> {
        self.resolution(program, true).await
    }

    async fn resolution(&self, program: &Program, now_asked: bool) -> Option<Install> {
        let now = self.clock.now_millis();
        let kept = || self.resolved.lock().unwrap_or_else(PoisonError::into_inner);
        let found = kept()
            .get(program)
            .filter(|(until, _)| !now_asked && *until > now)
            .map(|(_, found)| found.clone());
        let found = if let Some(found) = found {
            found
        } else {
            let found = install::resolve(program, &latest::simple).await;
            let mut kept = kept();
            kept.retain(|_, (until, _)| *until > now);
            kept.insert(program.clone(), (now + RESOLVED_FOR, found.clone()));
            found
        };
        let mut install = found?;
        if let Action::Download {
            installed, newest, ..
        } = &mut install.action
            && let Some(downloads) = self.latest.downloads()
        {
            (*installed, *newest) = downloads.releases(&program.driver).await;
        }
        Some(install)
    }

    /// The advisory of a checked snapshot. With `look` off (update checks are
    /// off, or the instance is) nothing is asked about newer releases.
    pub async fn advise(&self, program: &Program, look: bool, checked_at: &str) -> Value {
        let current = program.version.as_deref();
        // Nothing is said of the server's own Codex with update checks off
        // (`withVersionAdvisory`).
        if program.downloaded && program.driver == install::CODEX && !look {
            return advisory(None, current, None, checked_at);
        }
        let install = self.resolve(program).await;
        let latest = match &install {
            Some(install) if look && current.is_some() => self.latest.of(install, false).await,
            _ => None,
        };
        advisory(install.as_ref(), current, latest.as_deref(), checked_at)
    }
}
