//! A repository on `GitCafe`: which one is meant, where it is cloned from and
//! making one
//! (`gitCafeHosts.ts`, `GitCafeSourceControlProvider.ts`). The addresses are
//! made here, not taken from an answer: git goes where the token's own host
//! is.

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use regex::Regex;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};
use talia_prims::Clock;
use talia_prims::js::{is_js_whitespace, trim};
use url::Url;

use crate::gitcafe::{GitCafe, repository_path, segment, unreadable};
use crate::hosted::{Api, ApiError, Forge};

pub(crate) const HOST: &str = "git.cafe";
pub(crate) const NAMED: &str = "A GitCafe repository is named owner/name or by its git.cafe URL.";

/// How long `GitCafe` is waited for to finish making a repository, and how
/// often it is asked meanwhile.
const ADMISSION_TIMEOUT: Duration = Duration::from_secs(30);
const ADMISSION_POLL: Duration = Duration::from_millis(500);

/// A repository of one of `GitCafe`'s hosts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    pub host: &'static str,
    /// `owner/name`
    pub repository: String,
}

impl Target {
    pub(crate) fn url(&self) -> String {
        format!("https://{}/{}", self.host, self.repository)
    }

    pub(crate) fn ssh_url(&self) -> String {
        format!("ssh@{}:{}.git", self.host, self.repository)
    }

    pub(crate) fn pull_url(&self, number: u64) -> String {
        format!("{}/pulls/{number}", self.url())
    }
}

/// The host of `GitCafe`'s that `host` names: it has no self-hosted ones.
pub(crate) fn host(host: &str) -> Option<&'static str> {
    Forge::GitCafe.host(&trim(host).to_lowercase())
}

/// `owner/name` of a path (`gitCafeRepositoryPath`), neither of them a dot
/// segment, which would lead a request elsewhere.
pub(crate) fn path(path: &str) -> Option<String> {
    let path = trim(path).trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    repository_path(path).is_ok().then(|| path.to_owned())
}

/// A URL path with its escapes read, `None` where one of them hides a space or
/// a slash (`decodeGitCafePath`).
fn decoded(path: &str) -> Option<String> {
    let segments = path.split('/').map(|segment| {
        let segment = talia_prims::js::decode_uri_component(segment).ok()?;
        let hidden = |c: char| c == '/' || is_js_whitespace(c);
        (!segment.contains(hidden)).then_some(segment)
    });
    Some(segments.collect::<Option<Vec<_>>>()?.join("/"))
}

/// The repository a remote's address names (`parseGitCafeRemote`).
pub(crate) fn of_remote(url: &str) -> Option<Target> {
    static PATTERNS: LazyLock<[Option<Regex>; 3]> = LazyLock::new(|| {
        [
            r"(?i)^https?://(?:[^@/]+@)?([^/:]+)(?::[0-9]+)?/(.+)$",
            r"(?i)^ssh://(?:[^@/]+@)?([^/:]+)(?::[0-9]+)?/(.+)$",
            r"^(?:[^@/:]+@)?([^/:]+):/?(.+)$",
        ]
        .map(|pattern| Regex::new(pattern).ok())
    });
    let url = trim(url);
    let (index, found) = PATTERNS
        .iter()
        .enumerate()
        .find_map(|(index, pattern)| Some((index, pattern.as_ref()?.captures(url)?)))?;
    let host = host(&found[1])?;
    // Only an HTTP(S) address is a URL path; SSH and SCP paths reach the server
    // as they are.
    let written = match index {
        0 => decoded(&found[2])?,
        _ => found[2].to_owned(),
    };
    let repository = path(&written)?;
    Some(Target { host, repository })
}

/// The repository somebody asks to be made (`resolveTarget`): by its address,
/// or by `owner/name` on the host of the `GitCafe` remote `remote`, the public
/// one without such a remote.
pub(crate) fn asked(repository: &str, remote: Option<&str>) -> Option<Target> {
    if let Some(named) = of_remote(repository) {
        return Some(named);
    }
    let host = remote.and_then(of_remote).map_or(HOST, |found| found.host);
    let repository = path(repository)?;
    Some(Target { host, repository })
}

