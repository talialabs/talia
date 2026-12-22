//! `sourceControl.lookupRepository` and `sourceControl.cloneRepository`, what
//! "Add project" does with a GitHub repository. Upstream
//! `SourceControlRepositoryService.ts`.

use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde_json::{Value, json};
use talia_git::{GitDriver, Invoke};
use url::Url;

use crate::github::{Context, GitHub, GitHubError, RestRequest};
use crate::repository::{self, Locator};

const CLONE_TIMEOUT: Duration = Duration::from_secs(120);

/// How a repository is cloned and looked up.
pub struct Repositories {
    git: GitDriver,
    github: GitHub,
    home: PathBuf,
    cwd: PathBuf,
    /// `GH_HOST`.
    default_host: Option<String>,
}

/// The wire form of the error.
type Failure = Value;

fn refused(operation: &str, provider: &str, detail: impl Into<String>) -> Failure {
    json!({
        "_tag": "SourceControlRepositoryError",
        "provider": provider,
        "operation": operation,
        "detail": detail.into(),
    })
}

fn pattern(source: &str) -> Option<Regex> {
    Regex::new(source).ok()
}

static REFUSED_SIGN_IN: LazyLock<Option<Regex>> = LazyLock::new(|| {
    pattern(
        r"(?i)authentication failed|could not read Username|could not read Password|permission denied \([a-z-]+(?:,[a-z-]+)*\)|permission denied, please try again",
    )
});
static UNKNOWN_HOST_KEY: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"(?i)host key verification failed"));
static PROGRESS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    pattern(
        r"^(?:remote: )?[A-Za-z][A-Za-z ]*:\s+\d+% \(\d+/\d+\)|^(?:remote: )?(?:Enumerating|Counting|Compressing|Total)\b",
    )
});
static QUERY: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"(?i)\b([a-z][a-z0-9+.-]*://[^\s?'\x22]*)\?[^\s'\x22]*"));
/// Userinfo can contain `@`: all up to the last one before the host.
static USERINFO: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"(?i)\b([a-z][a-z0-9+.-]*://)[^\s/?#]+@"));

fn matches(pattern: &LazyLock<Option<Regex>>, text: &str) -> bool {
    pattern.as_ref().is_some_and(|p| p.is_match(text))
}

/// `redactUrlCredentials`: what git echoes is shown to a person.
fn without_credentials(text: &str) -> String {
    let mut text = text.to_owned();
    for pattern in [&QUERY, &USERINFO] {
        if let Some(pattern) = pattern.as_ref() {
            text = pattern.replace_all(&text, "$1").into_owned();
        }
    }
    text
}

/// `redactRemoteUrl`: the URL a client is told.
fn redacted(remote: &str) -> String {
    let Ok(mut url) = Url::parse(remote) else {
        return remote.to_owned();
    };
    if url.username().is_empty() && url.password().is_none() && url.query().is_none() {
        return remote.to_owned();
    }
    // Neither can fail for a URL that has a host.
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_query(None);
    url.to_string()
}

/// `path.resolve` of a destination as a person typed it.
fn resolved(cwd: &Path, home: &Path, typed: &str) -> PathBuf {
    let expanded = match typed {
        "~" => home.to_owned(),
        _ => typed
            .strip_prefix("~/")
            .map_or_else(|| PathBuf::from(typed), |rest| home.join(rest)),
    };
    let mut out = PathBuf::new();
    for part in cwd.join(expanded).components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            part => out.push(part),
        }
    }
    out
}

/// A clone that did not work.
struct CloneFailure {
    detail: String,
    refused_sign_in: bool,
    unknown_host_key: bool,
}

impl Repositories {
    pub fn new(
        git: GitDriver,
        github: GitHub,
        home: PathBuf,
        cwd: PathBuf,
        default_host: Option<String>,
    ) -> Self {
        Self {
            git,
            github,
            home,
            cwd,
            default_host,
        }
    }

    /// `lookupRepository`. `input` is the request's payload.
    pub async fn lookup(&self, input: &Value) -> Result<Value, Failure> {
        let provider = input["provider"].as_str().unwrap_or("unknown");
        if provider == "unknown" {
            return Err(refused(
                "lookupRepository",
                provider,
                "Choose a source control provider before continuing.",
            ));
        }
        let cwd = input["cwd"]
            .as_str()
            .map_or(self.cwd.clone(), PathBuf::from);
        let asked = input["repository"].as_str().unwrap_or_default().trim();
        self.clone_urls(provider, asked, &cwd).await
    }

