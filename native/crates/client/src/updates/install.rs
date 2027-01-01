//! Installing an agent's program on the server: the requests, and what a provider's page says of
//! it. The rules are the web app's (`ProviderSetupSection.tsx`, `CodexSetupSection.tsx`). They
//! stand inside its components, so nothing records them from upstream's code.

use std::fmt::Write as _;

use serde_json::{Value, json};

use crate::limits::driver_name;
use crate::own_words;

pub const START: &str = "provider.install.start";
pub const CANCEL: &str = "provider.install.cancel";
pub const REMOVE: &str = "provider.install.remove";
/// The installation's state now, and every change of it.
pub const SUBSCRIBE: &str = "provider.install.subscribe";

#[must_use]
pub fn payload(instance: &str) -> Value {
    json!({ "instanceId": instance })
}

#[must_use]
pub fn cancel_payload(instance: &str, operation: &str) -> Value {
    json!({ "instanceId": instance, "operationId": operation })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Downloading,
    Extracting,
    Verifying,
    Succeeded,
    Failed,
    Cancelled,
}

/// `ProviderInstallState`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Install {
    pub operation: Option<String>,
    pub phase: Phase,
    pub downloaded: u64,
    pub total: Option<u64>,
    /// What an installation would bring.
    pub version: Option<String>,
    pub installed: Option<String>,
    /// The program that is used was there already, not downloaded by the server.
    pub local: bool,
    pub can_remove: bool,
    pub message: Option<String>,
    /// Where the program lies, when the server says it.
    pub path: Option<String>,
}

impl Install {
    /// `None` for a phase of a later server.
    #[must_use]
    pub fn read(state: &Value) -> Option<Self> {
        let text = |key: &str| {
            let value = state[key].as_str().filter(|value| !value.is_empty());
            value.map(str::to_owned)
        };
        let phase = match state["phase"].as_str()? {
            "idle" => Phase::Idle,
            "downloading" => Phase::Downloading,
            "extracting" => Phase::Extracting,
            "verifying" => Phase::Verifying,
            "succeeded" => Phase::Succeeded,
            "failed" => Phase::Failed,
            "cancelled" => Phase::Cancelled,
            _ => return None,
        };
        Some(Self {
            operation: text("operationId"),
            phase,
            downloaded: state["downloadedBytes"].as_u64().unwrap_or_default(),
            total: state["totalBytes"].as_u64(),
            version: text("version"),
            installed: text("installedVersion"),
            local: state["source"] == "local",
            can_remove: state["canRemove"] == true,
            message: text("message").map(|text| own_words::said(&text).into_owned()),
            path: text("executablePath"),
        })
    }

    #[must_use]
    pub fn active(&self) -> bool {
        matches!(
            self.phase,
            Phase::Downloading | Phase::Extracting | Phase::Verifying
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Antigravity: the server downloads its runtime.
    Antigravity,
    /// A Codex in ChatGPT account mode, whose program the server downloads.
    Codex,
    /// The vendor's own install script.
    Script,
}

/// What talia's server runs on a Unix to install the program (`talia-install`'s `vendor.rs`;
/// a test below keeps them the same). Antigravity's runtime it may also download itself.
#[must_use]
pub fn installer(driver: &str) -> Option<&'static str> {
    match driver {
        "claudeAgent" => Some("curl -fsSL https://claude.ai/install.sh | bash"),
        "codex" => {
            Some("curl -fsSL https://chatgpt.com/codex/install.sh | CODEX_NON_INTERACTIVE=1 sh")
        }
        _ => None,
    }
}

/// A provider whose program the server can install, or could.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subject {
    pub instance: String,
    pub driver: String,
    pub name: String,
    pub kind: Kind,
    /// Its settings name a program of their own, which an installation leaves alone.
    custom_binary: bool,
    pub enabled: bool,
    provider_installed: bool,
    can_install: bool,
    /// The server says what can be set up; an older one does not.
    has_setup: bool,
    /// Vendor sign-ins remain only this long while the runtime is removed.
    google: bool,
}

