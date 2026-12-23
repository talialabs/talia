//! What a git remote's URL says (`shared/git.ts`, `shared/sourceControl.ts`,
//! `source-control-core/shared/definition.ts`).

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::Regex;
use url::Url;

fn pattern(source: &str) -> Option<Regex> {
    Regex::new(source).ok()
}

/// A pattern of this file; `None` only if it were wrong, which the tests rule
/// out.
type Pattern = LazyLock<Option<Regex>>;

static HELPER: Pattern = LazyLock::new(|| pattern(r"(?i)^\s*([a-z][a-z0-9+.-]*)::([\s\S]*)$"));
static URL_SCHEME: Pattern = LazyLock::new(|| pattern(r"(?i)^(?:ssh|https?|git)://"));
static WINDOWS_DRIVE: Pattern = LazyLock::new(|| pattern(r"(?i)^[a-z]:"));
static SCP_REPOSITORY: Pattern = LazyLock::new(|| {
    pattern(
        r"(?i)^(?:[^-@/\\:\s][^/\\:\s]*@)?(\[[0-9a-f:.]+\]|[^@:/\\\s\[\]]+):/?((?:[^/\s]| )+(?:/+(?:[^/\s]| )+)+)$",
    )
});
static ANY_URL: Pattern =
    LazyLock::new(|| pattern(r"^([a-z][a-z0-9+.-]*)://(?:([^/?#]*)@)?([^?#]*)"));
static REPOSITORY_PATH: Pattern = LazyLock::new(|| {
    pattern(
        r"(?i)^(?:[^@/:\s]+@[^:/\s]+:/?|[^@:/\\\s]{2,}:/?|(?:ssh|https?|git)://[^/\s]+/)((?:[^/\s]+(?: +[^/\s]+)*/)+[^/\s]+?(?: +[^/\s]+?)*)(?:\.git)?/?$",
    )
});
/// `[^@:/\\\s]{2,}:(?!:)` of the above, which `regex` cannot say.
static DOUBLE_COLON: Pattern = LazyLock::new(|| pattern(r"^[^@:/\\\s]{2,}::"));
static SCP_SSH: Pattern = LazyLock::new(|| pattern(r"^[^-@/\\:\s][^/\\:\s]*@[^@:/]+:"));
static USERLESS_SCP_SSH: Pattern = LazyLock::new(|| {
    pattern(r"^([^@:/\\\s-][^@:/\\\s]+):/?((?:[^/\s]| )+(?:/+(?:[^/\s]| )+)*/*)$")
});
static GITHUB_SSH_ALIAS: Pattern = LazyLock::new(|| pattern(r"^github\.com-[a-z0-9_-]+$"));

fn found<'t>(regex: &Pattern, text: &'t str) -> Option<regex::Captures<'t>> {
    regex.as_ref()?.captures(text)
}

fn matches(regex: &Pattern, text: &str) -> bool {
    regex.as_ref().is_some_and(|regex| regex.is_match(text))
}

fn trim(text: &str) -> &str {
    talia_prims::js::trim(text)
}