/// What a pull request's page names (`parsePullRequestUrl`): `None` for what is
/// no such page of `GitCafe`'s, and no repository where its path names none.
pub(crate) fn of_pull_url(reference: &str) -> Option<(Option<Target>, u64)> {
    static ROUTE: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"^/([^/]+/[^/]+)/pulls?/([0-9]+)(?:/|$)").ok());
    let url = Url::parse(trim(reference)).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let found = ROUTE.as_ref()?.captures(url.path())?;
    let number: u64 = found[2].parse().ok()?;
    // Beyond this upstream's numbers are not whole.
    if number == 0 || number >= (1 << 53) {
        return None;
    }
    let host = url.host_str().and_then(host)?;
    let repository = path(&crate::remote::canonical_path(&found[1]));
    Some((
        repository.map(|repository| Target { host, repository }),
        number,
    ))
}

pub(crate) fn read<T: DeserializeOwned>(answer: Value) -> Result<T, ApiError> {
    serde_json::from_value(answer).map_err(|_| unreadable())
}

/// Upstream's `TrimmedNonEmptyString`.
pub(crate) fn trimmed<'de, D: Deserializer<'de>>(text: D) -> Result<String, D::Error> {
    let text = String::deserialize(text)?;
    let text = trim(&text);
    match text.is_empty() {
        true => Err(serde::de::Error::custom("empty")),
        false => Ok(text.to_owned()),
    }
}

/// A branch's name, which is kept as it is written.
pub(crate) fn named<'de, D: Deserializer<'de>>(text: D) -> Result<String, D::Error> {
    let text = String::deserialize(text)?;
    match trim(&text).is_empty() {
        true => Err(serde::de::Error::custom("empty")),
        false => Ok(text),
    }
}

/// A field that has to be there, though it may be null.
pub(crate) fn nullable<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    value: D,
) -> Result<Option<T>, D::Error> {
    Option::deserialize(value)
}

/// What a repository says of itself that is used here.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Repository {
    #[serde(rename = "name", deserialize_with = "trimmed")]
    _name: String,
    #[serde(deserialize_with = "nullable")]
    pub default_branch: Option<String>,
}

pub(crate) async fn repository(api: &Arc<Api>, at: &Target) -> Result<Repository, ApiError> {
    let path = repository_path(&at.repository)?;
    read(GitCafe::new(Arc::clone(api)).get(at.host, &path).await?)
}

/// What the reader is told of a repository that could not be found
/// (`repositoryNotFoundDetail`).
pub(crate) fn not_found(repository: &str) -> String {
    format!("Repository {repository} was not found. Check the owner and name and try again.")
}

/// How far `GitCafe` is with a repository it was asked for.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Admission {
    #[serde(deserialize_with = "trimmed")]
    repo_id: String,
    state: String,
    #[serde(deserialize_with = "trimmed")]
    owner: String,
    #[serde(deserialize_with = "trimmed")]
    name: String,
}

impl Admission {
    fn settled(&self) -> bool {
        matches!(self.state.as_str(), "complete" | "blocked")
    }
}

/// Why no repository can be said to have been made.
pub(crate) enum Unmade {
    Refused,
    /// It may have been made.
    Unsure,
    /// `GitCafe` has it, but not ready: what the reader is told.
    Unfinished(String),
}

/// `GitCafe` admits a repository while it is still being made, so it is asked
/// until that is over (`createRepository`).
async fn settled(
    api: &GitCafe,
    host: &str,
    pending: &Admission,
    clock: &dyn Clock,
) -> Result<Option<Admission>, ApiError> {
    let path = format!(
        "/orgs/{}/admissions/{}",
        segment(&pending.owner)?,
        segment(&pending.repo_id)?
    );
    let asked = async {
        loop {
            let found: Admission = read(api.get(host, &path).await?)?;
            if found.settled() {
                return Ok(found);
            }
            clock.sleep(ADMISSION_POLL).await;
        }
    };
    let found = talia_prims::clock::timeout(clock, ADMISSION_TIMEOUT, asked).await;
    found.transpose()
}