/// The provider of the configuration as something to install, when its page has a part for that
/// (`ProviderSettingsPanel.tsx`). `settings`: the server's.
#[must_use]
pub fn subject(provider: &Value, settings: &Value) -> Option<Subject> {
    let instance = provider["instanceId"].as_str()?;
    let driver = provider["driver"].as_str()?;
    let config = config(settings, instance, driver);
    let can_install = provider["setup"]["canInstall"] == true;
    let kind = if driver == "antigravity" {
        Kind::Antigravity
    } else if driver == "codex" && config["setupMode"] == "managed" {
        Kind::Codex
    } else if can_install {
        Kind::Script
    } else {
        return None;
    };
    let custom = config["binaryPath"].as_str().unwrap_or_default();
    Some(Subject {
        instance: instance.to_owned(),
        driver: driver.to_owned(),
        // The program, not the instance: what is installed and removed is the server's one.
        name: driver_name(driver).to_owned(),
        kind,
        custom_binary: kind == Kind::Antigravity && !custom.trim().is_empty(),
        enabled: provider["enabled"] == true,
        provider_installed: provider["installed"] == true,
        can_install,
        has_setup: provider["setup"].is_object(),
        google: driver == "antigravity",
    })
}

/// How far a running installation is.
#[derive(Clone, Debug, PartialEq)]
pub struct Progress {
    pub title: String,
    /// "1.2 / 40.0 MB", or which step.
    pub measure: String,
    pub percent: Option<u8>,
    /// How much of the bar is filled, from 0 to 1.
    pub filled: f32,
}

/// What a provider's page says of its program, and what can be pressed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub description: String,
    pub progress: Option<Progress>,
    /// What the server says of how it went, and whether that is a failure.
    pub message: Option<(String, bool)>,
    /// "Cancel installation" for this operation.
    pub cancel: Option<String>,
    /// The words of the button that installs.
    pub install: Option<String>,
    /// The downloaded program can be removed.
    pub remove: bool,
    /// Nothing can be done until the provider is switched on.
    pub enable: bool,
    /// The vendor's installer that a press on `install` runs.
    pub runs: Option<&'static str>,
    pub path: Option<String>,
    /// Why there is no button where one would be looked for.
    pub note: Option<&'static str>,
}

#[allow(clippy::cast_precision_loss)]
fn megabytes(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / 1_000_000.0)
}

#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
fn progress(install: &Install, name: &str) -> Progress {
    let downloading = install.phase == Phase::Downloading;
    let total = install.total.filter(|total| downloading && *total > 0);
    let part = total.map(|total| (install.downloaded as f64 / total as f64).min(1.0) as f32);
    let title = match install.phase {
        Phase::Downloading => format!("Downloading {name}"),
        Phase::Extracting => format!("Extracting {name}"),
        _ => "Verifying runtime".to_owned(),
    };
    let measure = match (install.phase, total) {
        (Phase::Downloading, Some(total)) => format!(
            "{} / {} MB",
            megabytes(install.downloaded),
            megabytes(total)
        ),
        (Phase::Downloading, None) => format!("{} MB", megabytes(install.downloaded)),
        (Phase::Extracting, _) => "Step 2 of 3".to_owned(),
        _ => "Step 3 of 3".to_owned(),
    };
    Progress {
        title,
        measure,
        #[allow(clippy::cast_sign_loss)]
        percent: part.map(|part| (part * 100.0).round() as u8),
        filled: part.unwrap_or(if downloading { 0.0 } else { 1.0 }),
    }
}