fn strip_git_suffix(path: &str) -> &str {
    let at = path.len().checked_sub(4);
    match at.and_then(|at| path.split_at_checked(at)) {
        Some((before, suffix)) if suffix.eq_ignore_ascii_case(".git") => before,
        _ => path,
    }
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let hex = text.get(at + 1..at + 3)?;
            if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            out.push(u8::from_str_radix(hex, 16).ok()?);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// `encodeURIComponent`.
pub(crate) fn encode_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// One spelling of a path segment, however it was escaped.
fn canonical_segment(segment: &str) -> String {
    match percent_decode(segment) {
        Some(decoded) => encode_component(&decoded.to_lowercase()).to_lowercase(),
        None => segment.to_lowercase(),
    }
}

pub(crate) fn canonical_path(path: &str) -> String {
    let segments: Vec<String> = path.split('/').map(canonical_segment).collect();
    segments.join("/")
}

/// A non-ASCII host in punycode.
fn ascii_host(host: &str) -> String {
    let punycode = percent_decode(host)
        .filter(|decoded| !decoded.is_ascii())
        .and_then(|decoded| Url::parse(&format!("https://{decoded}")).ok())
        .and_then(|url| url.host_str().map(str::to_owned));
    punycode.unwrap_or_else(|| host.to_owned())
}

/// The host and repository path a remote names, lower case and without a port
/// (`parseGitRemoteRepository`).
fn parse_repository(value: &str) -> Option<(String, String)> {
    if matches(&HELPER, value) {
        return None;
    }
    let normalized = trim(value).trim_end_matches('/').to_lowercase();
    if matches(&URL_SCHEME, &normalized) {
        let url = Url::parse(&trim(value).to_lowercase()).ok()?;
        let path = canonical_path(url.path().trim_end_matches('/'));
        let segments: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
        if let Some(host) = url.host_str().filter(|host| !host.is_empty())
            && segments.len() > 1
        {
            let joined = segments.join("/");
            let path = strip_git_suffix(&joined).trim_end_matches('/').to_owned();
            return Some((ascii_host(host), path));
        }
    }
    // A userless one-letter prefix is a Windows drive, not an SCP host.
    if matches(&WINDOWS_DRIVE, &normalized) {
        return None;
    }
    let scp = found(&SCP_REPOSITORY, &normalized)?;
    let (host, path) = (scp.get(1)?.as_str(), scp.get(2)?.as_str());
    let mut collapsed = String::with_capacity(path.len());
    for c in path.chars() {
        if c != '/' || !collapsed.ends_with('/') {
            collapsed.push(c);
        }
    }
    let canonical = canonical_path(&collapsed);
    let path = strip_git_suffix(&canonical)
        .trim_end_matches('/')
        .to_owned();
    if !host.starts_with('[') {
        return Some((ascii_host(host), path));
    }
    let url = Url::parse(&format!("ssh://{host}")).ok()?;
    Some((url.host_str()?.to_owned(), path))
}

fn lower_case_remote(value: &str) -> String {
    strip_git_suffix(trim(value).trim_end_matches('/')).to_lowercase()
}

/// `host/path` for a remote that names a host, otherwise the remote itself,
/// lower case (`normalizeGitRemoteUrl`).
pub(crate) fn normalize_url(value: &str) -> String {
    if let Some(helper) = found(&HELPER, value)
        && let (Some(name), Some(address)) = (helper.get(1), helper.get(2))
    {
        let name = name.as_str().to_lowercase();
        return format!("{name}::{}", normalize_url(address.as_str()));
    }
    if let Some((host, path)) = parse_repository(value) {
        return format!("{host}/{path}");
    }
    let remote = lower_case_remote(value);
    let Some(url) = found(&ANY_URL, &remote) else {
        return remote;
    };
    let group = |at| url.get(at).map_or("", |group| group.as_str());
    let (scheme, userinfo, rest) = (group(1), group(2), group(3));
    let user = userinfo.split(':').next().unwrap_or_default();
    let login = match scheme == "ssh" && !user.is_empty() {
        true => format!("{user}@"),
        false => String::new(),
    };
    lower_case_remote(&format!("{scheme}://{login}{rest}"))
}

/// The repository's path as written (`repositoryPathFromRemoteUrl`).
pub(crate) fn path_from_url(url: &str) -> Option<String> {
    let remote = trim(url);
    let trimmed = match matches(&URL_SCHEME, remote) {
        true => remote.split(['?', '#']).next().unwrap_or_default(),
        false => remote,
    };
    if trimmed.is_empty() || matches(&DOUBLE_COLON, trimmed) {
        return None;
    }
    let path = found(&REPOSITORY_PATH, trimmed)?.get(1)?.as_str();
    let path = trim(path);
    (!path.is_empty()).then(|| path.to_owned())
}

/// `user@host:path` or `host:path`, as `userlessScpRemoteHost` reads it.
fn userless_scp_host(remote: &str) -> Option<&str> {
    let groups = found(&USERLESS_SCP_SSH, trim(remote))?;
    // `::` names a remote helper.
    if groups.get(2)?.as_str().starts_with(':') {
        return None;
    }
    Some(groups.get(1)?.as_str())
}

pub(crate) fn is_ssh(remote: &str) -> bool {
    let trimmed = trim(remote);
    matches(&SCP_SSH, trimmed)
        || trimmed.to_lowercase().starts_with("ssh://")
        || userless_scp_host(trimmed).is_some()
}

fn scp_host(remote: &str) -> Option<&str> {
    let (user_host, path) = remote.split_once(':')?;
    if remote.contains("://") || user_host.contains('/') || remote.contains('[') {
        return None;
    }
    if user_host.starts_with('-') || path.starts_with('-') {
        return None;
    }
    let host = match user_host.rfind('@') {
        Some(at) if at > 0 => &user_host[at + 1..],
        _ => "",
    };
    (!trim(host).is_empty()).then_some(host)
}

/// The host of a remote, with the port of an HTTP one (`parseGitRemoteHost`).
pub(crate) fn remote_host(remote: &str) -> Option<String> {
    let trimmed = trim(remote);
    let host = match scp_host(trimmed).or_else(|| userless_scp_host(trimmed)) {
        Some(host) => host.to_lowercase(),
        None => {
            let url = Url::parse(trimmed).ok()?;
            let host = url.host_str()?.to_lowercase();
            match url.port().filter(|_| url.scheme() != "ssh") {
                Some(port) => format!("{host}:{port}"),
                None => host,
            }
        }
    };
    (!host.is_empty()).then_some(host)
}

/// What an SSH host stands for: `Some(None)` for a name that is no forge's,
/// `None` for a real DNS name.
fn api_host_for_alias(host: &str) -> Option<Option<Cow<'static, str>>> {
    let dot_com = || Some(Cow::Borrowed("github.com"));
    if !host.contains('.') {
        return Some(host.contains("github").then(dot_com).flatten());
    }
    matches(&GITHUB_SSH_ALIAS, host).then(dot_com)
}

