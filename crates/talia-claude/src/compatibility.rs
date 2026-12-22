//! How the manifest rates a provider's version (`providerCompatibility.ts`,
//! with `satisfiesSemverRange` of `semver.ts`).

use std::cmp::Ordering;
use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde_json::{Value, json};

use crate::manifest::{Manifest, Policy, bundled};

/// The upstream release that talia stands in for, which a policy's
/// `t3CodeRange` names.
const STANDS_FOR: &str = "0.1.17";

fn pattern(text: &str) -> Option<Regex> {
    Regex::new(text).ok()
}

/// `1`, `1.2` or `1.2.3`, the missing numbers zero.
fn numbers(found: &Captures<'_>, first: usize) -> [u64; 3] {
    let number = |at| found.get(at).and_then(|it| it.as_str().parse().ok());
    [first, first + 1, first + 2].map(|at| number(at).unwrap_or(0))
}

/// `satisfiesSemverRange`: any `||` group all of whose bounds hold.
fn satisfies(version: &str, range: &str) -> bool {
    static VERSION: LazyLock<Option<Regex>> = LazyLock::new(|| {
        pattern(
            r"^([0-9]+)(?:\.([0-9]+))?(?:\.([0-9]+))?(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$",
        )
    });
    static SPACED: LazyLock<Option<Regex>> =
        LazyLock::new(|| pattern(r"(\^|>=|>|<=|<|=)\s+(v?[0-9])"));
    static BOUND: LazyLock<Option<Regex>> = LazyLock::new(|| {
        pattern(r"^(\^|>=|>|<=|<|=)?\s*v?([0-9]+)(?:\.([0-9]+))?(?:\.([0-9]+))?$")
    });
    let (Some(plain), Some(spaced), Some(bound)) = (&*VERSION, &*SPACED, &*BOUND) else {
        return false;
    };
    let version = version.trim();
    let version = version.strip_prefix('v').unwrap_or(version);
    let Some(found) = plain.captures(version) else {
        return false;
    };
    let version = numbers(&found, 1);
    range.split("||").any(|group| {
        let group = spaced.replace_all(group.trim(), "$1$2");
        let mut bounds = group.split_whitespace().peekable();
        bounds.peek().is_some()
            && bounds.all(|one| {
                let Some(one) = bound.captures(one) else {
                    return false;
                };
                let target = numbers(&one, 2);
                let compared = version.cmp(&target);
                match one.get(1).map_or("=", |it| it.as_str()) {
                    "^" if compared == Ordering::Less => false,
                    "^" if target[0] > 0 || one.get(3).is_none() => version[0] == target[0],
                    "^" if target[1] > 0 || one.get(4).is_none() => {
                        version[0] == 0 && version[1] == target[1]
                    }
                    "^" => version == [0, 0, target[2]],
                    ">=" => compared != Ordering::Less,
                    ">" => compared == Ordering::Greater,
                    "<=" => compared != Ordering::Greater,
                    "<" => compared == Ordering::Less,
                    _ => compared == Ordering::Equal,
                }
            })
    })
}

/// `resolveProviderCompatibility`: what the first policy for the driver that is
/// meant for this release says.
fn resolve(policies: &[Policy], driver: &str, version: Option<&str>) -> Option<Value> {
    let policy = policies.iter().find(|policy| {
        policy.driver.as_str() == driver && satisfies(STANDS_FOR, policy.t3_code_range.as_str())
    })?;
    static PLAIN: LazyLock<Option<Regex>> = LazyLock::new(|| pattern(r"^[0-9]+\.[0-9]+\.[0-9]+$"));
    let unprefixed = version.map(|it| it.strip_prefix('v').unwrap_or(it));
    // Without a pattern, build hashes, revisions and prereleases stay unknown.
    let named = policy.version_pattern.as_ref();
    let stable = named
        .and_then(|it| pattern(it.as_str()))
        .zip(unprefixed)
        .and_then(|(named, version)| Some(named.captures(version)?.get(1)?.as_str()))
        .filter(|found| !found.is_empty())
        .or(unprefixed);
    let status = stable
        .filter(|stable| PLAIN.as_ref().is_some_and(|plain| plain.is_match(stable)))
        .and_then(|stable| {
            let mut ranges = policy.ranges.iter();
            let found = ranges.find(|entry| satisfies(stable, entry.range.as_str()))?;
            serde_json::to_value(found.status).ok()
        })
        .unwrap_or_else(|| "unknown".into());
    let message = match status.as_str() {
        Some("broken") => {
            Some("This provider version is known to be incompatible with this T3 Code release.")
        }
        Some("unsupported") => {
            Some("This provider version is outside the supported range for this T3 Code release.")
        }
        Some("graceful") => {
            Some("This provider version has limited compatibility with this T3 Code release.")
        }
        _ => None,
    };
    let version = policy.recommended_version.as_ref().map(|it| it.as_str());
    let range = policy.recommended_range.as_ref().map(|it| it.as_str());
    let message = message.map(|message| match version.or(range) {
        Some(recommended) => format!("{message} Use {recommended}."),
        None => message.to_owned(),
    });
    Some(json!({
        "status": status,
        "message": message,
        "recommendedVersion": version,
        "recommendedRange": range,
    }))
}

impl Manifest {
    /// The `compatibilityAdvisory` of `version` of `driver`
    /// (`providerCompatibility`): by this manifest, or by the built-in one
    /// where this one says nothing of the driver.
    #[must_use]
    pub fn compatibility(&self, driver: &str, version: Option<&str>) -> Option<Value> {
        resolve(&self.policies, driver, version)
            .or_else(|| resolve(&bundled().policies, driver, version))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_hold_as_upstream_has_them() {
        for (version, range, holds) in [
            ("1.2.3", ">=1.2.0 <2", true),
            ("2.0.0", ">=1.2.0 <2", false),
            ("1.4.1", "=1.4.5 || =1.4.1", true),
            ("v0.2.5", "^0.2.0", true),
            ("0.3.0", "^0.2.0", false),
            ("1.0.0-beta", ">= 1.0.0", true),
            ("1.0", "1.0.0", true),
            ("x", ">=0", false),
        ] {
            assert_eq!(satisfies(version, range), holds, "{version} in {range}");
        }
    }
}