    async fn clone_urls(&self, provider: &str, asked: &str, cwd: &Path) -> Result<Value, Failure> {
        let failed = |detail: String, reason: Option<&str>| {
            let mut error = json!({
                "_tag": "SourceControlProviderError",
                "provider": provider,
                "operation": "getRepositoryCloneUrls",
                "cwd": cwd.to_string_lossy(),
                "repository": asked,
                "detail": detail,
            });
            if let Some(reason) = reason {
                error["reason"] = json!(reason);
            }
            error
        };
        if provider != "github" {
            return Err(failed(
                format!("No {provider} login is available on this server."),
                Some("unauthenticated"),
            ));
        }
        let host = self.host_of(cwd).await;
        let locator = match repository::parse_selector(asked, &host) {
            Some(locator) => Some(locator),
            None => {
                let bare = asked
                    .len()
                    .checked_sub(4)
                    .and_then(|at| asked.split_at_checked(at))
                    .filter(|(_, suffix)| suffix.eq_ignore_ascii_case(".git"))
                    .map_or(asked, |(name, _)| name);
                let one_word =
                    !bare.is_empty() && !bare.contains(|c: char| c == '/' || c.is_whitespace());
                match one_word {
                    // A name of its own is one of the viewer's repositories.
                    true => Some(Locator {
                        owner: self.viewer(&host, &failed).await?,
                        name: bare.to_owned(),
                        host,
                    }),
                    false => None,
                }
            }
        };
        let Some(locator) = locator else {
            return Err(failed(
                "Repositories are named owner/name.".to_owned(),
                None,
            ));
        };
        let request = RestRequest::get(format!("repos/{}/{}", locator.owner, locator.name));
        let context = Context::new(&locator.host, "getRepository").interactive(true);
        let response = self
            .github
            .rest(&context, request)
            .await
            .map_err(|error| match error {
                GitHubError::NotFound { .. } => failed(
                    format!(
                        "Repository {}/{} was not found. Check the owner and name and try again.",
                        locator.owner, locator.name
                    ),
                    Some("not-found"),
                ),
                error => failed(error.to_string(), None),
            })?;
        let found = response.json().unwrap_or_default();
        let text = |key: &str| found[key].as_str().filter(|text| !text.is_empty());
        let (Some(name), Some(url), Some(ssh)) =
            (text("full_name"), text("html_url"), text("ssh_url"))
        else {
            return Err(failed(
                "GitHub returned an invalid repository.".to_owned(),
                None,
            ));
        };
        Ok(json!({
            "provider": provider,
            "nameWithOwner": name,
            "url": url,
            "sshUrl": ssh,
        }))
    }

    async fn viewer(
        &self,
        host: &str,
        failed: &impl Fn(String, Option<&str>) -> Value,
    ) -> Result<String, Failure> {
        let context = Context::new(host, "getViewer").interactive(true);
        let response = self
            .github
            .rest(&context, RestRequest::get("user"))
            .await
            .map_err(|error| failed(error.to_string(), None))?;
        response
            .json()
            .and_then(|user| user["login"].as_str().map(str::to_owned))
            .ok_or_else(|| failed("GitHub request failed.".to_owned(), None))
    }

    /// The host of the folder's repository, else the one `gh` is told to use.
    async fn host_of(&self, cwd: &Path) -> String {
        let run = async |args: &[&str]| {
            let invoke = Invoke::new("GitHubSourceControlProvider.resolveRepository", cwd, args)
                .allow_failure()
                .timeout(Duration::from_secs(5))
                .max_output(1024 * 1024);
            self.git.run(invoke).await.ok().map(|done| done.stdout)
        };
        let default = self.default_host.as_deref().unwrap_or("github.com");
        let listing = run(&["remote", "-v"]).await.unwrap_or_default();
        let marked = run(&["config", "--get-regexp", r"^remote\..*\.gh-resolved$"])
            .await
            .unwrap_or_default();
        repository::resolve(&listing, &marked, None, default).0
    }

