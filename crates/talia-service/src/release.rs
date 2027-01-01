//! Which release `talia update` takes: versions, channels and checksums.
//! Upstream: `packages/shared/src/cliRelease.ts` and `cloud/serviceProtocol.ts`.
//! `tests/upstream/update.mjs` records what those say.

use std::cmp::Ordering;

use serde::Deserialize;

/// The file of a release with the digests of all its downloads.
pub const CHECKSUMS: &str = "SHA256SUMS";

/// By the version's name alone, as upstream: `1.2.3-nightly.20261223.1` is of
/// nightly, `1.2.3-preview.20261223.1` of preview, and any other is stable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Stable,
    Nightly,
    Preview,
}

impl Channel {
    pub const ALL: [Self; 3] = [Self::Stable, Self::Nightly, Self::Preview];

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Nightly => "nightly",
            Self::Preview => "preview",
        }
    }

    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|channel| channel.name() == name)
    }

    /// `cliReleaseChannelOf`.
    pub(crate) fn of(version: &str) -> Self {
        let numbered = |rest: &str| {
            rest.split_once('.')
                .is_some_and(|(day, number)| day.len() == 8 && is_digits(day) && is_digits(number))
        };
        let Some((core, rest)) = version.split_once('-') else {
            return Self::Stable;
        };
        if core.is_empty() || core.contains('+') {
            return Self::Stable;
        }
        for channel in [Self::Nightly, Self::Preview] {
            let rest = rest.strip_prefix(channel.name());
            if rest
                .and_then(|rest| rest.strip_prefix('.'))
                .is_some_and(numbered)
            {
                return channel;
            }
        }
        Self::Stable
    }
}

fn is_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// `isExactServiceVersion`: a whole version by the rules of semver.
pub(crate) fn is_exact(version: &str) -> bool {
    let is_number = |text: &str| is_digits(text) && (text == "0" || !text.starts_with('0'));
    let is_word = |text: &str| {
        !text.is_empty()
            && text
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    };
    let (version, build) = match version.split_once('+') {
        Some((version, build)) => (version, Some(build)),
        None => (version, None),
    };
    let (core, pre) = match version.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (version, None),
    };
    core.split('.').count() == 3
        && core.split('.').all(is_number)
        && pre.is_none_or(|pre| {
            pre.split('.')
                .all(|part| is_word(part) && (!is_digits(part) || is_number(part)))
        })
        && build.is_none_or(|build| build.split('.').all(is_word))
}

/// `compareExactServiceVersions`.
pub(crate) fn compare(left: &str, right: &str) -> Ordering {
    // Numbers of any length.
    let numbers = |a: &str, b: &str| {
        let (a, b) = (a.trim_start_matches('0'), b.trim_start_matches('0'));
        a.len().cmp(&b.len()).then_with(|| a.cmp(b))
    };
    let parse = |version: &str| {
        let version = version.split('+').next().unwrap_or_default().to_owned();
        let (core, pre) = match version.split_once('-') {
            Some((core, pre)) => (core.to_owned(), Some(pre.to_owned())),
            None => (version, None),
        };
        let core: Vec<String> = core.split('.').map(str::to_owned).collect();
        let pre: Vec<String> = pre
            .map(|pre| pre.split('.').map(str::to_owned).collect())
            .unwrap_or_default();
        (core, pre)
    };
    let ((a, a_pre), (b, b_pre)) = (parse(left), parse(right));
    for index in 0..3 {
        let part = |core: &[String]| core.get(index).cloned().unwrap_or_default();
        let ordering = numbers(&part(&a), &part(&b));
        if ordering.is_ne() {
            return ordering;
        }
    }
    if a_pre.is_empty() || b_pre.is_empty() {
        return a_pre.is_empty().cmp(&b_pre.is_empty());
    }
    for (a, b) in a_pre.iter().zip(&b_pre) {
        let ordering = match (is_digits(a), is_digits(b)) {
            (true, true) => numbers(a, b),
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, false) => a.cmp(b),
        };
        if ordering.is_ne() {
            return ordering;
        }
    }
    a_pre.len().cmp(&b_pre.len())
}

/// A file of a release, as GitHub lists it.
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Asset {
    pub id: u64,
    pub name: String,
    pub size: u64,
    /// `uploaded`, when all of it is there.
    pub state: Option<String>,
    /// `sha256:<hex>`, by GitHub's own reckoning. Older files have none.
    pub digest: Option<String>,
}

/// A release, as GitHub lists it.
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    /// When it came out. A draft has none.
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub assets: Vec<Asset>,
}

impl Release {
    /// The version that the tag names: `v1.2.3`, maybe with `-` and more.
    pub(crate) fn version(&self) -> Option<&str> {
        let version = self.tag_name.strip_prefix('v')?;
        let (core, pre) = match version.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (version, None),
        };
        let is_core = core.split('.').count() == 3 && core.split('.').all(is_digits);
        let is_pre = |pre: &str| {
            !pre.is_empty()
                && pre
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b".-".contains(&byte))
        };
        (is_core && pre.is_none_or(is_pre)).then_some(version)
    }
}

