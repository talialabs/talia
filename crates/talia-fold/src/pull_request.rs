//! `thread.pull-request-link-updated`
//! (`packages/source-control-core/src/shared/threadPullRequests.ts`), with as
//! much of each forge's URL reading as telling whether two links name one pull
//! request needs.

use talia_contracts::strings::js_trim;
use talia_contracts::{
    ThreadLinkedPullRequest, ThreadPullRequestLinkSource, TrimmedNonEmptyString,
};
use talia_json::utf16;
use talia_model::{PullRequestLink, Thread, Timestamp};
use url::Url;

const GITCAFE_HOSTS: [&str; 2] = ["git.cafe", "staging.git.cafe"];
const TANSTACK_HOST: &str = "source.tanstack.com";
const CURSOR_ORIGIN_HOST: &str = "origin.cursor.com";
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// The link replaces the first one that names its pull request, and later ones
/// that name it go (`applyThreadPullRequestLinkUpdate`). A thread that does not
/// link it stays without.
pub(crate) fn apply_link(thread: &mut Thread, updated: &PullRequestLink) {
    let links = pull_request_links(thread);
    let target = key_of(updated);
    let mut replaced = false;
    let links = links
        .into_iter()
        .filter_map(|link| {
            if key_of(&link) != target {
                Some(link)
            } else if std::mem::replace(&mut replaced, true) {
                None
            } else {
                Some(updated.clone())
            }
        })
        .collect();
    thread.pull_requests = Some(Some(links));
}

/// The pull request a link names (`ThreadPullRequestKey`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullRequestKey {
    pub host: String,
    pub repository: String,
    pub number: u64,
}

/// The links of a thread (`threadPullRequestsOf`): a thread written before there
/// were several has its one link in `linkedPullRequest`.
pub fn pull_request_links(thread: &Thread) -> Vec<PullRequestLink> {
    match &thread.pull_requests {
        Some(Some(links)) => links.clone(),
        _ => legacy_links(thread),
    }
}

/// `normalizeThreadPullRequestKey`: the one spelling keys are compared in. `url`
/// matters where a server's port is part of its name.
pub fn pull_request_key(
    host: &str,
    repository: &str,
    number: u64,
    url: Option<&str>,
) -> PullRequestKey {
    let authority = url
        .and_then(parse)
        .filter(|parsed| {
            parsed.number == number && parsed.repository == canonical_path(js_trim(repository))
        })
        .and_then(|parsed| parsed.authority);
    let (host, repository) = normalized(authority.as_deref().unwrap_or(host), repository);
    PullRequestKey {
        host,
        repository,
        number,
    }
}

/// `legacyThreadPullRequestKey`: the key of a link stored the old way, which
/// names the repository but not the host.
pub fn legacy_pull_request_key(repository: &str, number: u64, url: &str) -> PullRequestKey {
    let parsed = parse(url).filter(|parsed| parsed.number == number);
    let hostname = Url::parse(url)
        .ok()
        .map(|url| url.host_str().unwrap_or_default().to_lowercase());
    // A host whose pages live on another hostname names the repository's.
    let parsed = parsed.filter(|parsed| {
        parsed.authority.is_some()
            || Some(&parsed.host) != hostname.as_ref()
            || forge_key(&canonical_key_path(&format!(
                "{}/{}",
                parsed.host, parsed.repository
            )))
            .is_some()
    });
    let (host, repository) = match parsed {
        Some(parsed) => normalized(
            parsed.authority.as_deref().unwrap_or(&parsed.host),
            &parsed.repository,
        ),
        None => {
            let host = hostname.unwrap_or_else(|| "unknown".to_owned());
            let host = js_trim(&host).to_lowercase();
            (
                if host.is_empty() {
                    "unknown".to_owned()
                } else {
                    host
                },
                js_trim(repository).to_lowercase(),
            )
        }
    };
    PullRequestKey {
        host,
        repository,
        number,
    }
}