/// `install`: the followed state, once there is one. `machine`: what the server's machine is
/// called.
#[must_use]
pub fn shown(subject: &Subject, install: Option<&Install>, machine: &str) -> Shown {
    let name = &subject.name;
    if !subject.has_setup && subject.kind == Kind::Antigravity {
        return Shown {
            description: format!("Update this environment to manage {name}."),
            ..Shown::default()
        };
    }
    let active = install.is_some_and(Install::active);
    let installed_version = install.and_then(|one| one.installed.as_deref());
    let version = install.and_then(|one| one.version.as_deref());
    let newer = installed_version.is_some() && version.is_some() && version != installed_version;
    let running = install.filter(|_| active);
    let mut shown = Shown {
        progress: running.map(|one| progress(one, name)),
        cancel: running.and_then(|one| one.operation.clone()),
        message: install.filter(|_| !active).and_then(|one| {
            let failed = one.phase == Phase::Failed;
            one.message.clone().map(|message| (message, failed))
        }),
        enable: !subject.enabled && subject.kind != Kind::Codex,
        path: { install.filter(|_| !active) }.and_then(|one| one.path.clone()),
        ..Shown::default()
    };
    if subject.kind == Kind::Codex {
        codex(subject, install, &mut shown);
        return shown;
    }
    let installed =
        subject.provider_installed || (!subject.custom_binary && installed_version.is_some());
    let label = installed_version.map(crate::updates::version_label);
    shown.description = if active {
        format!("Installing on {machine}…")
    } else if installed {
        match label {
            _ if subject.custom_binary => {
                "Uses the custom binary path below. Installation keeps that path.".to_owned()
            }
            Some(version) => format!("Installed on {machine} ({version})."),
            None => format!("Installed on {machine}."),
        }
    } else if subject.custom_binary {
        let state = if subject.enabled {
            "is unavailable"
        } else {
            "has not been checked"
        };
        format!("The configured {name} binary {state}.")
    } else if !subject.can_install {
        "Automatic installation unavailable. Set a binary path or use another environment."
            .to_owned()
    } else {
        match install {
            None => format!("Checking {name}."),
            Some(one) => match one.total.filter(|total| *total > 0) {
                Some(total) => {
                    format!("Not installed ({} MB download).", total.div_ceil(1_000_000))
                }
                None => format!("Not installed on {machine}."),
            },
        }
    };
    // The vendor scripts of Claude Code and Codex stop at a program that is there: they cannot
    // install it again.
    let again = subject.kind == Kind::Antigravity
        || !installed
        || (installed_version.is_some()
            && subject.driver != "claudeAgent"
            && subject.driver != "codex");
    if !active && subject.can_install && !subject.custom_binary && again {
        let ended = install.map(|one| one.phase);
        shown.remove = install.is_some_and(|one| one.can_remove);
        shown.install = Some(if installed_version.is_some() {
            if newer {
                format!("Update {name}")
            } else {
                format!("Reinstall {name}")
            }
        } else if matches!(ended, Some(Phase::Failed | Phase::Cancelled)) {
            "Retry installation".to_owned()
        } else if installed {
            "Install managed runtime".to_owned()
        } else {
            format!("Install {name}")
        });
    }
    if !active && subject.custom_binary && install.is_some_and(|one| one.can_remove) {
        shown.note = Some("Clear the custom path to remove the downloaded runtime.");
    }
    if shown.install.is_some() && subject.kind == Kind::Script {
        shown.runs = installer(&subject.driver);
    }
    shown
}

/// The runtime of a Codex in ChatGPT account mode. The web app installs it from the button that
/// connects the account; here the account has its own card, so the runtime has its own button.
fn codex(subject: &Subject, install: Option<&Install>, shown: &mut Shown) {
    let installed = install.and_then(|one| one.installed.as_deref());
    let version = install.and_then(|one| one.version.as_deref());
    let local = install.is_some_and(|one| one.local);
    let active = install.is_some_and(Install::active);
    // Only a failure is said in words; anything else is the description.
    shown.message = shown.message.take().filter(|(_, failed)| *failed);
    shown.description = match (install, installed) {
        (Some(one), _) if active => match one.phase {
            Phase::Downloading => match one.total {
                Some(total) => format!(
                    "Downloading {} of {} MB.",
                    megabytes(one.downloaded),
                    megabytes(total)
                ),
                None => format!("Downloading {} MB.", megabytes(one.downloaded)),
            },
            Phase::Extracting => "Installing Codex.".to_owned(),
            _ => "Checking Codex.".to_owned(),
        },
        (_, Some(installed)) => {
            let whose = if local {
                "Using your installed Codex."
            } else {
                "Managed by talia."
            };
            format!("{whose} v{installed}")
        }
        (None, None) => "Checking Codex.".to_owned(),
        (Some(one), None) => { one.message.clone() }
            .filter(|_| one.phase != Phase::Failed)
            .unwrap_or_else(|| {
                "talia downloads and manages Codex for you. Then sign in on the Account card."
                    .to_owned()
            }),
    };
    if active || install.is_none() || !subject.can_install {
        return;
    }
    if installed.is_none() {
        shown.install = Some("Install Codex".to_owned());
    } else if !local && version.is_some() && version != installed {
        shown.install = Some("Update Codex".to_owned());
    }
}

