//! What a git remote's URL says, and which remote names the repository:
//! `packages/shared/src/git.ts`, `cloneUrl.ts`, the forges' key rules in
//! `source-control-*` and the pickers of `RepositoryIdentityResolver.ts`.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::Regex;
use talia_prims::collate::locale_compare;
use talia_prims::js;
use url::Url;

/// Remote names and their URLs.
pub(super) type Remotes = BTreeMap<String, String>;

fn pattern(source: &str) -> Regex {
    #[allow(clippy::unwrap_used, reason = "the patterns are constants")]
    Regex::new(source).unwrap()
}

/// Git's `<helper>::<address>` form, which names a transport helper.
static HELPER: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)^\s*([a-z][a-z0-9+.-]*)::((?s:.)*)$"));
static WITH_SCHEME: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)^(?:ssh|https?|git)://"));
static SCP: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)^(?:[^-@/\\:\s][^/\\:\s]*@)?(\[[0-9a-f:.]+\]|[^@:/\\\s\[\]]+):/?((?:[^/\s]| )+(?:/+(?:[^/\s]| )+)+)$",
    )
});
static DRIVE: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)^[a-z]:"));
static SLASHES: LazyLock<Regex> = LazyLock::new(|| pattern("/+"));
static GIT_SUFFIX: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)\.git$"));
static UNPARSED: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^([a-z][a-z0-9+.-]*)://(?:([^/?#]*)@)?([^?#]*)"));

fn strip_git_suffix(path: &str) -> String {
    GIT_SUFFIX.replace(path, "").into_owned()
}

fn canonical_segment(segment: &str) -> String {
    // Lowercase before encoding: lowercasing the escape `%C3%84` never
    // reaches the `Ä` it names.
    js::decode_uri_component(segment)
        .and_then(|decoded| js::encode_uri_component(&js::to_lower_case(&decoded)))
        .map_or_else(
            |_| js::to_lower_case(segment),
            |encoded| js::to_lower_case(&encoded),
        )
}

/// A repository path in one lower-case spelling.
pub(super) fn canonical_path(path: &str) -> String {
    path.split('/')
        .map(canonical_segment)
        .collect::<Vec<_>>()
        .join("/")
}

fn trimmed_lower(value: &str) -> String {
    js::to_lower_case(js::trim(value).trim_end_matches('/'))
}

/// A non-ASCII host in punycode.
fn ascii_host(host: &str) -> String {
    let Ok(decoded) = js::decode_uri_component(host) else {
        return host.to_owned();
    };
    if decoded.is_ascii() {
        return host.to_owned();
    }
    Url::parse(&format!("https://{decoded}"))
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .unwrap_or_else(|| host.to_owned())
}

/// The host and repository path a remote names, lower case and without a
/// port; `None` for one that names no host.
fn repository(value: &str, keep_git_suffix: bool) -> Option<(String, String)> {
    if HELPER.is_match(value) {
        return None;
    }
    let suffixed = |path: String| match keep_git_suffix {
        true => path,
        false => strip_git_suffix(&path),
    };
    let normalized = trimmed_lower(value);
    if WITH_SCHEME.is_match(&normalized) {
        let url = Url::parse(&js::to_lower_case(js::trim(value))).ok()?;
        let path = canonical_path(url.path().trim_end_matches('/'));
        let segments: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
        if let Some(host) = url.host_str().filter(|_| segments.len() > 1) {
            let path = suffixed(segments.join("/"));
            return Some((ascii_host(host), path.trim_end_matches('/').to_owned()));
        }
    }
    // A userless one-letter prefix is a Windows drive, not an SCP host.
    if DRIVE.is_match(&normalized) {
        return None;
    }
    let found = SCP.captures(&normalized)?;
    let host = found.get(1)?.as_str();
    let path = canonical_path(&SLASHES.replace_all(found.get(2)?.as_str(), "/"));
    let path = suffixed(path).trim_end_matches('/').to_owned();
    if !host.starts_with('[') {
        return Some((ascii_host(host), path));
    }
    // An IPv6 host is spelled as a URL spells it.
    let url = Url::parse(&format!("ssh://{host}")).ok()?;
    Some((url.host_str()?.to_owned(), path))
}