/// The links of a thread once its one linked pull request is `linked`: the link
/// that stood for the one before goes, and `linked` gets one of its own. Both
/// `thread.metadata.update` and `thread.pull-request.sync` write this.
pub fn relinked(
    thread: &Thread,
    linked: Option<&ThreadLinkedPullRequest>,
    now: Timestamp,
) -> Vec<PullRequestLink> {
    let before = thread.linked_pull_request.as_ref().and_then(Option::as_ref);
    let replaced: Vec<PullRequestKey> = before.into_iter().chain(linked).map(written_key).collect();
    let mut links: Vec<PullRequestLink> = pull_request_links(thread)
        .into_iter()
        .filter(|link| !replaced.contains(&key_of(link)))
        .collect();
    links.extend(linked.and_then(|linked| legacy_link(thread, linked, now)));
    links
}

/// The key a `linkedPullRequest` names, in the spelling keys are compared in.
fn written_key(linked: &ThreadLinkedPullRequest) -> PullRequestKey {
    let key = legacy_pull_request_key(&linked.repository, linked.number, &linked.url);
    pull_request_key(&key.host, &key.repository, key.number, None)
}

/// `legacyPullRequestLink`: what the host said about the pull request is read
/// again, and a watch on it stays.
fn legacy_link(
    thread: &Thread,
    linked: &ThreadLinkedPullRequest,
    now: Timestamp,
) -> Option<PullRequestLink> {
    let key = legacy_pull_request_key(&linked.repository, linked.number, &linked.url);
    let wanted = written_key(linked);
    let existing = pull_request_links(thread)
        .into_iter()
        .find(|link| key_of(link) == wanted);
    let url = gitcafe_url(&linked.url)
        .and_then(|url| TrimmedNonEmptyString::new(url).ok())
        .unwrap_or_else(|| linked.url.clone());
    let mut link = PullRequestLink {
        host: TrimmedNonEmptyString::new(key.host).ok()?,
        repository: TrimmedNonEmptyString::new(key.repository).ok()?,
        number: linked.number,
        url,
        repository_web_url: None,
        source: ThreadPullRequestLinkSource::Manual,
        review_target: None,
        linked_at: now.to_string(),
        snapshot: None,
        stack: None,
        watch: None,
        ended_watch: None,
    };
    if let Some(existing) = existing {
        link.repository_web_url = existing.repository_web_url;
        match existing.watch {
            Some(watch) => link.watch = Some(watch),
            None => link.ended_watch = existing.ended_watch.filter(Option::is_some),
        }
    }
    Some(link)
}

/// `canonicalizeGitCafePullRequestUrl`: the one spelling of a GitCafe pull
/// request URL, or `None` for another URL.
fn gitcafe_url(url: &str) -> Option<String> {
    let url = Url::parse(url).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?.to_lowercase();
    if !GITCAFE_HOSTS.contains(&host.as_str()) {
        return None;
    }
    let segments: Vec<&str> = url.path().split('/').skip(1).collect();
    let (repository, number) = two_segments(&segments, &["pull", "pulls"])?;
    let repository = canonical_path(&repository);
    Some(format!("https://{host}/{repository}/pulls/{number}"))
}

/// Older payloads stored one link.
fn legacy_links(thread: &Thread) -> Vec<PullRequestLink> {
    let Some(Some(linked)) = &thread.linked_pull_request else {
        return Vec::new();
    };
    let key = legacy_pull_request_key(&linked.repository, linked.number, &linked.url);
    let (Ok(host), Ok(repository)) = (
        TrimmedNonEmptyString::new(key.host),
        TrimmedNonEmptyString::new(key.repository),
    ) else {
        return Vec::new();
    };
    vec![PullRequestLink {
        host,
        repository,
        number: linked.number,
        url: linked.url.clone(),
        repository_web_url: None,
        source: ThreadPullRequestLinkSource::Manual,
        review_target: None,
        linked_at: "1970-01-01T00:00:00.000Z".to_owned(),
        snapshot: None,
        stack: None,
        watch: None,
        ended_watch: None,
    }]
}

/// `threadPullRequestKeyOf`.
fn key_of(link: &PullRequestLink) -> PullRequestKey {
    pull_request_key(&link.host, &link.repository, link.number, Some(&link.url))
}

