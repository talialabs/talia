//! GitLab over `glab` (`GitLabCli.ts`): the login is `glab`'s own. Merge
//! requests of a branch, and opening one.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use regex::Regex;
use serde_json::Value;
use talia_git::{GitDriver, Invoke, Output};
use talia_kernel::{CloneUrls, PublishedHead};
use talia_prims::{Clock, DateTimeUtc};

use crate::github::{HeadPullRequest, State, Wanted};
use crate::tool::{Tool, Unrun};
use crate::{discovery, remote};

const TIMEOUT: Duration = Duration::from_secs(30);
/// `glab auth status`, when asked which host a publish goes to.
const STATUS_TIMEOUT: Duration = Duration::from_secs(5);
const STATUS_MAX_BYTES: usize = 8_000;
/// A job's log is long.
const LOG_TIMEOUT: Duration = Duration::from_secs(60);
/// GitLab allows ~1M-character descriptions, and `glab`'s escaping grows them.
const MAX_BYTES: usize = 8_000_000;
/// The login of `glab`'s default host, which it would send to whichever host a
/// command resolves to.
const TOKEN_VARIABLES: [&str; 3] = ["GITLAB_TOKEN", "GITLAB_ACCESS_TOKEN", "OAUTH_TOKEN"];

/// Why `glab` failed. What it printed goes nowhere else.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum GlabError {
    #[error("GitLab CLI (`glab`) is required but not available on PATH.")]
    Missing,
    #[error("GitLab CLI is not authenticated. Run `glab auth login` and retry.")]
    SignedOut,
    #[error("GitLab API rate limit exceeded.")]
    RateLimited,
    #[error("Merge request not found.")]
    NotFound,
    #[error("GitLab CLI command failed.")]
    Failed,
    #[error("GitLab CLI returned a response that could not be read.")]
    Unreadable,
}

impl GlabError {
    pub(crate) fn tag(self) -> &'static str {
        match self {
            Self::Missing => "GitLabCliUnavailableError",
            Self::SignedOut => "GitLabCliAuthenticationError",
            Self::RateLimited => "GitLabCliRateLimitError",
            Self::NotFound => "GitLabMergeRequestNotFoundError",
            Self::Failed => "GitLabCliCommandError",
            Self::Unreadable => "GitLabMergeRequestListDecodeError",
        }
    }

    fn unrun(error: Unrun) -> Self {
        match error {
            Unrun::Missing => Self::Missing,
            Unrun::TooMuch => Self::Unreadable,
            Unrun::Unstarted | Unrun::Failed => Self::Failed,
        }
    }

    /// `classifyNonZeroExit` with `classifyGlabFailure`.
    fn said(stderr: &str) -> Self {
        let said = stderr.to_lowercase();
        let any = |of: &[&str]| of.iter().any(|it| said.contains(it));
        if any(&[
            "glab auth login",
            "invalid_grant",
            "authentication failed",
            "not logged in",
            "no oauth token",
            "unauthorized",
        ]) {
            Self::SignedOut
        } else if any(&[
            "api rate limit",
            "rate limit exceeded",
            "secondary rate limit",
            "too many requests",
            "http 429",
        ]) {
            Self::RateLimited
        } else if said.contains("not found") || said.contains("(http 404)") {
            Self::NotFound
        } else {
            Self::Failed
        }
    }
}

/// Why no project came of a publish.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unmade {
    /// None was made.
    Refused,
    /// The request that makes it got no clear answer, so it may be there.
    Unsure,
}

/// Whether `glab`'s words are GitLab, or `glab` itself, turning a request down
/// before it did anything: a 4xx, or no sign-in to send it with.
fn turned_down(stderr: &str) -> bool {
    let said = stderr.to_lowercase();
    let unsigned = ["glab auth login", "no oauth token", "not logged in"];
    if unsigned.iter().any(|it| said.contains(it)) {
        return true;
    }
    // 408 is a request the server gave up waiting for.
    said.split("(http ").skip(1).any(|rest| {
        let status = rest.split(')').next().and_then(|code| code.parse().ok());
        status.is_some_and(|status: u16| (400..500).contains(&status) && status != 408)
    })
}

