//! Which GitHub repository a checkout's remotes name, as `gh` picks it
//! (`gitHubRepositoryResolution.ts`).

use std::sync::LazyLock;

use regex::Regex;
use url::Url;

use crate::github::is_github_host;
use crate::remote;

static FETCH_REMOTE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(\S+)\s+(\S+)\s+\(fetch\)(?:\s+\[[^\]]+\])?$").ok());
static RESOLVED: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^remote\.(.+)\.gh-resolved\s+(\S+)$").ok());

/// A repository of one host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Locator {
    pub host: String,
    pub owner: String,
    pub name: String,
}

impl Locator {
    pub fn name_with_owner(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }
}

/// The fetch remotes of `git remote -v`, as name and URL.
pub(crate) fn fetch_remotes(listing: &str) -> Vec<(&str, &str)> {
    listing
        .split('\n')
        .filter_map(|line| {
            let groups = FETCH_REMOTE
                .as_ref()?
                .captures(talia_prims::js::trim(line))?;
            Some((groups.get(1)?.as_str(), groups.get(2)?.as_str()))
        })
        .collect()
}

/// `host/owner/name` of a remote, split.
fn parts(url: &str) -> (String, Vec<String>) {
    let normalized = remote::normalize_url(url);
    let mut parts = normalized.split('/').map(str::to_owned);
    let host = parts.next().unwrap_or_default();
    (host, parts.collect())
}

/// The URL of the remote a checkout's identity comes from: the one `gh` marks,
/// then `upstream`, `origin` and the first by name (`pickPrimaryRemote`).
pub(crate) fn primary_remote<'a>(listing: &'a str, resolved: &str) -> Option<&'a str> {
    let remotes = fetch_remotes(listing);
    let url_of = |name: &str| {
        let found = remotes.iter().find(|(known, _)| *known == name)?;
        Some(found.1)
    };
    let marks: Vec<(&str, &str, &str)> = resolved
        .split('\n')
        .filter_map(|line| {
            let groups = RESOLVED.as_ref()?.captures(talia_prims::js::trim(line))?;
            let name = groups.get(1)?.as_str();
            Some((name, groups.get(2)?.as_str(), url_of(name)?))
        })
        .collect();
    // With several marks `gh`'s choice is ambiguous, and they are ignored.
    if let [(_, value, url)] = marks.as_slice() {
        if *value == "base" {
            return Some(url);
        }
        let (host, _) = parts(url);
        let path = value.to_lowercase();
        let marked = remotes.iter().find(|(_, url)| {
            let (other, segments) = parts(url);
            other == host && segments.join("/") == path
        });
        if let Some((_, url)) = marked {
            return Some(url);
        }
    }
    url_of("upstream").or_else(|| url_of("origin")).or_else(|| {
        remotes
            .iter()
            .min_by_key(|(name, _)| *name)
            .map(|(_, url)| *url)
    })
}

/// `gh`'s pick: the marked default, then `upstream`, `github`, `origin`, or the
/// only remote. None when that leaves it open.
fn base_repository(listing: &str, resolved: &str, host: &str) -> Option<(String, String)> {
    let host = host.to_lowercase();
    // Kept in the order first seen, a later remote of a name replacing an earlier.
    let mut repositories: Vec<(&str, (String, String))> = Vec::new();
    for (name, url) in fetch_remotes(listing) {
        let (mut remote_host, path) = parts(url);
        if remote::is_ssh(url) && !remote_host.is_empty() {
            remote_host = remote::unaliased(&remote_host);
        }
        let [owner, repository] = path.as_slice() else {
            return None;
        };
        if remote_host != host || owner.is_empty() || repository.is_empty() {
            return None;
        }
        let entry = (owner.clone(), repository.clone());
        match repositories.iter_mut().find(|(known, _)| *known == name) {
            Some((_, known)) => *known = entry,
            None => repositories.push((name, entry)),
        }
    }
    let known = |name: &str| repositories.iter().find(|(known, _)| *known == name);
    let marks: Vec<(&str, &str)> = resolved
        .split('\n')
        .filter_map(|line| {
            let groups = RESOLVED.as_ref()?.captures(talia_prims::js::trim(line))?;
            Some((groups.get(1)?.as_str(), groups.get(2)?.as_str()))
        })
        .filter(|(name, _)| known(name).is_some())
        .collect();
    if marks.len() > 1 {
        return None;
    }
    if let Some((name, mark)) = marks.first() {
        if *mark == "base" {
            return known(name).map(|(_, repository)| repository.clone());
        }
        let lower = mark.to_lowercase();
        let parts: Vec<&str> = lower.split('/').collect();
        return match parts.as_slice() {
            [owner, name] if !owner.is_empty() && !name.is_empty() => {
                Some(((*owner).to_owned(), (*name).to_owned()))
            }
            _ => None,
        };
    }
    let score = |name: &str| {
        let name = name.to_lowercase();
        let order = ["origin", "github", "upstream"];
        order
            .iter()
            .position(|known| *known == name)
            .map_or(0, |at| at + 1)
    };
    let mut ranked: Vec<&(&str, (String, String))> = repositories.iter().collect();
    ranked.sort_by_key(|(name, _)| std::cmp::Reverse(score(name)));
    let (top, repository) = ranked.first()?;
    let tied = ranked
        .get(1)
        .is_some_and(|(next, _)| score(top) <= score(next));
    (!tied).then(|| repository.clone())
}