/// The host whose API serves a remote, if it is GitHub's
/// (`gitHubApiHostForRemote`).
pub(crate) fn api_host_for_remote(remote: &str) -> Option<String> {
    let parsed = Url::parse(&format!("https://{}", remote_host(remote)?)).ok()?;
    let mut host = parsed.host_str()?.to_lowercase();
    if let Some(port) = parsed.port() {
        host = format!("{host}:{port}");
    }
    if is_ssh(remote)
        && let Some(aliased) = api_host_for_alias(&host)
    {
        return aliased.map(Cow::into_owned);
    }
    is_github_name(&parsed.host_str()?.to_lowercase()).then_some(host)
}

/// Whether GitHub's definition claims a remote on this host name.
pub(crate) fn is_github_name(hostname: &str) -> bool {
    hostname == "github.com"
        || hostname.ends_with(".ghe.com")
        || hostname.split('.').any(|label| label == "github")
}

/// The API host for a host named without a remote (`apiHostForHint`).
pub(crate) fn api_host_for_hint<'a>(host: &str, remotes: impl Iterator<Item = &'a str>) -> String {
    let normalized = host.to_lowercase();
    if matches(&GITHUB_SSH_ALIAS, &normalized) {
        let matching: Vec<&str> = remotes
            .filter(|url| normalize_url(url).split('/').next() == Some(normalized.as_str()))
            .collect();
        // Without an SSH remote to prove it, a dotted host must not get the
        // credentials of github.com.
        if matching.is_empty() || matching.iter().any(|url| !is_ssh(url)) {
            return normalized;
        }
    }
    match api_host_for_alias(&normalized).flatten() {
        Some(aliased) => aliased.into_owned(),
        None => normalized,
    }
}

/// `apiHostForSshAlias` for a remote's normalized host, falling back to it.
pub(crate) fn unaliased(host: &str) -> String {
    match api_host_for_alias(host).flatten() {
        Some(aliased) => aliased.into_owned(),
        None => host.to_owned(),
    }
}