/// `host` or `host:port` of a host named as a URL.
fn host_of(value: &str) -> String {
    let lower = talia_prims::js::trim(value).to_lowercase();
    let bare = lower
        .split_once("://")
        .map_or(lower.as_str(), |(_, rest)| rest);
    bare.split('/').next().unwrap_or_default().to_owned()
}

/// A host as `glab` names one, with a port or without (`HOST_LINE_PATTERN`).
fn is_host_line(text: &str) -> bool {
    let pattern = r"(?i)^(?:[a-z0-9](?:[a-z0-9.-]*[a-z0-9])?|\[[a-f0-9:.]+\])(?::\d+)?$";
    Regex::new(pattern).is_ok_and(|pattern| pattern.is_match(text))
}

/// The host a reference names when it is a URL, port and all, which `glab`
/// goes to whatever the checkout's remotes say (`callerNamedHost`).
fn host_named(reference: &str) -> Option<String> {
    let lower = reference.to_lowercase();
    let url = lower.starts_with("http://") || lower.starts_with("https://");
    url.then(|| host_of(reference))
}

/// The host of a remote URL, without a port or login.
fn remote_host(url: &str) -> Option<String> {
    if let Some((_, rest)) = url.split_once("://") {
        let authority = rest.split('/').next()?;
        let host = authority.rsplit('@').next()?.split(':').next()?;
        return (!host.is_empty()).then(|| host.to_lowercase());
    }
    let (login, _) = url.split_once(':')?;
    if login.contains('/') {
        return None;
    }
    let host = login.rsplit('@').next()?;
    (!host.is_empty()).then(|| host.to_lowercase())
}

/// `feature` of `owner:feature`.
fn branch_of(selector: &str) -> (Option<&str>, &str) {
    let selector = talia_prims::js::trim(selector);
    match selector.split_once(':') {
        Some((owner, branch)) if !owner.is_empty() && !branch.trim().is_empty() => {
            (Some(owner), branch.trim())
        }
        _ => (None, selector),
    }
}

pub(crate) fn encoded(path: &str) -> String {
    url::form_urlencoded::byte_serialize(path.as_bytes()).collect::<String>()
}

fn non_empty(value: &Value) -> Option<&str> {
    let value = talia_prims::js::trim(value.as_str()?);
    (!value.is_empty()).then_some(value)
}

fn project_path(project: &Value) -> Option<String> {
    let namespace = &project["namespace"];
    non_empty(&project["path_with_namespace"])
        .or_else(|| non_empty(&project["pathWithNamespace"]))
        .or_else(|| non_empty(&namespace["full_path"]))
        .or_else(|| non_empty(&namespace["fullPath"]))
        .or_else(|| non_empty(&namespace["path"]))
        .map(str::to_owned)
}

/// One merge request of `glab`'s JSON; `None` for one that cannot be used.
/// The second value is a fork's source project that is named only by its id.
fn merge_request(raw: &Value) -> Option<(HeadPullRequest, Option<i64>)> {
    let number = raw["iid"].as_i64().filter(|number| *number > 0)?;
    let source = project_path(&raw["source_project"]);
    let target = project_path(&raw["target_project"]);
    let ids = (
        raw["source_project_id"].as_i64(),
        raw["target_project_id"].as_i64(),
    );
    let cross = match (ids, &source, &target) {
        ((Some(source), Some(target)), ..) => Some(source != target),
        (_, Some(source), Some(target)) => Some(!source.eq_ignore_ascii_case(target)),
        _ => None,
    };
    let state = match raw["state"].as_str().map(|s| s.trim().to_lowercase()) {
        Some(state) if state == "merged" => State::Merged,
        Some(state) if state == "closed" => State::Closed,
        _ => State::Open,
    };
    let owner = source
        .as_deref()
        .and_then(|path| path.split('/').next())
        .map(str::to_owned);
    let unresolved = ids.0.filter(|_| cross == Some(true) && source.is_none());
    let found = HeadPullRequest {
        number,
        title: non_empty(&raw["title"])?.to_owned(),
        url: non_empty(&raw["web_url"])?.to_owned(),
        base_ref: non_empty(&raw["target_branch"])?.to_owned(),
        head_ref: non_empty(&raw["source_branch"])?.to_owned(),
        head_sha: non_empty(&raw["sha"]).map(str::to_owned),
        state,
        is_draft: raw["draft"] == true || raw["work_in_progress"] == true,
        updated_at: raw["updated_at"]
            .as_str()
            .and_then(DateTimeUtc::parse)
            .map(DateTimeUtc::millis),
        closed_at: raw["closed_at"].as_str().map(str::to_owned),
        merged_at: raw["merged_at"].as_str().map(str::to_owned),
        is_cross_repository: cross,
        head_repository: source,
        head_owner: owner,
    };
    Some((found, unresolved))
}

