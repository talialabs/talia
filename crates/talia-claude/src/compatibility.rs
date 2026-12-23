//! How upstream rates the version of an agent's program
//! (`providerCompatibility.ts`), from the policies of the model manifest.

use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};
use talia_contracts::{ServerProviderCompatibilityStatus as Support, TrimmedNonEmptyString};

use crate::manifest::present;

/// The version of upstream that the policies are asked about
/// (`apps/server/package.json` at the pin).
pub const T3_CODE_VERSION: &str = "0.1.17";

/// `ProviderCompatibilityPolicy`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Policy {
    driver: TrimmedNonEmptyString,
    t3_code_range: TrimmedNonEmptyString,
    /// Matches a reported version that is not plain `X.Y.Z`; its first group is
    /// the version to rate.
    #[serde(default, deserialize_with = "present")]
    version_pattern: Option<TrimmedNonEmptyString>,
    #[serde(default, deserialize_with = "present")]
    recommended_range: Option<TrimmedNonEmptyString>,
    #[serde(default, deserialize_with = "present")]
    recommended_version: Option<TrimmedNonEmptyString>,
    ranges: Vec<PolicyRange>,
}

#[derive(Debug, Deserialize)]
struct PolicyRange {
    range: TrimmedNonEmptyString,
    status: Support,
}

fn is_stable(version: &str) -> bool {
    regex!(STABLE, r"^[0-9]+\.[0-9]+\.[0-9]+$");
    STABLE.is_match(version)
}

/// Up to three numbers. One too long to count is the largest there is.
fn numbers(version: &str) -> [u64; 3] {
    let mut parts = version.split('.');
    [(); 3].map(|()| {
        parts
            .next()
            .map_or(0, |part| part.parse().unwrap_or(u64::MAX))
    })
}

/// `satisfiesSemverRange`.
#[must_use]
pub fn satisfies(version: &str, range: &str) -> bool {
    regex!(
        VERSION,
        r"^([0-9]+(?:\.[0-9]+){0,2})(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$"
    );
    regex!(SPACED, r"(\^|>=|>|<=|<|=)\s+(v?[0-9])");
    regex!(BOUND, r"^(\^|>=|>|<=|<|=)?\s*v?([0-9]+(?:\.[0-9]+){0,2})$");
    let version = version.trim();
    let version = version.strip_prefix('v').unwrap_or(version);
    let Some(found) = VERSION.captures(version) else {
        return false;
    };
    let version = numbers(&found[1]);
    let within = |bound: &str| {
        let Some(found) = BOUND.captures(bound) else {
            return false;
        };
        let target = &found[2];
        let parts = target.split('.').count();
        let target = numbers(target);
        match found.get(1).map_or("=", |operator| operator.as_str()) {
            "^" if version < target => false,
            "^" if target[0] > 0 || parts < 2 => version[0] == target[0],
            "^" if target[1] > 0 || parts < 3 => version[0] == 0 && version[1] == target[1],
            "^" => version == target,
            ">=" => version >= target,
            ">" => version > target,
            "<=" => version <= target,
            "<" => version < target,
            _ => version == target,
        }
    };
    range.split("||").any(|group| {
        let group = SPACED.replace_all(group.trim(), "$1$2");
        let mut bounds = group.split_whitespace().peekable();
        bounds.peek().is_some() && bounds.all(within)
    })
}

impl Policy {
    /// The filters of upstream's schema.
    pub(crate) fn reads(&self) -> bool {
        regex!(BOUND, r"^(?:\^|>=|>|<=|<|=)?v?[0-9]+(?:\.[0-9]+){0,2}$");
        let range = |range: &TrimmedNonEmptyString| {
            range.as_str().split("||").all(|group| {
                let mut bounds = group.split_whitespace().peekable();
                bounds.peek().is_some() && bounds.all(|one| BOUND.is_match(one))
            })
        };
        let pattern = self.version_pattern.as_ref();
        let recommended = self.recommended_version.as_ref().is_none_or(|version| {
            let version = version.as_str();
            let recommended = self.recommended_range.as_ref();
            is_stable(version)
                && recommended.is_none_or(|range| satisfies(version, range.as_str()))
                && self.status_of(version) == Some(Support::Supported)
        });
        range(&self.t3_code_range)
            && self.recommended_range.as_ref().is_none_or(range)
            && self.ranges.iter().all(|entry| range(&entry.range))
            && pattern.is_none_or(|pattern| Regex::new(pattern.as_str()).is_ok())
            && recommended
    }