    /// Makes the folder a clone goes into, which must hold nothing yet.
    async fn destination(&self, typed: &str) -> Result<PathBuf, Failure> {
        let refuse = |detail: &str| refused("cloneRepository", "unknown", detail);
        let typed = typed.trim();
        if typed.is_empty() {
            return Err(refuse("Choose a destination path before cloning."));
        }
        let destination = resolved(&self.cwd, &self.home, typed);
        match tokio::fs::metadata(&destination).await {
            Ok(meta) => {
                let not_folder = "Destination path already exists and is not a directory.";
                if !meta.is_dir() {
                    return Err(refuse(not_folder));
                }
                let mut entries = tokio::fs::read_dir(&destination)
                    .await
                    .map_err(|_| refuse(not_folder))?;
                if entries.next_entry().await.ok().flatten().is_some() {
                    return Err(refuse("Destination path already exists and is not empty."));
                }
            }
            Err(_) => {
                if let Some(parent) = destination.parent() {
                    tokio::fs::create_dir_all(parent)
                        .await
                        .map_err(|_| refuse("The repository could not be cloned."))?;
                }
            }
        }
        Ok(destination)
    }

    async fn run_clone(
        &self,
        destination: &Path,
        url: &str,
        ssh_fallback: bool,
    ) -> Result<(), CloneFailure> {
        let failed = |detail: &str| CloneFailure {
            detail: detail.to_owned(),
            refused_sign_in: false,
            unknown_host_key: false,
        };
        let (Some(parent), Some(name)) = (destination.parent(), destination.file_name()) else {
            return Err(failed("The repository could not be cloned."));
        };
        let name = name.to_string_lossy();
        let args = ["clone", "--progress", "--", url, name.as_ref()];
        let mut invoke = Invoke::new(
            "SourceControlRepositoryService.cloneRepository",
            parent,
            args,
        )
        .var("GIT_PROGRESS_DELAY", "0")
        .var("GIT_TERMINAL_PROMPT", "0")
        .var("LANGUAGE", "C")
        .allow_failure()
        .timeout(CLONE_TIMEOUT)
        .max_output(256 * 1024);
        if ssh_fallback {
            // No window asking for a password; the ssh agent still answers.
            invoke = invoke
                .var("SSH_ASKPASS", "")
                .var("SSH_ASKPASS_REQUIRE", "never");
        }
        let done = self
            .git
            .run(invoke)
            .await
            .map_err(|_| failed("The repository could not be cloned."))?;
        if done.exit_code == 0 {
            return Ok(());
        }
        let lines: Vec<String> = done
            .stderr
            .split(['\n', '\r'])
            .map(str::trim)
            .filter(|line| {
                !line.is_empty() && !line.starts_with("Cloning into") && !matches(&PROGRESS, line)
            })
            .map(without_credentials)
            .collect();
        let tail = lines[lines.len().saturating_sub(4)..].join(" ");
        Err(CloneFailure {
            refused_sign_in: matches(&REFUSED_SIGN_IN, &tail),
            unknown_host_key: matches(&UNKNOWN_HOST_KEY, &tail),
            detail: match tail.is_empty() {
                true => "The repository could not be cloned.".to_owned(),
                false => tail,
            },
        })
    }

    /// `cloneRepository`. `input` is the request's payload.
    pub async fn clone_repository(&self, input: &Value) -> Result<Value, Failure> {
        let destination = self
            .destination(input["destinationPath"].as_str().unwrap_or_default())
            .await?;
        let protocol = input["protocol"].as_str().unwrap_or("auto");
        let mut provider = input["provider"].as_str().unwrap_or("unknown");
        let mut url = input["remoteUrl"].as_str().map(|url| url.trim().to_owned());
        let mut found = Value::Null;
        if let (Some(named), Some(asked)) =
            (input["provider"].as_str(), input["repository"].as_str())
        {
            let parent = destination.parent().unwrap_or(&destination);
            provider = named;
            if named == "unknown" {
                return Err(refused(
                    "lookupRepository",
                    named,
                    "Choose a source control provider before continuing.",
                ));
            }
            found = self.clone_urls(named, asked.trim(), parent).await?;
            let key = if protocol == "https" { "url" } else { "sshUrl" };
            url = found[key].as_str().map(str::to_owned);
        }
        let Some(url) = url.filter(|url| !url.is_empty()) else {
            return Err(refused(
                "cloneRepository",
                provider,
                "Enter a repository path or clone URL before cloning.",
            ));
        };
        let mut told = redacted(&url);
        if let Err(first) = self.run_clone(&destination, &url, false).await {
            let failed = |detail: String| refused("cloneRepository", provider, detail);
            match fallback(protocol, &url, &told, &found) {
                // Over SSH and turned away: HTTPS has `gh`'s credential helper.
                Some(("https", other)) if first.refused_sign_in || first.unknown_host_key => {
                    self.run_clone(&destination, &other, false)
                        .await
                        .map_err(|second| {
                            failed(format!(
                                "{} Cloning over HTTPS instead also failed: {}",
                                first.detail, second.detail
                            ))
                        })?;
                    told = redacted(&other);
                }
                Some(("ssh", other)) if first.refused_sign_in => {
                    self.run_clone(&destination, &other, true)
                        .await
                        .map_err(|second| {
                            failed(format!(
                                "{} Cloning over SSH instead also failed: {} Run `gh auth setup-git` on the server or add an SSH key to your GitHub account, then retry.",
                                sentence(&first.detail),
                                sentence(&second.detail)
                            ))
                        })?;
                    told = redacted(&other);
                }
                _ => return Err(failed(first.detail)),
            }
        }
        Ok(json!({
            "cwd": destination.to_string_lossy(),
            "remoteUrl": told,
            "repository": found,
        }))
    }
}