/// A project's path and where it is cloned from. As upstream, its page is the
/// HTTPS address.
fn cloned_from(project: &Value) -> Result<(String, CloneUrls), GlabError> {
    let text = |key: &str| {
        let text = non_empty(&project[key]).map(str::to_owned);
        text.ok_or(GlabError::Unreadable)
    };
    let urls = CloneUrls {
        https: text("web_url")?,
        ssh: text("ssh_url_to_repo")?,
    };
    Ok((text("path_with_namespace")?, urls))
}

impl HeadPullRequest {
    /// Says where a head is that is in the project at `path`.
    fn name_head(&mut self, path: Option<String>) {
        if let Some(path) = path {
            self.head_owner = path.split('/').next().map(str::to_owned);
            self.head_repository = Some(path);
        }
    }
}

pub(crate) struct Glab {
    env: HashMap<String, String>,
    git: GitDriver,
    clock: Arc<dyn Clock>,
}

impl Glab {
    pub(crate) fn new(env: HashMap<String, String>, git: GitDriver, clock: Arc<dyn Clock>) -> Self {
        Self { env, git, clock }
    }

    /// The host `glab` takes when nothing names one (`defaultHost`).
    fn default_host(&self) -> String {
        let set = self.env.get("GITLAB_HOST").map(String::as_str);
        let set = set.filter(|host| !host.trim().is_empty());
        host_of(set.unwrap_or("gitlab.com"))
    }

    /// The GitLab a repository published from `cwd` would be made on
    /// (`publishHost`): `glab`'s configured host for a folder without remotes,
    /// else the one host every remote names, if `glab` names it alone. `None`
    /// when that cannot be told.
    pub(crate) async fn publish_host(&self, cwd: &str) -> Option<String> {
        // Push URLs count too.
        let args = ["remote", "-v"];
        let operation = "GitLabSourceControlProvider.publishHost.remotes";
        let remotes = Invoke::new(operation, Path::new(cwd), args);
        let remotes = self.git.run(remotes).await.ok()?.stdout;
        let remotes = talia_prims::js::trim(&remotes);
        if remotes.is_empty() {
            let args = ["config", "get", "host"];
            let printed = self.run(cwd, &args, None).await.ok()?;
            let host = Some(printed.as_str()).filter(|host| !host.is_empty());
            // A `GITLAB_HOST` that is a URL is printed as one.
            let host = host_of(host.unwrap_or("gitlab.com"));
            return is_host_line(&host).then_some(host);
        }
        let hosts: HashSet<Option<String>> = remotes
            .lines()
            .map(|line| remote::remote_host(line.split_whitespace().nth(1).unwrap_or_default()))
            .collect();
        if hosts.len() != 1 || hosts.contains(&None) {
            return None;
        }
        let cleared = TOKEN_VARIABLES.map(|name| (name, ""));
        let tool = Tool {
            program: "glab",
            args: ["auth", "status"].map(OsString::from).to_vec(),
            env: &self.env,
            set: &cleared,
            cwd,
            stdin: None,
            timeout: STATUS_TIMEOUT,
            max_bytes: STATUS_MAX_BYTES,
        };
        let status = tool.run_cut(self.clock.as_ref()).await.ok()?;
        if status.stdout_truncated || status.stderr_truncated {
            return None;
        }
        let said = format!("{}\n{}", status.stdout, status.stderr);
        match discovery::gitlab_hosts(&said).as_slice() {
            [(host, _)] => Some(host.clone()).filter(|host| hosts.contains(&Some(host.clone()))),
            _ => None,
        }
    }