/// `host/path` for a remote that names a host, else the remote itself, lower
/// case and without what it logs in with.
pub(super) fn normalized(value: &str) -> String {
    if let Some(helper) = HELPER.captures(value) {
        let name = helper[1].to_ascii_lowercase();
        return format!("{name}::{}", normalized(&helper[2]));
    }
    if let Some((host, path)) = repository(value, false) {
        return format!("{host}/{path}");
    }
    let remote = strip_git_suffix(&trimmed_lower(value));
    let Some(url) = UNPARSED.captures(&remote) else {
        return remote;
    };
    let scheme = url.get(1).map_or("", |part| part.as_str());
    let login = url.get(2).map_or("", |part| part.as_str());
    let rest = url.get(3).map_or("", |part| part.as_str());
    let user = login.split(':').next().unwrap_or_default();
    let user = match scheme == "ssh" && !user.is_empty() {
        true => format!("{user}@"),
        false => String::new(),
    };
    strip_git_suffix(&trimmed_lower(&format!("{scheme}://{user}{rest}")))
}

static HELPER_PREFIX: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)^([a-z][a-z0-9+.-]*::)((?s:.)*)$"));
static AUTHORITY: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)^([a-z][a-z0-9+.-]*://)([^/]*)((?s:.)*)$"));
static QUERY: LazyLock<Regex> = LazyLock::new(|| pattern(r"\?[^#]*"));

/// `withoutRemoteUrlCredentials`.
pub(super) fn without_credentials(url: &str) -> String {
    let trimmed = js::trim_start(url);
    if let Some(helper) = HELPER_PREFIX.captures(trimmed) {
        return format!("{}{}", &helper[1], without_credentials(&helper[2]));
    }
    let Some(parts) = AUTHORITY.captures(trimmed) else {
        return trimmed.to_owned();
    };
    let (scheme, authority) = (&parts[1], &parts[2]);
    let at = authority.rfind('@');
    let address = format!("{}{}", &authority[at.map_or(0, |at| at + 1)..], &parts[3]);
    // Git reaches these schemes over SSH, comparing them exactly.
    if !["ssh://", "git+ssh://", "ssh+git://"].contains(&scheme) {
        return format!("{scheme}{}", QUERY.replace(&address, ""));
    }
    let login = at.map_or("", |at| &authority[..at]);
    match login.split(':').next().unwrap_or_default() {
        "" => format!("{scheme}{address}"),
        user => format!("{scheme}{user}@{address}"),
    }
}

static USERLESS_SCP: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^([^@:/\\\s-][^@:/\\\s]+):/?(?:[^/\s]| )+(?:/+(?:[^/\s]| )+)*/*$"));
static SCP_SSH: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[^-@/\\:\s][^/\\:\s]*@[^@:/]+:"));

/// The host of `host:path`, with no user.
fn userless_scp_host(remote: &str) -> Option<&str> {
    let remote = js::trim(remote);
    let found = USERLESS_SCP.captures(remote)?.get(1)?;
    // `::` names a remote helper.
    let helper = remote[found.end()..].starts_with("::");
    (!helper).then_some(found.as_str())
}

pub(super) fn is_ssh(remote: &str) -> bool {
    let trimmed = js::trim(remote);
    SCP_SSH.is_match(trimmed)
        || js::to_lower_case(trimmed).starts_with("ssh://")
        || userless_scp_host(trimmed).is_some()
}

fn bracketed_host(text: &str) -> bool {
    let start = text.find("@[").map_or(0, |at| at + 1);
    text[start..].starts_with('[') && text[start + 1..].contains(']')
}

fn scp_host(remote: &str) -> Option<&str> {
    let colon = remote.find(':')?;
    if remote.contains("://") || remote.find('/').is_some_and(|slash| slash < colon) {
        return None;
    }
    let login = &remote[..colon];
    if bracketed_host(remote) || bracketed_host(login) {
        return None;
    }
    if login.starts_with('-') || remote[colon + 1..].starts_with('-') {
        return None;
    }
    let host = match login.rfind('@') {
        Some(at) if at > 0 => &login[at + 1..],
        _ => "",
    };
    (!js::trim(host).is_empty()).then_some(host)
}

/// The host of a remote, with the port of an HTTP one (`parseGitRemoteHost`).
pub(super) fn host(remote: &str) -> Option<String> {
    let trimmed = js::trim(remote);
    let host = match scp_host(trimmed).or_else(|| userless_scp_host(trimmed)) {
        Some(host) => js::to_lower_case(host),
        None => {
            let url = Url::parse(trimmed).ok()?;
            let host = js::to_lower_case(url.host_str()?);
            match url.port().filter(|_| url.scheme() != "ssh") {
                Some(port) => format!("{host}:{port}"),
                None => host,
            }
        }
    };
    (!host.is_empty()).then_some(host)
}

/// The hosts a forge is publicly served at.
const PUBLIC_HOSTS: [&str; 7] = [
    "github.com",
    "origin.cursor.com",
    "gitlab.com",
    "git.cafe",
    "source.tanstack.com",
    "codeberg.org",
    "bitbucket.org",
];

pub(super) fn is_public_host(host: &str) -> bool {
    PUBLIC_HOSTS.contains(&js::to_lower_case(host).as_str())
}

static ALT_GITLAB: LazyLock<Regex> = LazyLock::new(|| pattern(r"^altssh\.gitlab\.com/(.+)$"));
static TANSTACK: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^source\.tanstack\.com/(?:@|%40)([^/@%]+/[^/]+)$"));
static BITBUCKET_SSH: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^(?:alt)?ssh\.bitbucket\.org/([^/]+/[^/]+)$"));
static AZURE_SSH: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"^(ssh\.dev\.azure\.com|vs-ssh\.visualstudio\.com)/v3/([^/]+)/([^/]+)/([^/]+)$")
});

fn drop_git(path: &str) -> &str {
    path.strip_suffix(".git").unwrap_or(path)
}

/// A forge's own spelling of the key `host/path`, the path as written.
fn forge_key(written: &str) -> Option<String> {
    if let Some(found) = ALT_GITLAB.captures(written) {
        return Some(format!("gitlab.com/{}", drop_git(&found[1])));
    }
    if let Some(found) = TANSTACK.captures(written) {
        return Some(format!("source.tanstack.com/{}", drop_git(&found[1])));
    }
    if let Some(found) = BITBUCKET_SSH.captures(written) {
        return Some(format!("bitbucket.org/{}", drop_git(&found[1])));
    }
    if let Some(found) = AZURE_SSH.captures(written) {
        let (organization, project, repository) = (&found[2], &found[3], &found[4]);
        return Some(match &found[1] {
            "ssh.dev.azure.com" => {
                format!("dev.azure.com/{organization}/{project}/_git/{repository}")
            }
            _ => format!("{organization}.visualstudio.com/{project}/_git/{repository}"),
        });
    }
    // Azure takes a name as written, so its keys keep the `.git` others drop.
    let host = written.split('/').next().unwrap_or_default();
    let azure = host == "dev.azure.com"
        || host.ends_with(".dev.azure.com")
        || host.ends_with(".visualstudio.com");
    azure.then(|| written.to_owned())
}

/// The key that names a repository, `repositoryKeyFromRemote`.
pub(crate) fn key(url: &str) -> String {
    repository(url, true)
        .and_then(|(host, path)| forge_key(&format!("{host}/{path}")))
        .unwrap_or_else(|| normalized(url))
}

static QUERY_OR_FRAGMENT: LazyLock<Regex> = LazyLock::new(|| pattern("[?#]"));
static DISPLAY_PATH: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)^(?:[^@/:\s]+@[^:/\s]+:/?|[^@:/\\\s]{2,}:/?|(?:ssh|https?|git)://[^/\s]+/)((?:[^/\s]+(?: +[^/\s]+)*/)+[^/\s]+?(?: +[^/\s]+?)*)(?:\.git)?/?$",
    )
});
static HELPER_LIKE: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[^@:/\\\s]{2,}::"));