/// The host and repository of a key, each in its one spelling.
fn normalized(host: &str, repository: &str) -> (String, String) {
    let written = format!(
        "{}/{}",
        js_trim(host).to_lowercase(),
        js_trim(repository).to_lowercase()
    );
    let key = canonical_key_path(&written);
    let key = forge_key(&key).unwrap_or(key);
    match key.split_once('/') {
        Some((host, repository)) => (host.to_owned(), repository.to_owned()),
        None => (String::new(), key),
    }
}

/// The key a change request URL names (`parseChangeRequestUrl`), or `None`
/// when it has no forge's shape.
pub fn change_request_key(url: &str) -> Option<PullRequestKey> {
    let parsed = parse(url)?;
    let authority = parsed.authority.as_deref().unwrap_or(&parsed.host);
    let (host, repository) = normalized(authority, &parsed.repository);
    Some(PullRequestKey {
        host,
        repository,
        number: parsed.number,
    })
}

/// The forges a change request URL can belong to, as far as anyone asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeRequestForge {
    GitHub,
    GitLab,
    TanStack,
    Other,
}

/// The forge that claims a change request URL, or `None` as above.
pub fn change_request_forge(url: &str) -> Option<ChangeRequestForge> {
    parse(url).map(|parsed| parsed.forge)
}

/// What a change request URL names.
struct Parsed {
    forge: ChangeRequestForge,
    host: String,
    /// The host with its port, for forges whose identity includes it.
    authority: Option<String>,
    repository: String,
    number: u64,
}

/// `parseChangeRequestUrl`: each forge's route, in the order the registry lets
/// them claim a URL (`packages/source-control-definitions/src/registry.ts`).
fn parse(url: &str) -> Option<Parsed> {
    use ChangeRequestForge::{GitHub, GitLab, Other, TanStack};
    let url = Url::parse(url).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?.to_lowercase();
    let with_port = url.port().map(|port| format!("{host}:{port}"));
    let segments: Vec<&str> = url.path().split('/').skip(1).collect();

    let found = |repository: String, number: u64, authority: Option<String>| {
        Some(Parsed {
            forge: Other,
            host: host.clone(),
            authority,
            repository,
            number,
        })
    };
    if GITCAFE_HOSTS.contains(&host.as_str())
        && let Some((repository, number)) = two_segments(&segments, &["pull", "pulls"])
    {
        return found(canonical_path(&repository), number, None);
    }
    if host == TANSTACK_HOST
        && let [owner, name, "pull", number, ..] = segments[..]
    {
        let owner = without_owner_mark(owner);
        if !owner.is_empty() && !owner.contains(['@', '%']) && !name.is_empty() {
            let repository = canonical_path(&format!("{owner}/{name}"));
            let repository = without_private(&repository).to_owned();
            let found = found(repository, positive(number)?, None)?;
            return Some(Parsed {
                forge: TanStack,
                ..found
            });
        }
    }
    if matches!(host.as_str(), "cursor.com" | "www.cursor.com")
        && segments.first() == Some(&"codebase")
        && let Some((repository, number)) = two_segments(&segments[1..], &["pull"])
    {
        return Some(Parsed {
            forge: Other,
            host: CURSOR_ORIGIN_HOST.to_owned(),
            authority: None,
            repository: repository.to_lowercase(),
            number,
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
        return found(repository, positive(window[3])?, with_port);
    }
    // A project path of two or more segments before the route.
    let nested = |route: &[&str]| {
        let width = route.len() + 1;
        segments
            .windows(width)
            .enumerate()
            .rev()
            .find_map(|(at, window)| {
                let number = positive(window[width - 1])?;
                (at >= 2 && window[..width - 1] == *route && filled(&segments[..at]))
                    .then(|| (canonical_path(&segments[..at].join("/")), number))
            })
    };
    if !url.path().starts_with("/groups/")
        && let Some((repository, number)) = nested(&["-", "merge_requests"])
    {
        let found = found(repository, number, None)?;
        return Some(Parsed {
            forge: GitLab,
            ..found
        });
    }
    if let Some((repository, number)) = two_segments(&segments, &["pull"]) {
        let found = found(canonical_path(&repository), number, None)?;
        return Some(Parsed {
            forge: GitHub,
            ..found
        });
    }
    if let Some((repository, number)) = nested(&["pulls"]) {
        let authority = with_port.unwrap_or_else(|| host.clone());
        return found(repository, number, Some(authority));
    }
    let bitbucket = host == "bitbucket.org"
        || host.ends_with(".bitbucket.org")
        || host.split('.').any(|label| label == "bitbucket");
    if bitbucket && let Some((repository, number)) = two_segments(&segments, &["pull-requests"]) {
        return found(canonical_path(&repository), number, None);
    }
    None
}

/// `/owner/name/<route>/<number>`, with anything after it.
fn two_segments(segments: &[&str], routes: &[&str]) -> Option<(String, u64)> {
    match segments {
        [owner, name, route, number, ..]
            if !owner.is_empty() && !name.is_empty() && routes.contains(route) =>
        {
            Some((format!("{owner}/{name}"), positive(number)?))
        }
        _ => None,
    }
}

fn positive(digits: &str) -> Option<u64> {
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits
        .parse()
        .ok()
        .filter(|number| (1..=MAX_SAFE_INTEGER).contains(number))
}

/// `canonicalRepositoryPath` (`packages/shared/src/git.ts`).
fn canonical_path(path: &str) -> String {
    path.split('/')
        .map(canonical_segment)
        .collect::<Vec<_>>()
        .join("/")
}

fn canonical_segment(segment: &str) -> String {
    // A segment that does not decode, or holds half a surrogate pair, is only
    // lowercased.
    match decode_component(segment) {
        Some(decoded)
            if decoded
                .chars()
                .all(|ch| utf16::lone_surrogate(ch).is_none()) =>
        {
            encode_component(&decoded.to_lowercase()).to_ascii_lowercase()
        }
        _ => segment.to_lowercase(),
    }
}

/// `decodeURIComponent`, or `None` where it throws.
fn decode_component(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&first, after)) = rest.split_first() {
        if first == b'%' {
            let hex = after.get(..2)?;
            if !hex.iter().all(u8::is_ascii_hexdigit) {
                return None;
            }
            bytes.push(u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?);
            rest = &after[2..];
        } else {
            bytes.push(first);
            rest = after;
        }
    }
    String::from_utf8(bytes).ok()
}

