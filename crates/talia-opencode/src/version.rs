//! Which OpenCode runs, and what talia says about it (`versionProbe.ts`,
//! `providerCompatibility.ts`).

use serde_json::{Value, json};

/// The first `x.y.z` of what `opencode --version` prints.
pub(crate) fn parse(output: &str) -> Option<String> {
    regex!(VERSION, r"(?-u:\b)v?([0-9]+\.[0-9]+\.[0-9]+)(?-u:\b)");
    VERSION.captures(output).map(|found| found[1].to_owned())
}

fn numbers(version: &str) -> Option<(u64, u64, u64)> {
    regex!(
        PARTS,
        r"^([0-9]+)\.([0-9]+)\.([0-9]+)(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$"
    );
    let found = PARTS.captures(version)?;
    let part = |index: usize| found[index].parse().ok();
    Some((part(1)?, part(2)?, part(3)?))
}

/// Whether it keeps goals of its own.
pub(crate) fn native_goals(version: &str) -> bool {
    numbers(version).is_some_and(|found| found >= (2, 2, 5))
}

/// Whether it compacts ahead of time by itself unless told not to.
pub(crate) fn precomputes(version: &str) -> bool {
    numbers(version).is_some_and(|found| found >= (2, 3, 1))
}

/// OpenCode 2 speaks another protocol, and `v2` holds it.
pub(crate) fn is_second_generation(version: &str) -> bool {
    numbers(version).is_some_and(|(major, _, _)| major >= 2)
}

const RECOMMENDED: &str = ">=2.0.18";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Support {
    Supported,
    Graceful,
    Unsupported,
    Broken,
    Unknown,
}

fn support(version: Option<&str>) -> Support {
    match version.and_then(numbers) {
        None => Support::Unknown,
        Some(found) if found >= (2, 0, 18) => Support::Supported,
        Some(found) if found >= (2, 0, 0) => Support::Unsupported,
        Some(found) if found >= (1, 14, 19) => Support::Graceful,
        Some(_) => Support::Broken,
    }
}

/// Why a version is not run at all.
pub(crate) fn refusal(version: Option<&str>) -> Option<String> {
    (support(version) == Support::Broken).then(|| {
        format!(
            "OpenCode {} does not work with this T3 Code release. Update OpenCode to {RECOMMENDED}, then retry.",
            version.unwrap_or_default()
        )
    })
}

/// Why no thread and no text runs on an OpenCode 2.
pub(crate) fn unusable_second(version: &str) -> Option<String> {
    is_second_generation(version)
        .then(|| "OpenCode 2 is not supported by this server yet. Use OpenCode 1.x.".to_owned())
}

/// Why nothing is asked of a server of this version.
pub(crate) fn unusable(version: &str) -> Option<String> {
    unusable_second(version).or_else(|| refusal(Some(version)))
}

/// `compatibilityAdvisory` of a snapshot.
pub(crate) fn advisory(version: Option<&str>) -> Value {
    let (status, message) = match support(version) {
        Support::Supported => ("supported", None),
        Support::Unknown => ("unknown", None),
        Support::Graceful => (
            "graceful",
            Some(format!(
                "This provider version has limited compatibility with this T3 Code release. Use {RECOMMENDED}."
            )),
        ),
        Support::Unsupported => (
            "unsupported",
            Some(format!(
                "This provider version is not supported by this T3 Code release. Use {RECOMMENDED}."
            )),
        ),
        Support::Broken => ("broken", refusal(version)),
    };
    json!({
        "status": status,
        "message": message,
        "recommendedVersion": null,
        "recommendedRange": RECOMMENDED,
    })
}
