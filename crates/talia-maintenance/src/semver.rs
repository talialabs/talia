//! The order of versions as upstream's `compareSemverVersions` has it.

use std::cmp::Ordering;

use talia_prims::collate;

struct Semver {
    numbers: [u64; 3],
    prerelease: Vec<String>,
}

fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// `1.2` reads as `1.2.0`; build metadata does not count.
fn parse(version: &str) -> Option<Semver> {
    let version = version.trim().split('+').next().unwrap_or_default();
    let (main, prerelease) = version.split_once('-').unwrap_or((version, ""));
    let mut segments: Vec<&str> = main.split('.').map(str::trim).collect();
    if segments.iter().any(|segment| segment.is_empty()) {
        return None;
    }
    while segments.len() < 3 {
        segments.push("0");
    }
    // `v` is taken off what is left of the whole.
    segments[0] = segments[0].strip_prefix('v').unwrap_or(segments[0]);
    if segments.len() != 3 || !segments.iter().all(|segment| digits(segment)) {
        return None;
    }
    let number = |text: &str| text.parse().unwrap_or(u64::MAX);
    Some(Semver {
        numbers: [
            number(segments[0]),
            number(segments[1]),
            number(segments[2]),
        ],
        prerelease: prerelease
            .split('.')
            .map(str::trim)
            .filter(|segment| !segment.is_empty())
            .map(str::to_owned)
            .collect(),
    })
}

fn identifier(left: &str, right: &str) -> Ordering {
    match (digits(left), digits(right)) {
        (true, true) => {
            let (left, right) = (left.trim_start_matches('0'), right.trim_start_matches('0'));
            left.len().cmp(&right.len()).then_with(|| left.cmp(right))
        }
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        (false, false) => left.cmp(right),
    }
}

/// Text that is no version is ordered as text.
#[must_use]
pub fn compare(left: &str, right: &str) -> Ordering {
    let (Some(a), Some(b)) = (parse(left), parse(right)) else {
        return collate::locale_compare(left, right);
    };
    a.numbers.cmp(&b.numbers).then_with(|| {
        match (a.prerelease.is_empty(), b.prerelease.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => {
                let pairs = a.prerelease.iter().zip(&b.prerelease);
                pairs
                    .map(|(left, right)| identifier(left, right))
                    .find(|order| order.is_ne())
                    .unwrap_or_else(|| a.prerelease.len().cmp(&b.prerelease.len()))
            }
        }
    })
}