/// The API host for the checkout, and its repository there if a remote names
/// one (`resolveGitHubRepository`).
pub(crate) fn resolve(
    listing: &str,
    resolved: &str,
    host_hint: Option<&str>,
    default_host: &str,
) -> (String, Option<Locator>) {
    let remotes: Vec<(&str, &str, Option<String>)> = fetch_remotes(listing)
        .into_iter()
        .map(|(name, url)| (name, url, remote::api_host_for_remote(url)))
        .collect();
    let origin = remotes
        .iter()
        .find(|(name, _, host)| *name == "origin" && host.is_some());
    let host = host_hint
        .map(|hint| remote::api_host_for_hint(hint, remotes.iter().map(|(_, url, _)| *url)))
        .or_else(|| origin.and_then(|(_, _, host)| host.clone()))
        .or_else(|| remotes.iter().find_map(|(_, _, host)| host.clone()))
        .unwrap_or_else(|| default_host.to_owned());
    let locator = |owner: String, name: String| Locator {
        host: host.clone(),
        owner,
        name,
    };
    if let Some((owner, name)) = base_repository(listing, resolved, &host) {
        let locator = locator(owner, name);
        return (host, Some(locator));
    }
    // `gh`'s order among the host's remotes: upstream, github, origin, the rest.
    let rank = |name: &str| {
        let name = name.to_lowercase();
        let order = ["upstream", "github", "origin"];
        order.iter().position(|known| *known == name).unwrap_or(99)
    };
    let mut candidates: Vec<&(&str, &str, Option<String>)> = remotes
        .iter()
        .filter(|(_, url, remote_host)| match remote_host {
            Some(remote_host) => *remote_host == host,
            None => parts(url).0 == host,
        })
        .collect();
    candidates.sort_by_key(|(name, _, _)| rank(name));
    let found = candidates.iter().find_map(|(_, url, _)| {
        let (_, path) = parts(url);
        match path.as_slice() {
            [owner, name] if !owner.is_empty() && !name.is_empty() => {
                Some(locator(owner.clone(), name.clone()))
            }
            _ => None,
        }
    });
    (host, found)
}

/// `owner/name`, `host/owner/name` or a clone URL, as `gh` reads `--repo`
/// (`parseGitHubRepositorySelector`).
pub(crate) fn parse_selector(selector: &str, default_host: &str) -> Option<Locator> {
    // A clone URL's `.git` comes off the path, before a slash, query or fragment.
    fn without_suffix(path: &str) -> &str {
        let trimmed = path.trim_end_matches('/');
        let at = trimmed.len().checked_sub(4);
        match at.and_then(|at| trimmed.split_at_checked(at)) {
            Some((before, suffix)) if suffix.eq_ignore_ascii_case(".git") => before,
            _ => path,
        }
    }
    let trimmed = talia_prims::js::trim(selector);
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        let url = Url::parse(trimmed).ok()?;
        let path: Vec<&str> = without_suffix(url.path())
            .split('/')
            .filter(|part| !part.is_empty())
            .collect();
        let [owner, name] = path.as_slice() else {
            return None;
        };
        let mut host = url.host_str()?.to_lowercase();
        if let Some(port) = url.port() {
            host = format!("{host}:{port}");
        }
        return Some(Locator {
            host,
            owner: (*owner).to_owned(),
            name: (*name).to_owned(),
        });
    }
    let parts: Vec<&str> = without_suffix(trimmed)
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    let (host, owner, name) = match parts.as_slice() {
        [owner, name] => (default_host.to_owned(), owner, name),
        [host, owner, name] if is_github_host(&host.to_lowercase()) => {
            (host.to_lowercase(), owner, name)
        }
        _ => return None,
    };
    Some(Locator {
        host,
        owner: (*owner).to_owned(),
        name: (*name).to_owned(),
    })
}