    /// The host of the account discovery reports, asked in `cwd`, the server's.
    pub(crate) async fn account_host(&self, cwd: &Path) -> Option<String> {
        discovery::gitlab_account_host(&self.env, Arc::clone(&self.clock), cwd).await
    }

    /// Whether the environment's token would reach another host than its own:
    /// one of those named, else one of the checkout's remotes.
    async fn withholds_token(&self, cwd: &str, named: &[&str]) -> bool {
        let set = |name: &str| {
            self.env
                .get(name)
                .is_some_and(|value| !value.trim().is_empty())
        };
        if !TOKEN_VARIABLES.iter().any(|name| set(name)) {
            return false;
        }
        let default = self.default_host();
        if !named.is_empty() {
            return named.iter().any(|host| host_of(host) != default);
        }
        // A remote's port is SSH's or the web's, and says nothing about the API.
        let default = default.split(':').next().unwrap_or_default();
        match self.git.list_remotes(Path::new(cwd)).await {
            Ok(remotes) => remotes
                .iter()
                .filter_map(|remote| remote_host(&remote.url))
                .any(|host| host != default),
            Err(_) => true,
        }
    }

    /// What `glab` printed, run in `cwd`.
    async fn run(
        &self,
        cwd: &str,
        args: &[&str],
        stdin: Option<&str>,
    ) -> Result<String, GlabError> {
        self.execute(cwd, None, args, stdin).await
    }

    /// `glab` of `host`, when the caller knows which it means. For a command
    /// about no merge request, whose "not found" is only a failed command.
    async fn execute(
        &self,
        cwd: &str,
        host: Option<&str>,
        args: &[&str],
        stdin: Option<&str>,
    ) -> Result<String, GlabError> {
        let done = self.spawn(cwd, host, None, args, stdin).await;
        done.map_err(|error| match error {
            GlabError::NotFound => GlabError::Failed,
            error => error,
        })
    }

    /// A command about the merge request `reference` names, which as a URL
    /// carries a host of its own.
    pub(crate) async fn about(
        &self,
        cwd: &str,
        reference: &str,
        args: &[&str],
    ) -> Result<String, GlabError> {
        let named = host_named(reference);
        self.about_host(cwd, named.as_deref(), args).await
    }

    /// The same for a caller that has read the host out of what it was given,
    /// so that the host asked and the host the token is judged by are one.
    pub(crate) async fn about_host(
        &self,
        cwd: &str,
        named: Option<&str>,
        args: &[&str],
    ) -> Result<String, GlabError> {
        self.spawn(cwd, None, named, args, None).await
    }

    /// `glab` of `host`, keeping what kind of failure it was.
    pub(crate) async fn command(
        &self,
        cwd: &str,
        host: &str,
        args: &[&str],
        stdin: Option<&str>,
    ) -> Result<String, GlabError> {
        self.spawn(cwd, Some(host), None, args, stdin).await
    }

    /// The first `max` bytes of what `glab` printed, as they are, and whether
    /// there was more.
    pub(crate) async fn start_of(
        &self,
        cwd: &str,
        host: &str,
        args: &[&str],
        max: usize,
    ) -> Result<(String, bool), GlabError> {
        let mut set = vec![("GITLAB_HOST", host)];
        if self.withholds_token(cwd, &[host]).await {
            set.extend(TOKEN_VARIABLES.map(|name| (name, "")));
        }
        let tool = Tool {
            program: "glab",
            args: args.iter().map(OsString::from).collect(),
            env: &self.env,
            set: &set,
            cwd,
            stdin: None,
            timeout: LOG_TIMEOUT,
            max_bytes: max,
        };
        let output = tool.run_cut(self.clock.as_ref()).await;
        let output = output.map_err(GlabError::unrun)?;
        if output.code != Some(0) {
            return Err(GlabError::said(&output.stderr));
        }
        Ok((output.stdout, output.stdout_truncated))
    }