/// The path of a remote as written (`repositoryPathFromRemoteUrl`).
pub(crate) fn written_path(url: &str) -> Option<String> {
    let remote = js::trim(url);
    let trimmed = match WITH_SCHEME.is_match(remote) {
        true => QUERY_OR_FRAGMENT.split(remote).next().unwrap_or_default(),
        false => remote,
    };
    if HELPER_LIKE.is_match(trimmed) {
        return None;
    }
    let found = DISPLAY_PATH.captures(trimmed)?;
    let path = js::trim(found.get(1)?.as_str());
    (!path.is_empty()).then(|| path.to_owned())
}

/// The repository's path as people read it: as the remote writes it where
/// that names the same repository as the key.
pub(super) fn display_path(key: &str, url: &str) -> String {
    let of_key = key.split_once('/').map_or("", |(_, path)| path);
    let Some(written) = written_path(url) else {
        return of_key.to_owned();
    };
    // A host that names repositories literally keeps the `.git` the display
    // path drops.
    let wanted = canonical_path(of_key);
    let suffixed = format!("{written}.git");
    [written, suffixed]
        .into_iter()
        .find(|path| canonical_path(path) == wanted)
        .unwrap_or_else(|| of_key.to_owned())
}

static SCHEME: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)^[a-z][a-z0-9+.-]*://"));
static DRIVE_PATH: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)^[a-z]:[\\/]"));

