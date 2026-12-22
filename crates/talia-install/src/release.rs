//! Which release there is and where it comes from
//! (`antigravityCliRelease.ts`).

use serde::Deserialize;
use serde_json::Value;
use url::Url;

const MANIFESTS: &str =
    "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests";
const DOWNLOADS: &str = "https://storage.googleapis.com/antigravity-public/antigravity-cli/";

/// Where releases come from.
#[derive(Debug, Clone)]
pub struct Source {
    manifests: String,
    /// What the address of a release has to start with.
    downloads: String,
    /// The server is on this machine, so it is spoken to without TLS.
    local: bool,
}

impl Source {
    #[must_use]
    pub fn google() -> Self {
        Self {
            manifests: MANIFESTS.to_owned(),
            downloads: DOWNLOADS.to_owned(),
            local: false,
        }
    }

    #[must_use]
    pub fn is_local(&self) -> bool {
        self.local
    }

    /// A release server on this machine, for tests. Nothing else can stand in
    /// for Google's: any other address is refused.
    #[must_use]
    pub fn local(base: &str) -> Option<Self> {
        let url = Url::parse(base).ok()?;
        let here = matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
        (url.scheme() == "http" && here && url.path() == "/").then(|| {
            let base = base.trim_end_matches('/');
            Self {
                manifests: format!("{base}/manifests"),
                downloads: format!("{base}/antigravity-cli/"),
                local: true,
            }
        })
    }

    #[must_use]
    pub fn manifest(&self, target: &str) -> String {
        format!("{}/{target}.json", self.manifests)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    TarGz,
    /// The program itself, as for Windows.
    Executable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub version: String,
    pub url: String,
    /// 128 lower-case hex digits.
    pub sha512: String,
    pub executable: String,
    pub format: Format,
}

/// The name of the manifest for a system and processor, as Node names both.
#[must_use]
pub fn target(platform: &str, arch: &str, musl: bool) -> Option<String> {
    if !matches!(platform, "darwin" | "linux" | "win32") || !matches!(arch, "x64" | "arm64") {
        return None;
    }
    let os = if platform == "win32" {
        "windows"
    } else {
        platform
    };
    let cpu = if arch == "x64" { "amd64" } else { arch };
    let libc = if platform == "linux" && musl {
        "_musl"
    } else {
        ""
    };
    Some(format!("{os}_{cpu}{libc}"))
}

#[derive(Deserialize)]
struct Manifest {
    version: String,
    url: String,
    sha512: String,
}

fn is_version(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|it| it.is_ascii_digit()))
}

/// What a manifest names (`parseAntigravityCliRelease`): nothing unless the
/// address is exactly the one this system's release has.
#[must_use]
pub fn parse(
    manifest: &Value,
    source: &Source,
    platform: &str,
    arch: &str,
    musl: bool,
) -> Option<Asset> {
    let manifest = Manifest::deserialize(manifest).ok()?;
    target(platform, arch, musl)?;
    let digest = &manifest.sha512;
    if !is_version(&manifest.version)
        || digest.len() != 128
        || !digest.bytes().all(|it| it.is_ascii_hexdigit())
    {
        return None;
    }
    let os = match platform {
        "darwin" => "mac",
        "win32" => "windows",
        _ => "linux",
    };
    let cpu = if arch == "x64" { "x64" } else { "arm64" };
    let libc = if platform == "linux" && musl {
        "_musl"
    } else {
        ""
    };
    let windows = platform == "win32";
    let extension = if windows { "exe" } else { "tar.gz" };
    let folder = format!(
        "{}-{}{}",
        if windows { "windows" } else { platform },
        if arch == "arm64" { "arm" } else { "x64" },
        if libc.is_empty() { "" } else { "-musl" },
    );
    let prefix = format!("{}{}-", source.downloads, manifest.version);
    let rest = manifest.url.strip_prefix(&prefix)?;
    let (build, file) = rest.split_once('/')?;
    if build.is_empty()
        || !build.bytes().all(|it| it.is_ascii_digit())
        || file != format!("{folder}/cli_{os}_{cpu}{libc}.{extension}")
    {
        return None;
    }
    Some(Asset {
        version: manifest.version,
        url: manifest.url,
        sha512: manifest.sha512.to_ascii_lowercase(),
        executable: if windows { "agy.exe" } else { "antigravity" }.to_owned(),
        format: if windows {
            Format::Executable
        } else {
            Format::TarGz
        },
    })
}
