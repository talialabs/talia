//! What is said of models a provider does not list until it is updated
//! (`providerUpdateRequiredModels.ts`), with versions ordered as `semver.ts` orders them.

use std::cmp::Ordering;

use serde_json::Value;

use super::{list, text};

const CLAUDE_CODE: &str = "Claude Code";
/// The stable cask lags behind npm; the conflicting `claude-code@latest` follows it.
const BREW_STABLE: &str = "brew upgrade --cask claude-code";
const BREW_SWITCH: &str =
    "brew uninstall --cask claude-code && brew install --cask claude-code@latest";

#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub words: String,
    /// The provider's own update reaches the version, so its settings can help.
    pub settings: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Updates {
    /// Slug, name and the lowest version that has it.
    models: Vec<(String, String, String)>,
    /// The newest version this install can update to.
    latest: Option<String>,
    command: Option<String>,
}

/// The name of a driver (`PROVIDER_DISPLAY_NAMES`).
fn driver_name(driver: &str) -> &str {
    match driver {
        "claudeAgent" => CLAUDE_CODE,
        "antigravity" => "Antigravity",
        "codex" => "Codex",
        "cursor" => "Grok Build",
        "grok" => "Grok Build (legacy ACP)",
        "fx" => "fx",
        "kiro" => "Kiro",
        "muse" => "Muse Code",
        "acpRegistry" => "ACP Registry",
        "pi" => "Pi",
        "opencode" => "OpenCode",
        other => other,
    }
}

struct Version {
    numbers: [u64; 3],
    pre: Vec<String>,
}

fn digits(part: &str) -> bool {
    !part.is_empty() && part.bytes().all(|one| one.is_ascii_digit())
}

fn parse(value: &str) -> Option<Version> {
    let value = value.trim().split('+').next().unwrap_or_default();
    let (main, pre) = value.split_once('-').unwrap_or((value, ""));
    let main = main.strip_prefix('v').unwrap_or(main);
    let mut parts: Vec<&str> = main.split('.').map(str::trim).collect();
    if parts.iter().any(|part| part.is_empty()) {
        return None;
    }
    while parts.len() < 3 {
        parts.push("0");
    }
    let [major, minor, patch] = parts.as_slice() else {
        return None;
    };
    let number = |part: &str| digits(part).then(|| part.parse().ok()).flatten();
    Some(Version {
        numbers: [number(major)?, number(minor)?, number(patch)?],
        pre: pre
            .split('.')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(str::to_owned)
            .collect(),
    })
}

fn identifier(left: &str, right: &str) -> Ordering {
    match (digits(left), digits(right)) {
        // By value, however long.
        (true, true) => {
            let (left, right) = (left.trim_start_matches('0'), right.trim_start_matches('0'));
            left.len().cmp(&right.len()).then_with(|| left.cmp(right))
        }
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        (false, false) => left.cmp(right),
    }
}

/// `compareSemverVersions`. Words that are no version are compared as words.
fn compare(left: &str, right: &str) -> Ordering {
    let (Some(one), Some(other)) = (parse(left), parse(right)) else {
        return left.cmp(right);
    };
    let numbers = one.numbers.cmp(&other.numbers);
    numbers.then_with(|| match (one.pre.is_empty(), other.pre.is_empty()) {
        (true, true) => Ordering::Equal,
        // A version comes after its pre-releases.
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => {
            let pairs = one.pre.iter().zip(&other.pre);
            let differ = pairs
                .map(|(left, right)| identifier(left, right))
                .find(|order| order.is_ne());
            differ.unwrap_or_else(|| one.pre.len().cmp(&other.pre.len()))
        }
    })
}

/// "A, B, and C".
fn joined(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [only] => (*only).to_owned(),
        [first, second] => format!("{first} and {second}"),
        [before @ .., last] => format!("{}, and {last}", before.join(", ")),
    }
}

fn with_v(version: &str) -> String {
    if version.starts_with('v') {
        version.to_owned()
    } else {
        format!("v{version}")
    }
}

impl Updates {
    pub(super) fn read(provider: &Value) -> Self {
        let advice = &provider["versionAdvisory"];
        let word = |key: &str| {
            let word = advice[key].as_str().filter(|word| !word.is_empty());
            word.map(str::to_owned)
        };
        Self {
            models: list(provider, "updateRequiredModels")
                .iter()
                .map(|one| {
                    (
                        text(one, "slug"),
                        text(one, "name"),
                        text(one, "minVersion"),
                    )
                })
                .collect(),
            latest: word("latestVersion"),
            command: word("updateCommand"),
        }
    }

    /// What is said of the models a query is about, all of them for an empty one.
    pub(super) fn notice(&self, driver: &str, query: &str) -> Option<Notice> {
        let query = query.trim().to_lowercase();
        let found: Vec<&(String, String, String)> = self
            .models
            .iter()
            .filter(|(slug, name, _)| {
                name.to_lowercase().contains(&query) || slug.to_lowercase().contains(&query)
            })
            .collect();
        let version = found
            .iter()
            .map(|(_, _, version)| version.as_str())
            .reduce(|highest, version| {
                if compare(version, highest).is_gt() {
                    version
                } else {
                    highest
                }
            })?;
        let names: Vec<&str> = found.iter().map(|(_, name, _)| name.as_str()).collect();
        let names = joined(&names);
        // Its newest is older than what the models need.
        let short = self.latest.as_deref().filter(|latest| {
            parse(latest).is_some() && parse(version).is_some() && compare(latest, version).is_lt()
        });
        let provider = driver_name(driver);
        let need = with_v(version);
        let codex = driver == "codex";
        let words = match short.map(with_v) {
            Some(latest)
                if driver == "claudeAgent" && self.command.as_deref() == Some(BREW_STABLE) =>
            {
                format!(
                    "Using {names} requires {provider} {need} or newer, but the claude-code \
                     Homebrew cask only has {latest}. Switch to the claude-code@latest cask: \
                     {BREW_SWITCH}"
                )
            }
            Some(latest) if codex => format!(
                "Using {names} requires the Codex CLI {need} or newer, but the newest this \
                 install can update to is {latest}. Install the Codex CLI another way or wait \
                 for a newer release."
            ),
            Some(latest) => format!(
                "Using {names} requires {provider} {need} or newer, but the newest this install \
                 can update to is {latest}. Install {provider} another way or wait for a newer \
                 release."
            ),
            None if codex => {
                format!("Update the Codex CLI to {need} or newer to use {names}.")
            }
            None => format!("Update {provider} to {need} or newer to use {names}."),
        };
        Some(Notice {
            words,
            settings: short.is_none(),
        })
    }
}