fn sentence(text: &str) -> String {
    match text.ends_with(['.', '!', '?']) {
        true => text.to_owned(),
        false => format!("{text}."),
    }
}

/// The other way to try a clone (`fallbackClone`): from SSH to HTTPS, and from
/// a GitHub HTTPS URL to SSH, unless one was asked for.
fn fallback(
    protocol: &str,
    url: &str,
    told: &str,
    found: &Value,
) -> Option<(&'static str, String)> {
    let https = url.to_ascii_lowercase().starts_with("https://");
    let parsed = Url::parse(url).ok();
    // `git@host:path`, or `ssh://`.
    let scp = (!url.contains("://"))
        .then(|| url.split_once(':'))
        .flatten()
        .and_then(|(at, path)| Some((at.split_once('@')?.1, path)));
    let over_ssh = scp.is_some() || url.to_ascii_lowercase().starts_with("ssh://");
    if over_ssh {
        if protocol == "ssh" {
            return None;
        }
        if found["sshUrl"].as_str() == Some(url) {
            return Some(("https", found["url"].as_str()?.to_owned()));
        }
        let (host, path) = match scp {
            Some((host, path)) => (host.to_owned(), path.trim_start_matches('/').to_owned()),
            None => {
                let parsed = parsed?;
                let path = parsed.path().trim_start_matches('/').to_owned();
                (parsed.host_str()?.to_owned(), path)
            }
        };
        return Some(("https", format!("https://{host}/{path}")));
    }
    if https && protocol != "https" && told == url && parsed.as_ref()?.host_str()? == "github.com" {
        let path = parsed?.path().trim_start_matches('/').to_owned();
        return Some(("ssh", format!("git@github.com:{path}")));
    }
    None
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::{Value, json};

    use super::{fallback, redacted, resolved, without_credentials};

    #[test]
    fn a_clone_is_retried_the_other_way_only_when_none_was_asked_for() {
        let found = json!({ "url": "https://github.com/a/b", "sshUrl": "git@github.com:a/b.git" });
        assert_eq!(
            fallback("auto", "git@github.com:a/b.git", "", &found),
            Some(("https", "https://github.com/a/b".to_owned()))
        );
        assert_eq!(fallback("ssh", "git@github.com:a/b.git", "", &found), None);
        let url = "https://github.com/a/b.git";
        assert_eq!(
            fallback("auto", url, url, &Value::Null),
            Some(("ssh", "git@github.com:a/b.git".to_owned()))
        );
        assert_eq!(fallback("https", url, url, &Value::Null), None);
        assert_eq!(
            fallback("auto", "/srv/b.git", "/srv/b.git", &Value::Null),
            None
        );
    }

    #[test]
    fn credentials_are_not_shown() {
        assert_eq!(
            redacted("https://me:secret@host.test/a.git?token=x"),
            "https://host.test/a.git"
        );
        assert_eq!(redacted("git@host.test:a/b"), "git@host.test:a/b");
        assert_eq!(
            without_credentials("fatal: unable to access 'https://x:y@host.test/a?k=v'"),
            "fatal: unable to access 'https://host.test/a'"
        );
    }

    #[test]
    fn a_destination_is_resolved_as_typed() {
        let (cwd, home) = (Path::new("/srv/here"), Path::new("/home/me"));
        assert_eq!(
            resolved(cwd, home, "~/code/x"),
            Path::new("/home/me/code/x")
        );
        assert_eq!(resolved(cwd, home, "../y/./z"), Path::new("/srv/y/z"));
        assert_eq!(resolved(cwd, home, "/abs"), Path::new("/abs"));
    }
}