    async fn spawn(
        &self,
        cwd: &str,
        host: Option<&str>,
        named: Option<&str>,
        args: &[&str],
        stdin: Option<&str>,
    ) -> Result<String, GlabError> {
        let output = self.output(cwd, host, named, args, stdin).await;
        let output = output.map_err(GlabError::unrun)?;
        if output.code != Some(0) {
            return Err(GlabError::said(&output.stderr));
        }
        Ok(output.stdout.trim().to_owned())
    }

    /// One run of `glab`, however it ended.
    async fn output(
        &self,
        cwd: &str,
        host: Option<&str>,
        named: Option<&str>,
        args: &[&str],
        stdin: Option<&str>,
    ) -> Result<Output, Unrun> {
        let named: Vec<&str> = host.into_iter().chain(named).collect();
        let mut set: Vec<(&str, &str)> =
            host.map(|host| ("GITLAB_HOST", host)).into_iter().collect();
        if self.withholds_token(cwd, &named).await {
            set.extend(TOKEN_VARIABLES.map(|name| (name, "")));
        }
        let tool = Tool {
            program: "glab",
            args: args.iter().map(OsString::from).collect(),
            env: &self.env,
            set: &set,
            cwd,
            stdin,
            timeout: TIMEOUT,
            max_bytes: MAX_BYTES,
        };
        tool.run(self.clock.as_ref()).await
    }

    async fn json(&self, cwd: &str, args: &[&str]) -> Result<Value, GlabError> {
        let printed = self.run(cwd, args, None).await?;
        serde_json::from_str(&printed).map_err(|_| GlabError::Unreadable)
    }

    /// What `glab` printed for `path` of the API of `host`, which a message
    /// named: the environment's token stays with its own host.
    pub(crate) async fn linked(&self, cwd: &str, host: &str, path: &str) -> Option<String> {
        let args = ["api", "--hostname", host, path];
        self.spawn(cwd, None, Some(host), &args, None).await.ok()
    }

    /// What GitLab says at `path` of `host`'s API.
    pub(crate) async fn api(&self, cwd: &str, host: &str, path: &str) -> Result<Value, GlabError> {
        let args = ["api", path];
        let printed = self.execute(cwd, Some(host), &args, None).await?;
        serde_json::from_str(&printed).map_err(|_| GlabError::Unreadable)
    }

    /// What `host`'s GraphQL answers `query`. The document goes over standard
    /// input, which keeps it out of the process list.
    pub(crate) async fn graphql(
        &self,
        cwd: &str,
        host: &str,
        query: &str,
        variables: Value,
    ) -> Result<Value, GlabError> {
        let args = [
            "api",
            "graphql",
            "--method",
            "POST",
            "--input",
            "-",
            "--header",
            "Content-Type: application/json",
        ];
        let body = serde_json::json!({ "query": query, "variables": variables }).to_string();
        let body = Some(body.as_str());
        let printed = self.execute(cwd, Some(host), &args, body).await?;
        serde_json::from_str(&printed).map_err(|_| GlabError::Unreadable)
    }

    /// The path of the project a merge request names only by its id.
    async fn source_path(&self, cwd: &str, id: i64) -> Option<String> {
        let project = self.json(cwd, &["api", &format!("projects/{id}")]).await;
        project.ok().as_ref().and_then(project_path)
    }

