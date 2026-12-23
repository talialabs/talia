//! Which Codex releases there are and where they come from
//! (`CodexInstallation.ts`, `managedRelease.ts`, `semver.ts`). Nothing here
//! fetches: see [`crate::download`].

use std::cmp::Ordering;

use talia_prims::js;
use url::Url;

/// The newest release that upstream's own code installs without asking.
pub const PIN_VERSION: &str = "0.166.0";

/// `RELEASES`, of the systems talia runs on: the system, the name of the
/// package, its SHA-256 and its size.
const PINNED: [(&str, &str, &str, u64); 4] = [
    (
        "darwin-arm64",
        "aarch64-apple-darwin",
        "55a440cb579f970abe7c79ab181e54b0ea4c419be99f333bbd868eebac9c21f0",
        165_951_869,
    ),
    (
        "darwin-x64",
        "x86_64-apple-darwin",
        "1cb65690230be5982c654ba2655e3a3b594dce9c55b780e78bfdfeff829d7ad9",
        180_076_524,
    ),
    (
        "linux-arm64",
        "aarch64-unknown-linux-musl",
        "7821b77dda2e6283fb1f63f3165177a271da8833e857cf673c6ca1c9db3bfcc6",
        187_370_368,
    ),
    (
        "linux-x64",
        "x86_64-unknown-linux-musl",
        "1d44b28bc4ac9937d7d3532264baa68a507ce364956a0d4ebb856f331cdee254",
        199_694_962,
    ),
];

const LATEST: &str = "https://registry.npmjs.org/@openai/codex/latest";
const RELEASES: &str = "https://github.com/openai/codex/releases/download";
const CHECKSUMS: &str = "codex-package_SHA256SUMS";

/// One package of Codex for one system.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub version: String,
    pub target: String,
    pub url: String,
    pub sha256: String,
    /// `None` for a release found after the pin: its checksum is published
    /// without a size.
    pub bytes: Option<u64>,
}

/// The pinned package for `platform` and `arch`, as Node names both.
#[must_use]
pub fn pinned(platform: &str, arch: &str) -> Option<Asset> {
    let key = format!("{platform}-{arch}");
    let (_, target, sha256, bytes) = PINNED.iter().find(|entry| entry.0 == key)?;
    Some(Asset {
        version: PIN_VERSION.to_owned(),
        target: (*target).to_owned(),
        url: package_url(RELEASES, PIN_VERSION, target),
        sha256: (*sha256).to_owned(),
        bytes: Some(*bytes),
    })
}

fn package_name(target: &str) -> String {
    format!("codex-package-{target}.tar.gz")
}

fn package_url(releases: &str, version: &str, target: &str) -> String {
    format!("{releases}/rust-v{version}/{}", package_name(target))
}

/// Where releases come from.
#[derive(Debug, Clone)]
pub struct Source {
    pin: Option<Asset>,
    latest: String,
    releases: String,
    local: bool,
}

/// What stands in for the pinned package on a release server on this machine.
#[derive(Debug, Clone)]
pub struct LocalPin {
    pub version: String,
    pub sha256: String,
    pub bytes: u64,
}

impl Source {
    /// OpenAI's releases, on GitHub and npm, with the pin for this machine.
    #[must_use]
    pub fn openai(platform: &str, arch: &str) -> Self {
        Self {
            pin: pinned(platform, arch),
            latest: LATEST.to_owned(),
            releases: RELEASES.to_owned(),
            local: false,
        }
    }

    /// A release server on this machine, for tests. Nothing else can stand in
    /// for OpenAI's: any other address is refused.
    #[must_use]
    pub fn local(base: &str, platform: &str, arch: &str, pin: LocalPin) -> Option<Self> {
        let url = Url::parse(base).ok()?;
        let here = matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
        if url.scheme() != "http" || !here || url.path() != "/" || !is_version(&pin.version) {
            return None;
        }
        let base = base.trim_end_matches('/');
        let releases = format!("{base}/releases");
        let target = pinned(platform, arch)?.target;
        Some(Self {
            pin: Some(Asset {
                url: package_url(&releases, &pin.version, &target),
                version: pin.version,
                target,
                sha256: pin.sha256,
                bytes: Some(pin.bytes),
            }),
            latest: format!("{base}/latest"),
            releases,
            local: true,
        })
    }

    #[must_use]
    pub fn pin(&self) -> Option<&Asset> {
        self.pin.as_ref()
    }

    #[must_use]
    pub fn is_local(&self) -> bool {
        self.local
    }

    /// The address that names the newest release.
    #[must_use]
    pub fn latest_url(&self) -> &str {
        &self.latest
    }

    /// The list of checksums of `version`.
    #[must_use]
    pub fn checksums_url(&self, version: &str) -> String {
        format!("{}/rust-v{version}/{CHECKSUMS}", self.releases)
    }

