//! The "Runtime" row of a provider the server can install itself: upstream's
//! `ProviderSetupSection`. The calls and the state are those of the managed Codex
//! ([`crate::codex_setup`]).

use crate::codex_setup::Install;

pub const REMOVE: &str = "provider.install.remove";

/// What a failed call says when the server gave no words of its own.
pub const FAILED: &str = "Provider setup failed.";
/// The server's state of the install was refused.
pub const UNREAD: &str = "Could not read setup status.";

/// What the row is about.
#[derive(Clone, Copy, Debug)]
pub struct Facts<'a> {
    /// The server's snapshot says the program is there.
    pub installed: bool,
    pub can_install: bool,
    pub enabled: bool,
    /// Antigravity: the server downloads a runtime of its own, beside a program on its machine.
    pub managed: bool,
    pub driver: &'a str,
    /// The name the person sees, such as "Claude Code".
    pub name: &'a str,
    /// The server's name.
    pub place: &'a str,
    /// A program the instance names itself.
    pub custom: bool,
}

/// `getProviderVersionLabel`.
#[must_use]
pub fn version_label(version: Option<&str>) -> Option<String> {
    let version = version.filter(|one| !one.is_empty())?;
    if let Some(label) = antigravity_version(version) {
        return Some(label);
    }
    Some(
        if version.starts_with(|first: char| first.is_ascii_digit()) {
            format!("v{version}")
        } else {
            version.to_owned()
        },
    )
}

/// `agy_acp_server_<date>_<number>[_<candidate>]` as its date.
fn antigravity_version(version: &str) -> Option<String> {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let rest = version.strip_prefix("agy_acp_server_")?;
    let (date, rest) = rest.split_once('_')?;
    if date.len() != 8 || !digits(date) {
        return None;
    }
    let (number, candidate) = match rest.split_once('_') {
        Some((number, candidate)) => (number, Some(candidate)),
        None => (rest, None),
    };
    let word = |text: &str| {
        !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    };
    if !digits(number) || candidate.is_some_and(|one| !word(one)) {
        return None;
    }
    let label = format!("{}-{}-{}", &date[..4], &date[4..6], &date[6..]);
    Some(match candidate {
        Some(candidate) => format!("{label} {candidate}"),
        None => label,
    })
}

impl Facts<'_> {
    /// Whether there is a program to run, as the card sees it.
    #[must_use]
    pub fn has_program(&self, install: Option<&Install>) -> bool {
        self.installed || (!self.custom && install.is_some_and(|one| one.installed.is_some()))
    }

    /// `runtimeDescription`.
    #[must_use]
    pub fn description(&self, install: Option<&Install>) -> String {
        let (name, place) = (self.name, self.place);
        if install.is_some_and(Install::active) {
            return format!("Installing on {place}…");
        }
        if self.has_program(install) {
            let version = version_label(install.and_then(|one| one.installed.as_deref()));
            return match version {
                _ if self.custom => {
                    "Uses the custom binary path below. Installation keeps that path.".to_owned()
                }
                Some(version) => format!("Installed on {place} ({version})."),
                None => format!("Installed on {place}."),
            };
        }
        if self.custom {
            return if self.enabled {
                format!("The configured {name} binary is unavailable.")
            } else {
                format!("The configured {name} binary has not been checked.")
            };
        }
        if !self.can_install {
            return "Automatic installation unavailable. Set a binary path or use another \
                    environment."
                .to_owned();
        }
        match install {
            None => format!("Checking {name}."),
            Some(one) => match one.total.filter(|total| *total > 0) {
                Some(total) => {
                    format!("Not installed ({} MB download).", total.div_ceil(1_000_000))
                }
                None => format!("Not installed on {place}."),
            },
        }
    }

    /// Whether the row has a button that installs.
    #[must_use]
    pub fn offers_install(&self, install: Option<&Install>) -> bool {
        // The vendors' scripts stop at a program that is there, so they cannot install it again.
        let again = install.is_some_and(|one| one.installed.is_some())
            && self.driver != "claudeAgent"
            && self.driver != "codex";
        !install.is_some_and(Install::active)
            && self.can_install
            && !self.custom
            && (self.managed || !self.has_program(install) || again)
    }

    /// The words of that button.
    #[must_use]
    pub fn install_words(&self, install: Option<&Install>) -> String {
        let name = self.name;
        if let Some(one) = install.filter(|one| one.installed.is_some()) {
            let newer = one.version.is_some() && one.version != one.installed;
            return if newer {
                format!("Update {name}")
            } else {
                format!("Reinstall {name}")
            };
        }
        if install.is_some_and(|one| matches!(one.phase.as_str(), "failed" | "cancelled")) {
            "Retry installation".to_owned()
        } else if self.has_program(install) {
            "Install managed runtime".to_owned()
        } else {
            format!("Install {name}")
        }
    }
}