    /// The merge request `reference` names, a number or its URL
    /// (`getMergeRequest`).
    pub(crate) async fn merge_request_named(
        &self,
        cwd: &str,
        reference: &str,
    ) -> Result<HeadPullRequest, GlabError> {
        let args = ["mr", "view", "--output", "json", "--", reference];
        let printed = self.about(cwd, reference, &args).await?;
        let raw = serde_json::from_str(&printed).map_err(|_| GlabError::Unreadable)?;
        let (mut request, source) = merge_request(&raw).ok_or(GlabError::Unreadable)?;
        if let Some(id) = source {
            request.name_head(self.source_path(cwd, id).await);
        }
        Ok(request)
    }

    /// Where a project is cloned from (`getRepositoryCloneUrls`).
    pub(crate) async fn clone_urls(
        &self,
        cwd: &str,
        repository: &str,
    ) -> Result<CloneUrls, GlabError> {
        let path = format!("projects/{}", encoded(repository));
        let project = self.json(cwd, &["api", &path]).await?;
        Ok(cloned_from(&project)?.1)
    }

    /// Checks a merge request's branch out in `cwd` (`checkoutMergeRequest`).
    pub(crate) async fn check_out(&self, cwd: &str, reference: &str) -> Result<(), GlabError> {
        let args = ["mr", "checkout", "--", reference];
        self.about(cwd, reference, &args).await.map(drop)
    }

    /// The merge requests whose source branch is `selector`'s
    /// (`listMergeRequests`).
    pub(crate) async fn merge_requests(
        &self,
        cwd: &str,
        selector: &str,
        wanted: Wanted,
        limit: u32,
    ) -> Result<Vec<HeadPullRequest>, GlabError> {
        let (_, branch) = branch_of(selector);
        let per_page = limit.to_string();
        let mut args = vec!["mr", "list", "--source-branch", branch];
        if wanted == Wanted::All {
            args.push("--all");
        }
        args.extend(["--per-page", &per_page, "--output", "json"]);
        let printed = self.run(cwd, &args, None).await?;
        if printed.is_empty() {
            return Ok(Vec::new());
        }
        let listed: Vec<Value> =
            serde_json::from_str(&printed).map_err(|_| GlabError::Unreadable)?;
        let mut found = Vec::new();
        let mut paths: HashMap<i64, Option<String>> = HashMap::new();
        for (mut request, source_id) in listed.iter().filter_map(merge_request) {
            if let Some(id) = source_id {
                let path = match paths.get(&id) {
                    Some(known) => known.clone(),
                    None => {
                        let read = self.source_path(cwd, id).await;
                        paths.insert(id, read.clone());
                        read
                    }
                };
                request.name_head(path);
            }
            found.push(request);
        }
        found.truncate(limit as usize);
        Ok(found)
    }

    pub(crate) async fn default_branch(&self, cwd: &str) -> Result<Option<String>, GlabError> {
        let project = self.json(cwd, &["api", "projects/:fullpath"]).await?;
        Ok(non_empty(&project["default_branch"]).map(str::to_owned))
    }