    /// The package of `version` for the pin's system, if `checksums` names it.
    #[must_use]
    pub fn found(&self, version: &str, checksums: &str) -> Option<Asset> {
        let target = &self.pin.as_ref()?.target;
        let sha256 = checksum_of(checksums, &package_name(target))?;
        Some(Asset {
            version: version.to_owned(),
            target: target.clone(),
            url: package_url(&self.releases, version, target),
            sha256,
            bytes: None,
        })
    }
}

/// `parseChecksums`: the last line that names `file`, lower case.
#[must_use]
pub fn checksum_of(text: &str, file: &str) -> Option<String> {
    let named = |line: &str| {
        let line = js::trim(line);
        let digest = line.get(..64)?;
        if !digest.bytes().all(|it| it.is_ascii_hexdigit()) {
            return None;
        }
        let rest = &line[64..];
        let name = js::trim_start(rest);
        if name.len() == rest.len() {
            return None;
        }
        let name = match name.strip_prefix('*') {
            Some(after) if !after.is_empty() && js::trim_start(after).len() == after.len() => after,
            _ => name,
        };
        (name == file).then(|| digest.to_ascii_lowercase())
    };
    text.split('\n')
        .filter_map(|line| named(line.strip_suffix('\r').unwrap_or(line)))
        .next_back()
}

/// `^\d+\.\d+\.\d+(?:-[a-zA-Z0-9.-]+)?$`, which every version that is read
/// from a file or a server has to be: it becomes the name of a folder.
#[must_use]
pub fn is_version(version: &str) -> bool {
    let (main, suffix) = match version.split_once('-') {
        Some((main, suffix)) => (main, Some(suffix)),
        None => (version, None),
    };
    let number = |part: &str| !part.is_empty() && part.bytes().all(|it| it.is_ascii_digit());
    let mark = |it: u8| it.is_ascii_alphanumeric() || matches!(it, b'.' | b'-');
    let parts: Vec<&str> = main.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|part| number(part))
        && suffix.is_none_or(|it| !it.is_empty() && it.bytes().all(mark))
}

struct Semver<'a> {
    numbers: [u128; 3],
    pre: Vec<&'a str>,
}

/// `parseSemver` for the versions that [`is_version`] lets through.
fn parse(version: &str) -> Option<Semver<'_>> {
    let version = version.split('+').next().unwrap_or_default();
    let (main, pre) = version.split_once('-').unwrap_or((version, ""));
    let mut numbers = main.split('.').map(str::parse::<u128>);
    let mut number = || numbers.next()?.ok();
    let parsed = [number()?, number()?, number()?];
    if numbers.next().is_some() {
        return None;
    }
    Some(Semver {
        numbers: parsed,
        pre: pre.split('.').filter(|it| !it.is_empty()).collect(),
    })
}

fn part(left: &str, right: &str) -> Ordering {
    match (left.parse::<u128>(), right.parse::<u128>()) {
        (Ok(left), Ok(right)) => left.cmp(&right),
        (Ok(_), Err(_)) => Ordering::Less,
        (Err(_), Ok(_)) => Ordering::Greater,
        (Err(_), Err(_)) => left.cmp(right),
    }
}

/// `compareSemverVersions`
#[must_use]
pub fn compare(left: &str, right: &str) -> Ordering {
    let (Some(a), Some(b)) = (parse(left), parse(right)) else {
        return left.cmp(right);
    };
    a.numbers
        .cmp(&b.numbers)
        .then_with(|| match (a.pre.is_empty(), b.pre.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => {
                let ordered = a.pre.iter().zip(&b.pre).map(|(a, b)| part(a, b));
                let first = ordered.into_iter().find(|it| it.is_ne());
                first.unwrap_or_else(|| a.pre.len().cmp(&b.pre.len()))
            }
        })
}

/// `selectManagedRelease`: what `start` downloads. A fresh install gets the
/// pinned release, an existing one the newest known one above it; `None` when
/// nothing newer is known, and the installed one is checked instead.
#[must_use]
pub fn select<'a>(
    installed: Option<&str>,
    pin: Option<&'a Asset>,
    upstream: Option<&'a Asset>,
) -> Option<&'a Asset> {
    let Some(installed) = installed else {
        return pin;
    };
    let newer = |candidate: &str, current: &str| match (parse(candidate), parse(current)) {
        (Some(_), Some(_)) => compare(candidate, current).is_gt(),
        _ => candidate != current,
    };
    let mut selected: Option<&Asset> = None;
    for candidate in [pin, upstream].into_iter().flatten() {
        let current = selected.map_or(installed, |it| it.version.as_str());
        if newer(&candidate.version, current) {
            selected = Some(candidate);
        }
    }
    selected
}
