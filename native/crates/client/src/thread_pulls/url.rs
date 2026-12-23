//! What a pull request's address names (`parseChangeRequestUrl` of each forge's definition, in the
//! order the registry lets them claim one) and the one spelling of a key
//! (`normalizeThreadPullRequestKey`).

use std::fmt;

use ::url::Url;

const GITCAFE: [&str; 2] = ["git.cafe", "staging.git.cafe"];
const TANSTACK: &str = "source.tanstack.com";
const CURSOR: &str = "origin.cursor.com";
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// What a pull request's address names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parsed {
    pub host: String,
    pub repository: String,
    pub number: u64,
    /// The host with its port, where that is part of its name.
    pub authority: Option<String>,
    pub forge: &'static str,
}

/// A pull request by its host, repository and number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    pub host: String,
    pub repository: String,
    pub number: u64,
}

impl fmt::Display for Key {
    fn fmt(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(to, "{}/{}#{}", self.host, self.repository, self.number)
    }
}

pub(super) fn web(address: &str) -> Option<Url> {
    let url = Url::parse(address).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

/// The host of an address, with its port where it is not the scheme's own.
pub(super) fn with_port(url: &Url) -> Option<String> {
    let host = url.host_str()?.to_lowercase();
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    })
}

/// `None` where no forge has addresses of this shape.
#[must_use]
pub fn parse(address: &str) -> Option<Parsed> {
    let url = web(address)?;
    let host = url.host_str()?.to_lowercase();
    let segments: Vec<&str> = url.path().split('/').skip(1).collect();
    let found = |forge: &'static str, repository: String, number: u64, authority| {
        Some(Parsed {
            host: host.clone(),
            repository,
            number,
            authority,
            forge,
        })
    };

    if GITCAFE.contains(&host.as_str())
        && let Some((repository, number)) = two(&segments, &["pull", "pulls"])
    {
        return found("gitcafe", canonical_path(&repository), number, None);
    }
    if host == TANSTACK
        && let [owner, name, "pull", number, ..] = segments[..]
    {
        let owner = without_owner_mark(owner);
        if !owner.is_empty() && !owner.contains(['@', '%']) && !name.is_empty() {
            let repository = canonical_path(&format!("{owner}/{name}"));
            let repository = without_private(&repository).to_owned();
            return found("tanstack-source", repository, positive(number)?, None);
        }
    }
    if matches!(host.as_str(), "cursor.com" | "www.cursor.com")
        && segments.first() == Some(&"codebase")
        && let Some((repository, number)) = two(&segments[1..], &["pull"])
    {
        return Some(Parsed {
            host: CURSOR.to_owned(),
            repository: repository.to_lowercase(),
            number,
            authority: None,
            forge: "cursor-origin",
        });
    }
    let filled = |parts: &[&str]| parts.iter().all(|part| !part.is_empty());
    // Azure DevOps: `…/_git/repository/pullrequest/n`.
    let azure = segments.windows(4).enumerate().rev().find(|(at, window)| {
        window[0] == "_git"
            && !window[1].is_empty()
            && window[2] == "pullrequest"
            && positive(window[3]).is_some()
            && filled(&segments[..*at])
    });
    if let Some((at, window)) = azure {
        let repository = canonical_path(&segments[..at + 2].join("/"));
        let authority = url.port().and_then(|_| with_port(&url));
        return found("azure-devops", repository, positive(window[3])?, authority);
    }
    // A project path of two or more segments before the route.
    let nested = |route: &[&str]| {
        let width = route.len() + 1;
        let windows = segments.windows(width).enumerate().rev();
        windows
            .filter(|(at, window)| {
                *at >= 2 && window[..width - 1] == *route && filled(&segments[..*at])
            })
            .find_map(|(at, window)| {
                let number = positive(window[width - 1])?;
                Some((canonical_path(&segments[..at].join("/")), number))
            })
    };
    if !url.path().starts_with("/groups/")
        && let Some((repository, number)) = nested(&["-", "merge_requests"])
    {
        return found("gitlab", repository, number, None);
    }
    if let Some((repository, number)) = two(&segments, &["pull"]) {
        return found("github", canonical_path(&repository), number, None);
    }
    if let Some((repository, number)) = nested(&["pulls"]) {
        return found("forgejo", repository, number, with_port(&url));
    }
    if is_bitbucket(&host)
        && let Some((repository, number)) = two(&segments, &["pull-requests"])
    {
        return found("bitbucket", canonical_path(&repository), number, None);
    }
    None
}

pub(super) fn is_bitbucket(host: &str) -> bool {
    host == "bitbucket.org"
        || host.ends_with(".bitbucket.org")
        || host.split('.').any(|label| label == "bitbucket")
}

/// `/owner/name/<route>/<number>`, with anything after it.
fn two(segments: &[&str], routes: &[&str]) -> Option<(String, u64)> {
    match segments {
        [owner, name, route, number, ..]
            if !owner.is_empty() && !name.is_empty() && routes.contains(route) =>
        {
            Some((format!("{owner}/{name}"), positive(number)?))
        }
        _ => None,
    }
}

pub(crate) fn positive(digits: &str) -> Option<u64> {
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let number = digits.parse().ok()?;
    (1..=MAX_SAFE_INTEGER).contains(&number).then_some(number)
}