/// `newestCliReleaseVersion`: the first of the channel in GitHub's list, which
/// has the newest first. That GitHub calls a release a pre-release says nothing
/// here, as in upstream: a version with a suffix is one.
pub(crate) fn newest(
    releases: &[Release],
    channel: Channel,
    include_drafts: bool,
) -> Option<&Release> {
    releases
        .iter()
        .filter(|release| include_drafts || !release.draft)
        .find(|release| {
            release
                .version()
                .is_some_and(|it| Channel::of(it) == channel)
        })
}

/// `parseChecksums`: the names and digests of a `SHA256SUMS`, in its order.
pub(crate) fn checksums(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            let (digest, rest) = line.split_at_checked(64)?;
            let name = rest.trim_start();
            if !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) || name.len() == rest.len() {
                return None;
            }
            // The star of a file that was read as bytes, unless it is the name.
            let is_name = |name: &&str| !name.is_empty() && !name.starts_with(char::is_whitespace);
            let bare = name.strip_prefix('*').filter(is_name);
            let name = bare.or(Some(name).filter(is_name))?;
            Some((name.to_owned(), digest.to_ascii_lowercase()))
        })
        .collect()
}

/// What a release calls the machines it has a server for
/// (`.github/workflows/release.yml`), by Rust's names for them.
#[must_use]
pub fn platform(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("linux", "x86_64") => Some("linux-x64"),
        ("linux", "aarch64") => Some("linux-arm64"),
        ("macos", "aarch64") => Some("macos-arm64"),
        _ => None,
    }
}

/// The release that a `VERSION` names, which only a download does.
pub(crate) fn of_package(version: &str) -> Option<&str> {
    let mut named = version
        .lines()
        .filter_map(|line| line.strip_prefix("release "));
    let first = named.next()?.trim();
    (named.next().is_none() && is_exact(first)).then_some(first)
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn recorded() -> Value {
        serde_json::from_str(include_str!("../tests/upstream/update.json")).unwrap()
    }

    #[test]
    fn versions_are_read_and_ordered_as_upstream_does() {
        let recorded = recorded();
        let versions = recorded["versions"].as_array().unwrap();
        assert!(versions.len() > 20);
        for case in versions {
            let version = case["version"].as_str().unwrap();
            assert_eq!(Channel::of(version).name(), case["channel"], "{version}");
            assert_eq!(is_exact(version), case["exact"], "{version}");
        }
        for case in recorded["compared"].as_array().unwrap() {
            let (left, right) = (case[0].as_str().unwrap(), case[1].as_str().unwrap());
            let ordering = i64::from(compare(left, right) as i8);
            assert_eq!(ordering, case[2].as_i64().unwrap(), "{left} {right}");
        }
    }

    /// Until `0.1.0-rehearsal.N` talia's versions had a suffix; 0.2.0 is the
    /// first without. Both are of one channel.
    #[test]
    fn whole_versions_come_after_the_rehearsals() {
        let order = [
            "0.1.0-rehearsal.9",
            "0.1.0-rehearsal.65",
            "0.1.0-rehearsal.100",
            "0.2.0",
            "0.2.9",
            "0.2.10",
            "0.3.0",
        ];
        for pair in order.windows(2) {
            assert!(compare(pair[0], pair[1]).is_lt(), "{pair:?}");
        }
        for version in order {
            assert!(is_exact(version) && Channel::of(version) == Channel::Stable);
        }
        for version in ["0.2", "0.2.1-", "00.2.1", "0.2.1.4"] {
            assert!(!is_exact(version), "{version}");
        }
    }

    #[test]
    fn checksums_are_read_as_upstream_does() {
        for case in recorded()["checksums"].as_array().unwrap() {
            // Upstream's is a map, where the last of a name counts.
            let mut read: Vec<(String, String)> = Vec::new();
            for (name, digest) in checksums(case["text"].as_str().unwrap()) {
                match read.iter_mut().find(|(there, _)| *there == name) {
                    Some(there) => there.1 = digest,
                    None => read.push((name, digest)),
                }
            }
            let read = serde_json::to_value(read).unwrap();
            assert_eq!(read, case["read"], "{}", case["text"]);
        }
    }

    #[test]
    fn a_package_names_its_release_once() {
        let web = "talia 1111111\nweb app 2222222\n";
        assert_eq!(of_package(&format!("{web}release 0.1.0\n")), Some("0.1.0"));
        assert_eq!(of_package(web), None);
        assert_eq!(of_package(&format!("{web}release soon\n")), None);
        let twice = format!("{web}release 0.1.0\nrelease 0.2.0\n");
        assert_eq!(of_package(&twice), None);
    }
}