/// A path on this machine would give unrelated repositories one identity.
fn is_local(url: &str) -> bool {
    if js::to_lower_case(url).starts_with("file:") {
        return true;
    }
    if SCHEME.is_match(url) {
        return false;
    }
    if DRIVE_PATH.is_match(url) {
        return true;
    }
    // Git reads `host:path` only when the colon precedes any slash.
    match (url.find(':'), url.find(['\\', '/'])) {
        (None, _) => true,
        (Some(colon), Some(slash)) => slash < colon,
        (Some(_), None) => false,
    }
}

/// Whether a forge is known for the URL's host.
fn is_recognized(url: &str) -> bool {
    talia_vcs::recognize_remote(url)
        .is_some_and(|info| serde_json::to_value(info.kind).is_ok_and(|kind| kind != "unknown"))
}

/// `github:owner/repo` reads as scp with a dotless host.
fn is_shorthand(url: &str) -> bool {
    !SCHEME.is_match(url)
        && host(url).is_some_and(|host| {
            let name = host
                .rsplit_once(':')
                .map_or(host.as_str(), |(name, _)| name);
            !name.contains('.')
        })
}

static URL_LINE: LazyLock<Regex> = LazyLock::new(|| pattern(r"^remote\.([^ ]+)\.url(?: (.*))?$"));

/// The URLs `git config --get-regexp` lists. Git fetches from the first of
/// several; from 2.46 an empty value clears the ones before it.
pub(super) fn configured_urls(config: &str, empty_clears: bool) -> Remotes {
    let mut urls = Remotes::new();
    for line in config.split('\n') {
        let Some(found) = URL_LINE.captures(line) else {
            continue;
        };
        let name = &found[1];
        match found.get(2).map(|url| url.as_str()) {
            Some(url) if !url.is_empty() => {
                urls.entry(name.to_owned())
                    .or_insert_with(|| url.to_owned());
            }
            _ => {
                if empty_clears {
                    urls.remove(name);
                }
            }
        }
    }
    urls
}

static REMOTE_LINE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^([^\t]+)\t(.+) \((fetch|push)\)(?:\s+\[[^\]]+\])?$"));

/// Where each remote of `git remote -v` fetches from. A recognized configured
/// URL wins over what `insteadOf` rewrote it to.
pub(super) fn fetch_urls(listed: &str, configured: &Remotes) -> Remotes {
    let mut remotes = Remotes::new();
    for line in listed.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let Some(found) = REMOTE_LINE.captures(line) else {
            continue;
        };
        let (name, fetched) = (&found[1], &found[2]);
        let url = configured
            .get(name)
            .filter(|url| is_recognized(url) && !(is_shorthand(url) && is_recognized(fetched)))
            .map_or(fetched, String::as_str);
        if &found[3] != "fetch" || is_local(url) {
            continue;
        }
        remotes.insert(name.to_owned(), without_credentials(url));
    }
    remotes
}

static MARK: LazyLock<Regex> = LazyLock::new(|| pattern(r"^remote\.(.+)\.gh-resolved\s+(\S+)$"));

/// The remote `gh repo set-default` marked.
fn marked<'a>(remotes: &'a Remotes, config: &str) -> Option<(&'a str, &'a str)> {
    let mut marks = config.split('\n').filter_map(|line| {
        let found = MARK.captures(js::trim(line))?;
        let (name, url) = remotes.get_key_value(&found[1])?;
        Some((name.as_str(), url.as_str(), found[2].to_owned()))
    });
    // With several marks gh's choice is not known.
    let (name, url, value) = marks.next()?;
    if marks.next().is_some() {
        return None;
    }
    if value == "base" {
        return Some((name, url));
    }
    let wanted_host = host(url);
    let wanted = js::to_lower_case(&value);
    remotes
        .iter()
        .find(|(_, url)| {
            host(url) == wanted_host
                && normalized(url).split_once('/').map_or("", |(_, path)| path) == wanted
        })
        .map(|(name, url)| (name.as_str(), url.as_str()))
}

/// The remote that names the repository: the marked one, `upstream`,
/// `origin`, or the first by name.
pub(super) fn primary<'a>(remotes: &'a Remotes, config: &str) -> Option<(&'a str, &'a str)> {
    if let Some(found) = marked(remotes, config) {
        return Some(found);
    }
    ["upstream", "origin"]
        .iter()
        .find_map(|name| remotes.get_key_value(*name))
        .or_else(|| {
            remotes
                .iter()
                .min_by(|(left, _), (right, _)| locale_compare(left, right))
        })
        .map(|(name, url)| (name.as_str(), url.as_str()))
}
