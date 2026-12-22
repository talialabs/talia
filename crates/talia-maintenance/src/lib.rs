//! How a provider's program was installed, what its newest release is, and the
//! update the settings offer (`maintenanceResolver.ts`,
//! `providerMaintenanceRunner.ts`).

mod auto;
mod install;
mod latest;
mod machine_lock;
mod run;
pub mod semver;

use std::sync::Arc;

use serde_json::{Value, json};
use talia_acp_registry::fetch::Fetch;
use talia_prims::Clock;

pub use auto::{Fleet, Seen, Unasked, run_unasked, sweep};
pub use install::{CLAUDE, Install, Program, Source, Update};
pub use latest::Latest;
pub use machine_lock::{machine_has_work, publish_work};
pub use run::{Gate, Instances, Runner};

/// Node's `os.tmpdir()` for a process with this environment, so that T3 Code
/// looks where talia does.
#[must_use]
pub fn temporary(env: &talia_claude_cli::options::Env) -> std::path::PathBuf {
    let folder = env.get(std::ffi::OsStr::new("TMPDIR"));
    let folder = folder.filter(|folder| !folder.is_empty());
    folder.map_or_else(|| "/tmp".into(), Into::into)
}

const UPDATE_NOW: &str = "Install the update now or review provider settings.";

/// The command an update to `latest` runs.
fn update_to(install: &Install, latest: Option<&str>) -> Update {
    let mut update = install.update.clone();
    // pnpm holds back young releases from `@latest`, not from an exact one.
    if update.lock_key == "pnpm-global"
        && let Some(latest) = latest
        && latest.split('.').count() == 3
        && latest.split('.').all(|part| part.parse::<u64>().is_ok())
    {
        let from = format!("{}@latest", install.package);
        let to = format!("{}@{latest}", install.package);
        for arg in update.args.iter_mut().filter(|arg| **arg == from) {
            arg.clone_from(&to);
        }
        update.command = update.command.replace(&from, &to);
    }
    update
}

/// Whether talia can run that release of `package`: not OpenCode 2
/// (`talia-opencode`), whose first start converts the shared database for good.
fn runs(package: &str, version: &str) -> bool {
    let major = version
        .split('.')
        .next()
        .and_then(|major| major.parse::<u64>().ok());
    !matches!(package, "opencode-ai" | "@opencode/cli") || major.is_some_and(|major| major < 2)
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
        .zip(latest)
        .is_some_and(|(install, latest)| !runs(install.package, latest));
    let latest = latest.filter(|_| !unusable);
    let install = install.filter(|_| !unusable);
    let behind = current
        .zip(latest)
        .map(|(current, latest)| semver::compare(current, latest).is_lt());
    let status = match behind {
        Some(true) => "behind_latest",
        Some(false) => "current",
        None => "unknown",
    };
    // An installation talia does not know is asked no newest release for, so it
    // is never said to be behind.
    let message = (behind == Some(true) && install.is_some()).then_some(UPDATE_NOW);
    json!({
        "status": status,
        "currentVersion": current,
        "latestVersion": latest,
        "updateCommand": install.map(|install| update_to(install, latest).command),
        "canUpdate": install.is_some(),
        // talia has no list of compatible versions to install one from.
        "canInstallVersion": false,
        "checkedAt": checked_at,
        "message": message,
    })
}

pub struct Maintenance {
    latest: Latest,
}

impl Maintenance {
    pub fn new(fetch: Arc<dyn Fetch>, clock: Arc<dyn Clock>) -> Self {
        Self {
            latest: Latest::new(fetch, clock),
        }
    }

    /// The program's installation, when talia knows how to update it.
    pub async fn resolve(&self, program: &Program) -> Option<Install> {
        install::resolve(program, &latest::simple).await
    }

    /// The advisory of a checked snapshot. With `look` off (update checks are
    /// off, or the instance is) nothing is asked about newer releases.
    pub async fn advise(&self, program: &Program, look: bool, checked_at: &str) -> Value {
        let install = self.resolve(program).await;
        let current = program.version.as_deref();
        let latest = match &install {
            Some(install) if look && current.is_some() => self.latest.of(install, false).await,
            _ => None,
        };
        advisory(install.as_ref(), current, latest.as_deref(), checked_at)
    }
}