    fn status_of(&self, version: &str) -> Option<Support> {
        let found = self
            .ranges
            .iter()
            .find(|entry| satisfies(version, entry.range.as_str()));
        found.map(|entry| entry.status)
    }

    fn advisory(&self, version: Option<&str>) -> Value {
        let unprefixed = version.map(|version| version.strip_prefix('v').unwrap_or(version));
        // Without a pattern, build hashes, revisions and prereleases stay
        // unknown.
        let pattern = self.version_pattern.as_ref();
        let pattern = pattern.and_then(|pattern| Regex::new(pattern.as_str()).ok());
        let matched = pattern.zip(unprefixed).and_then(|(pattern, version)| {
            let found = pattern.captures(version)?.get(1)?.as_str();
            (!found.is_empty()).then_some(found)
        });
        let stable = matched.or(unprefixed).filter(|version| is_stable(version));
        let status = stable
            .and_then(|version| self.status_of(version))
            .unwrap_or(Support::Unknown);
        let message = match status {
            Support::Broken => Some("is known to be incompatible with"),
            Support::Unsupported => Some("is outside the supported range for"),
            Support::Graceful => Some("has limited compatibility with"),
            _ => None,
        };
        let text = |value: &Option<TrimmedNonEmptyString>| {
            value.as_ref().map(|value| value.as_str().to_owned())
        };
        let version = text(&self.recommended_version);
        let range = text(&self.recommended_range);
        let use_this = version.as_ref().or(range.as_ref());
        let message = message.map(|what| {
            let said = format!("This provider version {what} this T3 Code release.");
            match use_this {
                Some(use_this) => format!("{said} Use {use_this}."),
                None => said,
            }
        });
        json!({
            "status": status,
            "message": message,
            "recommendedVersion": version,
            "recommendedRange": range,
        })
    }
}

/// `resolveProviderCompatibility`: `None` when no policy is about this driver
/// and this release.
#[must_use]
pub fn resolve(policies: &[Policy], driver: &str, version: Option<&str>) -> Option<Value> {
    let policy = policies.iter().find(|policy| {
        policy.driver.as_str() == driver
            && satisfies(T3_CODE_VERSION, policy.t3_code_range.as_str())
    })?;
    Some(policy.advisory(version))
}

/// `applyProviderCompatibility`: writes what `rate` says of the version a
/// snapshot has, and of the newest one there is.
pub(crate) fn apply(snapshot: &mut Value, rate: impl Fn(&str, Option<&str>) -> Option<Value>) {
    let Some(snapshot) = snapshot.as_object_mut() else {
        return;
    };
    snapshot.shift_remove("compatibilityAdvisory");
    let on = |key| snapshot.get(key) == Some(&Value::Bool(true));
    if !on("enabled") || !on("installed") {
        return;
    }
    let Some(driver) = snapshot.get("driver").and_then(Value::as_str) else {
        return;
    };
    let version = snapshot.get("version").and_then(Value::as_str);
    let Some(mut advisory) = rate(driver, version) else {
        return;
    };
    let versions = snapshot.get("versionAdvisory");
    let said = |key| versions.and_then(|versions| versions[key].as_str());
    let latest = said("latestVersion").filter(|version| !version.is_empty());
    let latest = latest.and_then(|version| rate(driver, Some(version)));
    let poor =
        |advisory: &Value| matches!(advisory["status"].as_str(), Some("unsupported" | "broken"));
    // Only a confirmed Homebrew install has this command.
    let brew = said("updateCommand").filter(|command| command.starts_with("brew upgrade "));
    if let (Some(command), Some(latest)) = (brew, &latest)
        && poor(&advisory)
        && poor(latest)
    {
        let message = advisory["message"].as_str().unwrap_or_default();
        advisory["message"] = format!(
            "{message} Homebrew's local package metadata may be stale. Run brew update && {command} on this environment's host, then refresh provider status."
        )
        .into();
    }
    if let Some(latest) = latest {
        advisory["latestVersionStatus"] = latest["status"].clone();
    }
    snapshot.insert("compatibilityAdvisory".to_owned(), advisory);
}

/// `brokenVersionDetail`: why a program that `advisory` rates broken is not run.
#[must_use]
pub fn broken_detail(name: &str, version: &str, advisory: &Value) -> Option<String> {
    if advisory["status"] != "broken" {
        return None;
    }
    let target = advisory["recommendedVersion"]
        .as_str()
        .or(advisory["recommendedRange"].as_str())
        .unwrap_or("a newer version");
    Some(format!(
        "{name} {version} does not work with this T3 Code release. Update {name} to {target}, then retry."
    ))
}