/// Makes `at`, asked for once and under `request_key`, which is not used
/// again.
pub(crate) async fn create(
    api: &Arc<Api>,
    at: &Target,
    private: bool,
    request_key: &str,
    clock: &dyn Clock,
) -> Result<Target, Unmade> {
    let (owner, name) = at.repository.split_once('/').ok_or(Unmade::Refused)?;
    let new = json!({
        "name": name,
        "requestKey": request_key,
        "visibility": if private { "private" } else { "public" },
        "defaultBranch": "main",
    });
    let api = GitCafe::new(Arc::clone(api));
    let path = format!(
        "/orgs/{}/repos",
        segment(owner).map_err(|_| Unmade::Refused)?
    );
    let answer = api.send(at.host, "POST", &path, Some(&new)).await;
    let answer = answer.map_err(|error| match error.unclear {
        true => Unmade::Unsure,
        false => Unmade::Refused,
    })?;
    // From here on it was asked for.
    let pending: Admission = read(answer).map_err(|_| Unmade::Unsure)?;
    let made = if pending.settled() {
        pending
    } else {
        let found = settled(&api, at.host, &pending, clock).await;
        found.map_err(|_| Unmade::Unsure)?.unwrap_or(pending)
    };
    if made.state != "complete" {
        let state: String = made
            .state
            .chars()
            .filter(|c| !c.is_control())
            .take(40)
            .collect();
        return Err(Unmade::Unfinished(format!(
            "GitCafe repository {} is {state}. Check it on GitCafe before retrying.",
            at.repository
        )));
    }
    let repository = path_of(&made).ok_or(Unmade::Unsure)?;
    // The person's code goes nowhere but where they named, though upstream
    // takes the answer's word.
    if !repository.eq_ignore_ascii_case(&at.repository) {
        return Err(Unmade::Unfinished(format!(
            "GitCafe answered with {repository} where {} was asked for, so nothing was pushed. \
             Check both on GitCafe before retrying.",
            at.repository
        )));
    }
    Ok(Target {
        host: at.host,
        repository,
    })
}

fn path_of(made: &Admission) -> Option<String> {
    path(&format!("{}/{}", made.owner, made.name))
}

#[cfg(test)]
mod tests {
    use super::{Target, of_pull_url, of_remote};

    fn at(host: &'static str, repository: &str) -> Option<Target> {
        Some(Target {
            host,
            repository: repository.to_owned(),
        })
    }

    #[test]
    fn a_remote_names_a_repository_of_gitcafes_hosts_alone() {
        let project = at("git.cafe", "team/project");
        for url in [
            "https://git.cafe/team/project.git",
            "https://me@GIT.CAFE:443/team/pro%6Aect/",
            "ssh://ssh@git.cafe:22/team/project.git",
            "ssh@git.cafe:team/project.git",
            "git.cafe:/team/project",
        ] {
            assert_eq!(of_remote(url), project, "{url}");
        }
        assert_eq!(
            of_remote("ssh@staging.git.cafe:a/b"),
            at("staging.git.cafe", "a/b")
        );
        for url in [
            "https://example.com/team/project",
            "https://git.cafe.example.com/team/project",
            "https://git.cafe/team",
            "https://git.cafe/team/project/pulls/4",
            "https://git.cafe/team/a%20b",
            "https://git.cafe/team/%2E%2E",
            "git@git.cafe:../..",
            "team/project",
        ] {
            assert_eq!(of_remote(url), None, "{url}");
        }
    }

    #[test]
    fn a_page_names_its_pull_request_on_gitcafes_hosts_alone() {
        let project = at("git.cafe", "team/project");
        for url in [
            "https://git.cafe/team/project/pulls/7",
            "https://git.cafe/Team/Project/pull/7/files?x=1",
        ] {
            assert_eq!(of_pull_url(url), Some((project.clone(), 7)), "{url}");
        }
        for url in [
            "https://example.com/team/project/pulls/7",
            "https://git.cafe/team/project/issues/7",
            "https://git.cafe/team/project/pulls/0",
            "ssh://git.cafe/team/project/pulls/7",
            "#7",
        ] {
            assert_eq!(of_pull_url(url), None, "{url}");
        }
    }
}