/// `encodeURIComponent`.
fn encode_component(text: &str) -> String {
    text.bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
                char::from(byte).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

/// A key's repository path in its one spelling; its host stays as written.
fn canonical_key_path(key: &str) -> String {
    match key.split_once('/') {
        Some((host, path)) => format!("{host}/{}", canonical_path(path)),
        None => key.to_owned(),
    }
}

/// The key a forge gives a repository it knows by more than one spelling.
fn forge_key(key: &str) -> Option<String> {
    let segments: Vec<&str> = key.split('/').collect();
    let filled = segments.iter().all(|segment| !segment.is_empty());
    let (host, path) = key.split_once('/')?;
    if host == "altssh.gitlab.com" && !path.is_empty() {
        return Some(format!("gitlab.com/{path}"));
    }
    if !host.is_empty() && host.eq_ignore_ascii_case(TANSTACK_HOST) {
        let repository = without_private(without_owner_mark(path));
        return Some(format!("{TANSTACK_HOST}/{repository}"));
    }
    if matches!(host, "ssh.bitbucket.org" | "altssh.bitbucket.org") && segments.len() == 3 && filled
    {
        return Some(format!("bitbucket.org/{path}"));
    }
    azure_key(key)
}

/// Azure DevOps has SSH, `visualstudio.com` and shorthand spellings.
#[must_use]
pub fn azure_key(key: &str) -> Option<String> {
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
    // Shorthand URLs omit a project named like its repository.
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

fn without_owner_mark(repository: &str) -> &str {
    repository
        .strip_prefix('@')
        .or_else(|| repository.strip_prefix("%40"))
        .unwrap_or(repository)
}

/// A private pull request's branch lives in `<owner>/<name>.private`; the pull
/// request belongs to `<owner>/<name>`.
fn without_private(repository: &str) -> &str {
    let cut = repository.len().saturating_sub(".private".len());
    match repository.get(cut..) {
        Some(end) if end.eq_ignore_ascii_case(".private") => &repository[..cut],
        _ => repository,
    }
}
