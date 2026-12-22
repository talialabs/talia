//! Which OpenCode runs, and what talia says about it (`versionProbe.ts`,
//! `providerCompatibility.ts`).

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

/// OpenCode 2 speaks another protocol, which talia does not yet.
pub(crate) fn is_second_generation(version: &str) -> bool {
    numbers(version).is_some_and(|(major, _, _)| major >= 2)
}

const RECOMMENDED: &str = ">=2.0.18";

/// Why a version is not run at all.
pub(crate) fn refusal(version: Option<&str>) -> Option<String> {
    let old = version
        .and_then(numbers)
        .is_some_and(|found| found < (1, 14, 19));
    old.then(|| {
        format!(
            "OpenCode {} does not work with this T3 Code release. Update OpenCode to {RECOMMENDED}, then retry.",
            version.unwrap_or_default()
        )
    })
}

/// Why nothing is asked of a server of this version.
pub(crate) fn unusable(version: &str) -> Option<String> {
    if is_second_generation(version) {
        Some("OpenCode 2 is not supported by this server yet. Use OpenCode 1.x.".to_owned())
    } else {
        refusal(Some(version))
    }
}
