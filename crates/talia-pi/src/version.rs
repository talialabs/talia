//! Which Pi runs, and what is said of it (`parseGenericCliVersion`, and the
//! `pi` entry of upstream's compatibility policy).

use serde_json::{Value, json};

const RECOMMENDED: &str = ">=1.0.0";

/// The first `x.y.z` of what `pi --version` prints.
pub fn parse(output: &str) -> Option<String> {
    regex!(VERSION, r"(?-u:\b)v?([0-9]+\.[0-9]+\.[0-9]+)(?-u:\b)");
    VERSION.captures(output).map(|found| found[1].to_owned())
}

fn broken(version: &str) -> bool {
    let mut parts = version
        .split('.')
        .map(|part| part.parse::<u64>().unwrap_or(0));
    let mut next = || parts.next().unwrap_or(0);
    (next(), next(), next()) < (0, 84, 3)
}

/// Why a version is not run at all.
pub fn refusal(version: &str) -> Option<String> {
    broken(version).then(|| {
        format!(
            "Pi {version} does not work with this T3 Code release. Update Pi to {RECOMMENDED}, then retry."
        )
    })
}

/// `compatibilityAdvisory` of a snapshot.
pub fn advisory(version: Option<&str>) -> Value {
    let (status, message) = match version {
        None => ("unknown", None),
        Some(version) => match refusal(version) {
            Some(message) => ("broken", Some(message)),
            None => ("supported", None),
        },
    };
    json!({
        "status": status,
        "message": message,
        "recommendedVersion": null,
        "recommendedRange": RECOMMENDED,
    })
}