/// The instances that run the downloaded program of this driver: those without a program of
/// their own in their settings, by the names they are shown with.
#[must_use]
pub fn users(providers: &Value, settings: &Value, driver: &str) -> Vec<String> {
    let all = providers.as_array().into_iter().flatten();
    all.filter(|one| one["driver"] == driver)
        .filter(|one| {
            let instance = one["instanceId"].as_str().unwrap_or_default();
            let custom = config(settings, instance, driver)["binaryPath"].as_str();
            custom.is_none_or(|path| path.trim().is_empty())
        })
        .map(|one| {
            let name = one["displayName"].as_str().filter(|name| !name.is_empty());
            name.map_or_else(|| driver_name(driver).to_owned(), str::to_owned)
        })
        .collect()
}

/// How an instance is configured; the default one of a driver may still be configured the old way.
fn config<'a>(settings: &'a Value, instance: &str, driver: &str) -> &'a Value {
    let entry = &settings["providerInstances"][instance]["config"];
    if entry.is_null() && instance == driver {
        &settings["providers"][driver]
    } else {
        entry
    }
}

/// The question before the downloaded program is removed. `users`: who runs it.
#[must_use]
pub fn remove_question(subject: &Subject, machine: &str, users: &[String]) -> String {
    let kept = if subject.google {
        "Google sign-in and thread history are kept."
    } else {
        "Sign-in and thread history are kept."
    };
    let name = &subject.name;
    let mut question = format!("Remove the downloaded {name} runtime from {machine}?");
    if users.len() > 1 {
        let those = crate::updates::listed(users);
        let _ = write!(
            question,
            " All {name} providers on this server use it: {those}."
        );
    }
    format!("{question} {kept}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider(driver: &str, installed: bool) -> Value {
        json!({"instanceId": driver, "driver": driver, "enabled": true, "installed": installed,
            "setup": {"canAuthenticate": true, "canInstall": true}})
    }

    fn state(phase: &str) -> Value {
        json!({"driver": "x", "operationId": "one", "phase": phase, "downloadedBytes": 0,
            "totalBytes": null, "version": null, "installedVersion": null, "canRemove": false,
            "message": null})
    }

    fn of(driver: &str, installed: bool, state: &Value) -> Shown {
        let subject = subject(&provider(driver, installed), &json!({})).expect("a subject");
        shown(&subject, Install::read(state).as_ref(), "box")
    }

    #[test]
    fn a_missing_program_is_offered_and_a_failed_one_again() {
        let none = of("claudeAgent", false, &state("idle"));
        assert_eq!(none.description, "Not installed on box.");
        assert_eq!(none.install.as_deref(), Some("Install Claude"));
        assert_eq!((none.cancel, none.remove), (None, false));
        let mut failed = state("failed");
        failed["message"] = json!("No space left.");
        let failed = of("claudeAgent", false, &failed);
        assert_eq!(failed.install.as_deref(), Some("Retry installation"));
        assert_eq!(failed.message, Some(("No space left.".to_owned(), true)));
        // A vendor's script cannot install over what is there.
        assert_eq!(of("claudeAgent", true, &state("idle")).install, None);
    }

    #[test]
    fn a_running_installation_can_only_be_cancelled() {
        let mut running = state("downloading");
        running["downloadedBytes"] = json!(1_250_000);
        running["totalBytes"] = json!(5_000_000);
        running["canRemove"] = json!(true);
        let shown = of("antigravity", false, &running);
        assert_eq!(shown.cancel.as_deref(), Some("one"));
        assert_eq!((shown.install, shown.remove), (None, false));
        let progress = shown.progress.expect("a bar");
        assert_eq!(progress.measure, "1.2 / 5.0 MB");
        assert_eq!(progress.percent, Some(25));
        let step = of("antigravity", false, &state("extracting"));
        let step = step.progress.expect("a bar");
        assert_eq!((step.measure.as_str(), step.percent), ("Step 2 of 3", None));
    }

    #[test]
    fn a_downloaded_runtime_is_updated_reinstalled_or_removed() {
        let mut there = state("succeeded");
        there["installedVersion"] = json!("1.0.0");
        there["version"] = json!("1.0.0");
        there["canRemove"] = json!(true);
        let same = of("antigravity", true, &there);
        assert_eq!(same.description, "Installed on box (v1.0.0).");
        assert_eq!(same.install.as_deref(), Some("Reinstall Antigravity"));
        assert!(same.remove);
        there["version"] = json!("1.1.0");
        let newer = of("antigravity", true, &there);
        assert_eq!(newer.install.as_deref(), Some("Update Antigravity"));
    }

    #[test]
    fn a_program_of_the_settings_own_is_left_alone() {
        let settings = json!({"providers": {"antigravity": {"binaryPath": "/opt/agy"}}});
        let subject = subject(&provider("antigravity", true), &settings).expect("a subject");
        let shown = shown(&subject, Install::read(&state("idle")).as_ref(), "box");
        assert_eq!(shown.install, None);
        assert!(shown.description.starts_with("Uses the custom binary path"));
    }

    #[test]
    fn a_managed_codex_is_installed_and_updated_by_its_own_button() {
        let settings =
            json!({"providerInstances": {"codex": {"config": {"setupMode": "managed"}}}});
        let subject = subject(&provider("codex", false), &settings).expect("a subject");
        assert_eq!(subject.kind, Kind::Codex);
        let with = |state: &Value| shown(&subject, Install::read(state).as_ref(), "box");
        let none = with(&state("idle"));
        assert_eq!(none.install.as_deref(), Some("Install Codex"));
        let mut there = state("succeeded");
        there["installedVersion"] = json!("1.0.0");
        there["version"] = json!("1.1.0");
        assert_eq!(with(&there).install.as_deref(), Some("Update Codex"));
        there["source"] = json!("local");
        assert_eq!(with(&there).install, None);
    }

    #[test]
    fn the_question_names_the_program_and_all_who_run_it() {
        let mut work = provider("antigravity", true);
        work["instanceId"] = json!("work");
        work["displayName"] = json!("Work");
        let providers = json!([provider("antigravity", true), work.clone()]);
        let subject = subject(&work, &json!({})).expect("a subject");
        assert_eq!(subject.name, "Antigravity");
        let all = users(&providers, &json!({}), "antigravity");
        assert_eq!(
            remove_question(&subject, "box", &all),
            "Remove the downloaded Antigravity runtime from box? All Antigravity providers on \
             this server use it: Antigravity and Work. Google sign-in and thread history are kept."
        );
        let own = json!({"providerInstances": {"work": {"config": {"binaryPath": "/opt/agy"}}}});
        assert_eq!(users(&providers, &own, "antigravity"), ["Antigravity"]);
    }

    #[test]
    fn the_installers_are_the_servers() {
        let server = include_str!("../../../../../crates/talia-install/src/vendor.rs");
        for driver in ["claudeAgent", "codex"] {
            let command = installer(driver).expect("a command");
            assert!(server.contains(command), "{command}");
        }
        let offered = of("claudeAgent", false, &state("idle"));
        assert_eq!(offered.runs, installer("claudeAgent"));
        assert_eq!(of("claudeAgent", true, &state("idle")).runs, None);
    }

    #[test]
    fn a_provider_without_an_installer_has_no_part_of_its_page() {
        let mut plain = provider("opencode", false);
        plain["setup"]["canInstall"] = json!(false);
        assert_eq!(subject(&plain, &json!({})), None);
    }
}