    /// Makes a project at `path` on `host`, in the group it names when it
    /// names one (`createRepository`). Every call is told the host. Answers
    /// the path GitLab gave it.
    pub(crate) async fn create_repository(
        &self,
        cwd: &str,
        host: &str,
        path: &str,
        visibility: &str,
    ) -> Result<(String, CloneUrls), Unmade> {
        let parts: Vec<&str> = path
            .split('/')
            .map(talia_prims::js::trim)
            .filter(|part| !part.is_empty())
            .collect();
        let Some((name, groups)) = parts.split_last() else {
            return Err(Unmade::Refused);
        };
        // `glab` rejects ports and IPv6 in `--hostname` and takes them in
        // `GITLAB_HOST`.
        let in_environment = host.contains(':');
        let set = in_environment.then_some(host);
        // The default host named is no other host: the checkout's remotes
        // still decide whether the environment's token goes along.
        let named = Some(host).filter(|host| *host != self.default_host());
        let api: &[&str] = match in_environment {
            true => &["api"],
            false => &["api", "--hostname", host],
        };
        let fields = [
            format!("path={name}"),
            format!("name={name}"),
            format!("visibility={visibility}"),
        ];
        let mut namespace = None;
        if !groups.is_empty() {
            let asked = groups.join("/");
            let group = format!("namespaces/{}", encoded(&asked));
            let args = [api, &[group.as_str()]].concat();
            let printed = self.spawn(cwd, set, named, &args, None).await;
            let printed = printed.map_err(|_| Unmade::Refused)?;
            let found: Value = serde_json::from_str(&printed).map_err(|_| Unmade::Refused)?;
            // GitLab reads a name of digits as an id, which is another group's.
            let path = found["full_path"].as_str();
            if !path.is_some_and(|path| path.to_lowercase() == asked.to_lowercase()) {
                return Err(Unmade::Refused);
            }
            let id = found["id"].as_i64().ok_or(Unmade::Refused)?;
            namespace = Some(format!("namespace_id={id}"));
        }
        let mut args = [api, &["--method", "POST", "projects"]].concat();
        for field in fields.iter().chain(&namespace) {
            args.extend(["--raw-field", field.as_str()]);
        }
        let output = match self.output(cwd, set, named, &args, None).await {
            Ok(output) => output,
            Err(Unrun::Missing) => return Err(Unmade::Refused),
            Err(_) => return Err(Unmade::Unsure),
        };
        if output.code != Some(0) {
            return Err(match turned_down(&output.stderr) {
                true => Unmade::Refused,
                false => Unmade::Unsure,
            });
        }
        let made = serde_json::from_str(output.stdout.trim()).ok();
        let made = made.and_then(|made| cloned_from(&made).ok());
        made.ok_or(Unmade::Unsure)
    }

    /// Opens a merge request (`createMergeRequest`). The description goes in
    /// on stdin: a confined `glab` cannot open the server's files.
    pub(crate) async fn create(
        &self,
        cwd: &str,
        head: &PublishedHead,
        base: &str,
        title: &str,
        body: &str,
        draft: bool,
    ) -> Result<(), GlabError> {
        let mut project = ":fullpath".to_owned();
        let mut target = None;
        if let Some(owner) = head.owner.as_deref().filter(|_| head.cross_repository) {
            let own = self.json(cwd, &["api", "projects/:fullpath"]).await?;
            let id = own["id"].as_i64().ok_or(GlabError::Unreadable)?;
            let name = non_empty(&own["path"]).ok_or(GlabError::Unreadable)?;
            let source = head
                .repository
                .clone()
                .unwrap_or_else(|| format!("{owner}/{name}"));
            project = encoded(&source);
            target = Some(format!("target_project_id={id}"));
        }
        let path = format!("projects/{project}/merge_requests");
        let source_branch = format!("source_branch={}", head.head_branch);
        let target_branch = format!("target_branch={base}");
        // The endpoint has no draft attribute: GitLab reads the mark off the title.
        let start = title.trim_start().to_lowercase();
        let marked = ["[draft]", "(draft)", "draft:"]
            .iter()
            .any(|mark| start.starts_with(mark));
        let title = match draft && !marked {
            true => format!("title=Draft: {title}"),
            false => format!("title={title}"),
        };
        let mut args = vec![
            "api",
            "--method",
            "POST",
            &path,
            "--raw-field",
            &source_branch,
            "--raw-field",
            &target_branch,
        ];
        if let Some(target) = &target {
            args.extend(["--raw-field", target.as_str()]);
        }
        args.extend(["--raw-field", &title, "--field", "description=@-"]);
        self.run(cwd, &args, Some(body)).await.map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_is_read_from_a_remote() {
        for url in [
            "git@GitLab.example.com:group/app.git",
            "https://user@gitlab.example.com:8443/group/app.git",
            "ssh://git@gitlab.example.com/group/app",
        ] {
            assert_eq!(
                remote_host(url).as_deref(),
                Some("gitlab.example.com"),
                "{url}"
            );
        }
        assert_eq!(remote_host("/srv/repos/app.git"), None);
        assert_eq!(host_of("https://GitLab.com/"), "gitlab.com");
    }
}