/// The question before the downloaded runtime goes, and what is said under it. Only
/// Antigravity's can be removed here.
#[must_use]
pub fn remove_question(place: &str) -> (String, String) {
    (
        format!("Remove the downloaded Antigravity runtime from {place}?"),
        "Google sign-in and thread history are kept.".to_owned(),
    )
}

/// What the panel of a running install shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Progress {
    pub title: String,
    pub size: String,
    /// Only of a download whose size is known.
    pub percent: Option<u64>,
    /// The bar, from nothing to one.
    pub share: f32,
}

/// `AntigravityInstallProgressPanel`; none when no install runs.
#[must_use]
pub fn progress(install: &Install, name: &str) -> Option<Progress> {
    if !install.active() {
        return None;
    }
    let downloading = install.phase == "downloading";
    let total = install.total.filter(|total| downloading && *total > 0);
    let title = match install.phase.as_str() {
        "downloading" => format!("Downloading {name}"),
        "extracting" => format!("Extracting {name}"),
        _ => "Verifying runtime".to_owned(),
    };
    let size = match (install.phase.as_str(), total) {
        ("downloading", Some(total)) => format!(
            "{} / {} MB",
            megabytes(install.downloaded),
            megabytes(total)
        ),
        ("downloading", None) => format!("{} MB", megabytes(install.downloaded)),
        ("extracting", _) => "Step 2 of 3".to_owned(),
        _ => "Step 3 of 3".to_owned(),
    };
    #[allow(clippy::cast_precision_loss)]
    let share = total.map(|total| (install.downloaded as f64 / total as f64).min(1.0));
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let percent = share.map(|share| (share * 100.0).round() as u64);
    #[allow(clippy::cast_possible_truncation)]
    let share = match share {
        Some(share) => share as f32,
        None if downloading => 0.0,
        None => 1.0,
    };
    Some(Progress {
        title,
        size,
        percent,
        share,
    })
}

/// One decimal, as `Intl.NumberFormat` writes it in English: halves go up, thousands are marked.
fn megabytes(bytes: u64) -> String {
    let tenths = (bytes + 50_000) / 100_000;
    let whole = (tenths / 10).to_string();
    let mut marked = String::new();
    for (at, digit) in whole.chars().enumerate() {
        if at > 0 && (whole.len() - at).is_multiple_of(3) {
            marked.push(',');
        }
        marked.push(digit);
    }
    format!("{marked}.{}", tenths % 10)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn says_what_the_web_app_says() {
        let expected: Value = serde_json::from_str(include_str!(
            "../tests/upstream/expected/provider_setup.json"
        ))
        .unwrap();
        for case in expected["rows"].as_array().unwrap() {
            let of = &case["of"];
            let text = |name: &str| of[name].as_str().unwrap_or_default();
            let on = |name: &str| of[name] == json!(true);
            let facts = Facts {
                installed: on("installed"),
                can_install: on("canInstall"),
                enabled: on("enabled"),
                managed: on("managed"),
                driver: text("driver"),
                name: text("name"),
                place: text("place"),
                custom: on("custom"),
            };
            let install = Some(&case["install"])
                .filter(|one| !one.is_null())
                .map(Install::read);
            let install = install.as_ref();
            assert_eq!(facts.description(install), case["description"], "{case}");
            let offered = facts.offers_install(install);
            assert_eq!(offered, case["offered"] == json!(true), "{case}");
            assert_eq!(facts.install_words(install), case["words"], "{case}");
        }
        for case in expected["versions"].as_array().unwrap() {
            let label = version_label(case["version"].as_str());
            assert_eq!(label.as_deref(), case["label"].as_str(), "{case}");
        }
        for case in expected["progress"].as_array().unwrap() {
            let install = Install::read(&case["install"]);
            let got = progress(&install, "Claude Code").expect("an install that runs");
            assert_eq!(got.title, case["title"], "{case}");
            assert_eq!(got.size, case["size"], "{case}");
            assert_eq!(got.percent, case["percent"].as_u64(), "{case}");
        }
    }
}