/// The one spelling of a key; `url` matters where a server's port is part of its name.
#[must_use]
pub fn key(host: &str, repository: &str, number: u64, url: Option<&str>) -> Key {
    let authority = url
        .and_then(parse)
        .filter(|found| {
            found.number == number && found.repository == canonical_path(repository.trim())
        })
        .and_then(|found| found.authority);
    let host = authority.as_deref().unwrap_or(host);
    let written = format!(
        "{}/{}",
        host.trim().to_lowercase(),
        repository.trim().to_lowercase()
    );
    let written = match written.split_once('/') {
        Some((host, path)) => format!("{host}/{}", canonical_path(path)),
        None => written,
    };
    let written = forge_key(&written).unwrap_or(written);
    let (host, repository) = written.split_once('/').unwrap_or(("", &written));
    Key {
        host: host.to_owned(),
        repository: repository.to_owned(),
        number,
    }
}

/// The key a forge gives a repository it knows by more than one spelling.
pub(crate) fn forge_key(key: &str) -> Option<String> {
    let segments: Vec<&str> = key.split('/').collect();
    let filled = segments.iter().all(|segment| !segment.is_empty());
    let (host, path) = key.split_once('/')?;
    if host == "altssh.gitlab.com" && !path.is_empty() {
        return Some(format!("gitlab.com/{path}"));
    }
    if host.eq_ignore_ascii_case(TANSTACK) {
        let repository = without_private(without_owner_mark(path));
        return Some(format!("{TANSTACK}/{repository}"));
    }
    let cloud_ssh = matches!(host, "ssh.bitbucket.org" | "altssh.bitbucket.org");
    if cloud_ssh && segments.len() == 3 && filled {
        return Some(format!("bitbucket.org/{path}"));
    }
    azure_key(key)
}

/// Azure DevOps has SSH, `visualstudio.com` and shorthand spellings.
pub(super) fn azure_key(key: &str) -> Option<String> {
    let mut key = key.to_owned();
    if let [
        "ssh.dev.azure.com" | "vs-ssh.visualstudio.com",
        "v3",
        organization,
        project,
        repository,
    ] = key.split('/').collect::<Vec<_>>()[..]
        && !organization.is_empty()
        && !project.is_empty()
        && !repository.is_empty()
    {
        key = format!("dev.azure.com/{organization}/{project}/_git/{repository}");
    }
    let segments: Vec<&str> = key.split('/').collect();
    if let Some(organization) = segments[0].strip_suffix(".visualstudio.com")
        && !organization.is_empty()
        && !organization.contains('.')
    {
        let project_path = |rest: &[&str]| match rest {
            ["_git", name] if !name.is_empty() => Some(rest.join("/")),
            [project, "_git", name] if !project.is_empty() && !name.is_empty() => {
                Some(rest.join("/"))
            }
            _ => None,
        };
        let rest = &segments[1..];
        let found = match rest {
            ["defaultcollection", after @ ..] => project_path(after).or_else(|| project_path(rest)),
            _ => project_path(rest),
        };
        if let Some(path) = found {
            key = format!("dev.azure.com/{organization}/{path}");
        }
    }
    // Shorthand addresses omit a project named like its repository.
    let segments: Vec<&str> = key.split('/').collect();
    if let ["dev.azure.com", organization, "_git", name]
    | [
        "dev.azure.com",
        organization,
        "defaultcollection",
        "_git",
        name,
    ] = segments[..]
        && !organization.is_empty()
        && !name.is_empty()
    {
        key = format!("dev.azure.com/{organization}/{name}/_git/{name}");
    }
    key.starts_with("dev.azure.com/").then_some(key)
}

pub(super) fn without_owner_mark(repository: &str) -> &str {
    repository
        .strip_prefix('@')
        .or_else(|| repository.strip_prefix("%40"))
        .unwrap_or(repository)
}

/// A private pull request's branch lives in `<owner>/<name>.private`; the pull request belongs to
/// `<owner>/<name>`.
pub(super) fn without_private(repository: &str) -> &str {
    let cut = repository.len().saturating_sub(".private".len());
    match repository.get(cut..) {
        Some(end) if end.eq_ignore_ascii_case(".private") => &repository[..cut],
        _ => repository,
    }
}

/// `canonicalRepositoryPath`.
#[must_use]
pub fn canonical_path(path: &str) -> String {
    let segments: Vec<String> = path.split('/').map(canonical_segment).collect();
    segments.join("/")
}

fn canonical_segment(segment: &str) -> String {
    match decode(segment) {
        Some(decoded) => encode(&decoded.to_lowercase()).to_ascii_lowercase(),
        // A segment that does not decode is only lowercased.
        None => segment.to_lowercase(),
    }
}

/// `decodeURIComponent`, or `None` where it throws.
fn decode(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&first, after)) = rest.split_first() {
        if first == b'%' {
            let hex = std::str::from_utf8(after.get(..2)?).ok()?;
            if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return None;
            }
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
            rest = &after[2..];
        } else {
            bytes.push(first);
            rest = after;
        }
    }
    String::from_utf8(bytes).ok()
}

/// `encodeURIComponent`.
fn encode(text: &str) -> String {
    use fmt::Write as _;
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}
