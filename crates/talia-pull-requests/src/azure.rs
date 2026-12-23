//! Azure DevOps, over `az` and its DevOps extension (`AzureDevOpsCli`).
//! `az` reads an argument that starts with `@` as a file of this machine, so
//! such a value goes over standard input or through a file of our own.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::Path;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use regex::Regex;
use serde_json::Value;
use talia_git::{GitDriver, Invoke, Output};
use talia_prims::Clock;
use tempfile::TempDir;
use url::Url;

use crate::azure_diff::{blob_item, blob_zip};
use crate::azure_json::{
    Change, Item, Iteration, Location, Pull, changes, checks, item, iterations, labels, pull,
    pull_list, threads, viewer,
};
use crate::remote::encode_component;
use crate::tool::{Tool, Unrun};

/// Endpoint security that scans each of the files `az` opens can make it take a
/// minute to start.
const TIMEOUT: Duration = Duration::from_secs(120);
/// Upstream's default output budget.
pub(crate) const MAX_BYTES: usize = 1024 * 1024;

/// Why `az` gave no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum AzError {
    #[error(
        "Azure CLI (`az`) with the Azure DevOps extension is required but not available on PATH."
    )]
    Missing,
    #[error("Azure DevOps CLI is not authenticated. Run `az devops login` and retry.")]
    Auth,
    #[error("Azure DevOps API rate limit exceeded.")]
    RateLimit,
    #[error("Pull request not found. Check the PR number or URL and try again.")]
    NotFound,
    #[error("Azure DevOps CLI command failed.")]
    Failed,
    #[error("Azure CLI returned an unreadable {0} response.")]
    Unreadable(&'static str),
    #[error("Azure DevOps returned no branch or link for the pull request.")]
    Incomplete,
    #[error("Azure CLI could not name the signed-in account. Run `az login` and retry.")]
    NoViewer,
}

impl AzError {
    /// Upstream's name for the failure.
    pub(crate) fn reason(self) -> &'static str {
        match self {
            Self::Missing => "missing-tool",
            Self::Auth => "unauthenticated",
            Self::RateLimit => "rate-limited",
            Self::NotFound => "not-found",
            _ => "failed",
        }
    }

    /// Whether the failure is of one request, which another read may answer.
    pub(crate) fn is_of_the_request(self) -> bool {
        matches!(self, Self::NotFound | Self::Failed | Self::Unreadable(_))
    }
}

fn pattern(source: &str) -> Option<Regex> {
    Regex::new(source).ok()
}

static SCP: LazyLock<Option<Regex>> = LazyLock::new(|| pattern(r"(?s)^(?:[^@/]+@)?([^/:]+):(.+)$"));
static LEGACY_HOST: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"^([^.]+)\.visualstudio\.com$"));
static LABEL: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"^[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?$"));
static REMOTE_LINE: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"^(\S+)\t(\S+(?: +\S+)*?) \((fetch|push)\)(?: \[[^\[\]]+\])?$"));
/// How a refusal of Azure DevOps itself starts.
static SERVICE_CODE: LazyLock<Option<Regex>> = LazyLock::new(|| pattern(r"\b(?:TF|VS)\d{5,6}"));
static SIGN_IN: LazyLock<Option<Regex>> = LazyLock::new(|| pattern(r"please run '?az login'?"));

/// What a remote says of its repository (`scopeFromRemoteUrl`).
pub(crate) struct Scope {
    pub(crate) organization: String,
    pub(crate) project: String,
    pub(crate) repository: String,
}

pub(crate) fn scope_of(remote: &str) -> Option<Scope> {
    let scp = SCP.as_ref().and_then(|scp| scp.captures(remote));
    let spelled = match scp {
        Some(found) if !remote.contains("://") => format!("ssh://{}/{}", &found[1], &found[2]),
        _ => remote.to_owned(),
    };
    let url = Url::parse(&spelled).ok()?;
    if url.query().is_some() || url.fragment().is_some() {
        return None;
    }
    let host = url.host_str()?;
    let legacy = host.ends_with(".visualstudio.com");
    let path = url.path().strip_prefix('/').unwrap_or(url.path());
    let mut parts = path
        .trim_end_matches('/')
        .split('/')
        .map(|part| talia_prims::js::decode_uri_component(part).ok())
        .collect::<Option<Vec<String>>>()?;
    let next = |parts: &mut Vec<String>| (!parts.is_empty()).then(|| parts.remove(0));
    let organization = match url.scheme() {
        "ssh" if host == "ssh.dev.azure.com" || host == "vs-ssh.visualstudio.com" => {
            if parts.len() != 4 || next(&mut parts)? != "v3" {
                return None;
            }
            next(&mut parts)?
        }
        "https" => {
            let organization = if host == "dev.azure.com" {
                next(&mut parts)?
            } else {
                let found = LEGACY_HOST.as_ref()?.captures(host)?;
                if parts
                    .first()
                    .is_some_and(|first| first.eq_ignore_ascii_case("defaultcollection"))
                {
                    parts.remove(0);
                }
                found[1].to_owned()
            };
            if parts.len() == 2 && parts[0] == "_git" && !parts[1].is_empty() {
                parts.insert(0, parts[1].clone());
            }
            if parts.len() != 3 || parts[1] != "_git" {
                return None;
            }
            parts.remove(1);
            organization
        }
        _ => return None,
    };
    let [project, repository] = <[String; 2]>::try_from(parts).ok()?;
    let unfit = |part: &String| {
        part.is_empty()
            || part.starts_with('@')
            || part.contains(|c: char| c.is_control() || c == '/' || c == '\\')
    };
    if [&organization, &project, &repository]
        .into_iter()
        .any(unfit)
        || legacy && !LABEL.as_ref()?.is_match(&organization)
    {
        return None;
    }
    // `az` keys an organization's credentials by the family of its host.
    let organization = match legacy {
        true => format!("https://{organization}.visualstudio.com"),
        false => format!("https://dev.azure.com/{}", encode_component(&organization)),
    };
    Some(Scope {
        organization,
        project,
        repository,
    })
}

/// The remote that scopes `az` (`primaryRemoteUrl`): `origin`, else the first
/// that names an Azure repository.
fn primary_remote(listing: &str) -> Option<String> {
    if !listing.ends_with('\n') {
        return None;
    }
    let mut remotes: Vec<(String, String)> = Vec::new();
    for line in listing.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let found = REMOTE_LINE.as_ref()?.captures(line)?;
        if &found[3] == "fetch" && !remotes.iter().any(|(name, _)| name == &found[1]) {
            remotes.push((found[1].to_owned(), found[2].to_owned()));
        }
    }
    let origin = remotes.iter().find(|(name, _)| name == "origin");
    origin
        .or_else(|| remotes.iter().find(|(_, url)| scope_of(url).is_some()))
        .map(|(_, url)| url.clone())
}

/// `textOption`: an option and its value, and what goes over standard input.
pub(crate) fn option(name: &str, value: &str) -> (String, Option<String>) {
    match value.starts_with('@') {
        true => (format!("{name}=@-"), Some(value.to_owned())),
        false => (format!("{name}={value}"), None),
    }
}

/// `classifyNonZeroExit` with `classifyAzFailure`.
fn classify(stderr: &str) -> AzError {
    let said = stderr.to_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|needle| said.contains(needle));
    if has(&[
        "az devops login",
        "authentication failed",
        "not logged in",
        "no oauth token",
        "unauthorized",
    ]) || SIGN_IN.as_ref().is_some_and(|sign| sign.is_match(&said))
    {
        AzError::Auth
    } else if has(&[
        "tf400733",
        "api rate limit",
        "rate limit exceeded",
        "secondary rate limit",
        "too many requests",
        "http 429",
    ]) {
        AzError::RateLimit
    } else if said.contains("pull request") && has(&["not found", "does not exist"]) {
        AzError::NotFound
    } else {
        AzError::Failed
    }
}

/// Why `az` made no repository.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unmade {
    Refused,
    /// `az` knows of no organization or project to make it in.
    Placeless,
    /// The request that makes it got no clear answer, so it may be there.
    Unsure,
}

/// What a failed `az repos create` says of the repository. Only what `az` finds
/// wrong before it asks, and an answer with a code of Azure DevOps
/// ("TF400948: A Git repository with the name … already exists."), says that
/// none was made. A code beside a timeout or an internal error does not.
fn unmade(code: Option<i32>, stderr: &str) -> Unmade {
    // The words of the extension's `resolve_instance_and_project`.
    let placeless = [
        "--organization must be specified",
        "--project must be specified",
    ];
    if placeless.iter().any(|words| stderr.contains(words)) {
        return Unmade::Placeless;
    }
    let said = stderr.to_lowercase();
    let unclear = ["internal error", "timeout", "timed out"];
    let answered = SERVICE_CODE.as_ref().is_some_and(|it| it.is_match(stderr))
        && !unclear.iter().any(|words| said.contains(words));
    let unsent = code == Some(2); // Arguments that `az` does not take.
    match classify(stderr) {
        AzError::Auth | AzError::RateLimit => Unmade::Refused,
        _ if answered || unsent => Unmade::Refused,
        _ => Unmade::Unsure,
    }
}

/// The options that every command whose output is read ends with.
pub(crate) const AS_JSON: [&str; 3] = ["--only-show-errors", "--output", "json"];

pub(crate) fn words<const N: usize>(words: [&str; N]) -> Vec<String> {
    words.map(str::to_owned).to_vec()
}

#[derive(Clone)]
pub(crate) struct Az {
    env: Arc<HashMap<String, String>>,
    git: GitDriver,
    clock: Arc<dyn Clock>,
}

impl Az {
    pub(crate) fn new(env: HashMap<String, String>, git: GitDriver, clock: Arc<dyn Clock>) -> Self {
        Self {
            env: Arc::new(env),
            git,
            clock,
        }
    }

    /// What `az` with `args` printed, trimmed.
    pub(crate) async fn run(
        &self,
        cwd: &str,
        remote: Option<&str>,
        args: Vec<String>,
        stdin: Option<&str>,
        max_bytes: usize,
    ) -> Result<String, AzError> {
        let output = self.output(cwd, remote, args, stdin, max_bytes).await;
        let output = output.map_err(|unrun| match unrun {
            Unrun::Missing => AzError::Missing,
            Unrun::TooMuch | Unrun::Unstarted | Unrun::Failed => AzError::Failed,
        })?;
        if output.code != Some(0) {
            return Err(classify(&output.stderr));
        }
        Ok(talia_prims::js::trim(&output.stdout).to_owned())
    }

    /// How `az` with `args` ended. It is scoped to the Azure remote of `cwd`, or
    /// to `remote`, where it would look for itself: a Windows `az` in WSL cannot
    /// read the server's checkout.
    async fn output(
        &self,
        cwd: &str,
        remote: Option<&str>,
        mut args: Vec<String>,
        stdin: Option<&str>,
        max_bytes: usize,
    ) -> Result<Output, Unrun> {
        let detects = args.iter().position(|arg| arg == "--detect");
        let detects = detects.filter(|at| {
            args.first().is_some_and(|first| first != "account")
                && args.get(at + 1).is_some_and(|value| value == "true")
                && !args.iter().any(|arg| {
                    let name = arg.split('=').next().unwrap_or(arg);
                    name == "--organization" || name == "--org"
                })
        });
        if let Some(at) = detects
            && let Some(scope) = self.remote_scope(cwd, remote).await
        {
            let project_command = args[0] == "repos"
                && (args.get(1).is_some_and(|a| a == "show" || a == "create")
                    || args.get(1).is_some_and(|a| a == "pr")
                        && args.get(2).is_some_and(|a| a == "list" || a == "create"));
            let created = args.get(1).is_some_and(|a| a == "create");
            let has = |names: [&str; 2], args: &[String]| {
                args.iter().any(|arg| {
                    let name = arg.split('=').next().unwrap_or(arg);
                    names.contains(&name)
                })
            };
            args[at + 1] = "false".to_owned();
            args.extend(["--organization".to_owned(), scope.organization]);
            if project_command {
                if !has(["--project", "-p"], &args) {
                    args.push(format!("--project={}", scope.project));
                }
                if !created && !has(["--repository", "-r"], &args) {
                    args.push(format!("--repository={}", scope.repository));
                }
            }
        }
        let tool = Tool {
            program: "az",
            args: args.iter().map(OsString::from).collect(),
            env: &self.env,
            set: &[],
            cwd,
            stdin,
            timeout: TIMEOUT,
            max_bytes,
        };
        tool.run(self.clock.as_ref()).await
    }

    /// Runs a command that makes a repository, asked for JSON.
    pub(crate) async fn make(
        &self,
        cwd: &str,
        mut args: Vec<String>,
        stdin: Option<&str>,
        max_bytes: usize,
    ) -> Result<String, Unmade> {
        args.extend(AS_JSON.map(str::to_owned));
        let output = match self.output(cwd, None, args, stdin, max_bytes).await {
            Ok(output) => output,
            Err(Unrun::Missing | Unrun::Unstarted) => return Err(Unmade::Refused),
            Err(Unrun::TooMuch | Unrun::Failed) => return Err(Unmade::Unsure),
        };
        match output.code {
            Some(0) => Ok(output.stdout),
            code => Err(unmade(code, &output.stderr)),
        }
    }

    /// The same, asked for JSON.
    pub(crate) async fn json(
        &self,
        cwd: &str,
        mut args: Vec<String>,
        stdin: Option<&str>,
        max_bytes: usize,
    ) -> Result<String, AzError> {
        args.extend(AS_JSON.map(str::to_owned));
        self.run(cwd, None, args, stdin, max_bytes).await
    }

    async fn remote_scope(&self, cwd: &str, remote: Option<&str>) -> Option<Scope> {
        if let Some(remote) = remote {
            return scope_of(remote);
        }
        let listing = Invoke::new(
            "AzureDevOpsCli.resolveScope",
            Path::new(cwd),
            ["remote", "-v"],
        )
        .allow_failure()
        .timeout(TIMEOUT)
        .max_output(64 * 1024);
        let done = self.git.run(listing).await.ok()?;
        scope_of(&primary_remote(&done.stdout)?)
    }
}

const LIST_BYTES: usize = 16 * MAX_BYTES;
const CHANGES_BYTES: usize = 8 * MAX_BYTES;
const HISTORY_BYTES: usize = 8 * MAX_BYTES;
/// JSON escaping and base64 can pass the size of the decoded file.
const ITEM_BYTES: usize = 4 * MAX_BYTES;
/// A larger batch is left to reads of each file.
const ARCHIVE_BYTES: u64 = 64 * MAX_BYTES as u64;
const BLOB_BYTES: usize = 4 * MAX_BYTES;
const BLOBS_BYTES: usize = 16 * MAX_BYTES;
const API_VERSION: &str = "7.1";
const POLICIES_PER_PAGE: usize = 100;
const MAX_POLICIES: usize = 1000;
const CHANGES_PER_PAGE: u64 = 2000;
/// Counted raw, folders and unreadable rows with the files.
const MAX_CHANGES: u64 = 10_000;

/// What to list of a repository.
pub(crate) struct Wanted<'a> {
    pub repository: &'a str,
    pub state: &'a str,
    pub involvement: &'a str,
    pub viewer: &'a str,
    pub author: Option<&'a str>,
    pub limit: usize,
    /// How many rows have been handed over: Azure has no filter by date.
    pub skip: u64,
}

pub(crate) struct Listed {
    pub items: Vec<Pull>,
    pub truncated: bool,
    /// How many raw rows the items took.
    pub advance: u64,
}

pub(crate) struct Changes {
    pub files: Vec<Change>,
    pub truncated: bool,
}

fn is_blob_id(id: &str) -> bool {
    id.len() == 40 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Az {
    /// The signed-in account, as a row shows its login.
    pub(crate) async fn viewer(&self, cwd: &str) -> Result<String, AzError> {
        match self.account(cwd).await {
            Err(error) if error != AzError::Missing => {}
            named => return named,
        }
        // `az account show` cannot name a token's login; the extension can.
        let mut args = words(["repos", "pr", "list", "--detect", "true"]);
        args.extend(words(["--creator", "me", "--status", "all", "--top", "1"]));
        let printed = self.json(cwd, args, None, MAX_BYTES).await?;
        let printed = if printed.is_empty() { "[]" } else { &printed };
        let author = pull_list(printed).and_then(|batch| {
            let (_, pull) = batch.items.into_iter().next()?;
            pull.author
        });
        let login = author.and_then(|author| author["login"].as_str().map(str::to_owned));
        login.ok_or(AzError::NoViewer)
    }

    async fn account(&self, cwd: &str) -> Result<String, AzError> {
        let args = words(["account", "show", "--query", "user"]);
        let printed = self.json(cwd, args, None, MAX_BYTES).await?;
        let printed = if printed.is_empty() { "null" } else { &printed };
        let named = viewer(printed).map_err(|_| AzError::Unreadable("getViewer"))?;
        named.ok_or(AzError::NoViewer)
    }

    pub(crate) async fn list(&self, cwd: &str, wanted: &Wanted<'_>) -> Result<Listed, AzError> {
        let mut values = vec![("--repository", wanted.repository)];
        let author = wanted.author.map(|author| ("--creator", author));
        match wanted.involvement {
            "authored" => values.push(("--creator", wanted.viewer)),
            "reviewing" => {
                values.push(("--reviewer", wanted.viewer));
                values.extend(author);
            }
            _ => values.extend(author),
        }
        let status = match wanted.state {
            "merged" => "completed",
            "closed" => "abandoned",
            "all" => "all",
            _ => "active",
        };
        let mut found = Listed {
            items: Vec::new(),
            truncated: false,
            advance: 0,
        };
        let mut skip = wanted.skip;
        loop {
            let remaining = wanted.limit.saturating_sub(found.items.len()).max(1);
            let top = remaining + 1;
            // The name, viewer and author come from a remote, Azure and the user.
            let options = TextOptions::new(&values)?;
            let mut args = words(["repos", "pr", "list", "--detect", "true"]);
            args.extend(options.args.iter().cloned());
            args.extend(words(["--status", status, "--include-links"]));
            if skip != 0 {
                args.extend(["--skip".to_owned(), skip.to_string()]);
            }
            args.extend(["--top".to_owned(), top.to_string()]);
            let stdin = options.stdin.as_deref();
            let printed = self.json(cwd, args, stdin, LIST_BYTES).await?;
            if printed.is_empty() {
                return Ok(found);
            }
            let batch = pull_list(&printed).ok_or(AzError::Unreadable("listPullRequests"))?;
            let raw = batch.raw_count;
            let last = batch.items.get(remaining - 1).map(|(at, _)| at + 1);
            let items = batch.items.into_iter().map(|(_, pull)| pull);
            if let Some(consumed) = last {
                found.items.extend(items.take(remaining));
                found.truncated = consumed < raw || raw == top;
                found.advance += consumed as u64;
                return Ok(found);
            }
            found.items.extend(items);
            found.advance += raw as u64;
            if raw < top {
                return Ok(found);
            }
            skip += raw as u64;
        }
    }

    pub(crate) async fn pull(&self, cwd: &str, number: u64) -> Result<Pull, AzError> {
        let mut args = words(["repos", "pr", "show", "--detect", "true", "--id"]);
        args.push(number.to_string());
        let printed = self.json(cwd, args, None, MAX_BYTES).await?;
        let unreadable = AzError::Unreadable("getPullRequest");
        let raw = serde_json::from_str(&printed).map_err(|_| unreadable)?;
        pull(&raw)
            .map_err(|_| unreadable)?
            .ok_or(AzError::Incomplete)
    }

    pub(crate) async fn policy_checks(
        &self,
        cwd: &str,
        number: u64,
        is_draft: bool,
    ) -> Result<Vec<Value>, AzError> {
        let unreadable = AzError::Unreadable("listPolicyChecks");
        let mut found = Vec::new();
        for skip in (0..MAX_POLICIES).step_by(POLICIES_PER_PAGE) {
            let mut args = words(["repos", "pr", "policy", "list", "--detect", "true"]);
            args.extend(["--id".to_owned(), number.to_string()]);
            args.extend(["--top".to_owned(), POLICIES_PER_PAGE.to_string()]);
            args.extend(["--skip".to_owned(), skip.to_string()]);
            let printed = self.json(cwd, args, None, MAX_BYTES).await?;
            let (page, raw) = checks(&printed, is_draft).ok_or(unreadable)?;
            found.extend(page);
            if raw < POLICIES_PER_PAGE {
                // What failed comes first.
                found.sort_by_key(|check| {
                    !matches!(check["status"].as_str(), Some("failure" | "cancelled"))
                });
                return Ok(found);
            }
        }
        Err(unreadable)
    }

    /// `az devops invoke`, which uses the extension's credentials.
    async fn invoke(
        &self,
        cwd: &str,
        resource: &str,
        route: Vec<String>,
        query: Vec<String>,
        max_bytes: usize,
    ) -> Result<String, AzError> {
        let mut args = words(["devops", "invoke", "--detect", "true", "--area", "git"]);
        args.extend(words([
            "--resource",
            resource,
            "--api-version",
            API_VERSION,
        ]));
        args.push("--route-parameters".to_owned());
        args.extend(route);
        if !query.is_empty() {
            args.push("--query-parameters".to_owned());
            args.extend(query);
        }
        self.json(cwd, args, None, max_bytes).await
    }

    pub(crate) async fn threads(
        &self,
        cwd: &str,
        location: &Location,
        number: u64,
    ) -> Result<Vec<Value>, AzError> {
        let route = pull_route(location, number);
        let resource = "pullRequestThreads";
        let printed = self
            .invoke(cwd, resource, route, Vec::new(), HISTORY_BYTES)
            .await?;
        threads(&printed).ok_or(AzError::Unreadable("listThreads"))
    }

    /// `az repos pr show` says `null` for the labels, so they are read here.
    pub(crate) async fn labels(
        &self,
        cwd: &str,
        location: &Location,
        number: u64,
    ) -> Result<Vec<Value>, AzError> {
        let route = pull_route(location, number);
        let resource = "pullRequestLabels";
        let printed = self
            .invoke(cwd, resource, route, Vec::new(), MAX_BYTES)
            .await?;
        labels(&printed).ok_or(AzError::Unreadable("listLabels"))
    }

    pub(crate) async fn iterations(
        &self,
        cwd: &str,
        location: &Location,
        number: u64,
    ) -> Result<Vec<Iteration>, AzError> {
        let route = pull_route(location, number);
        let resource = "pullRequestIterations";
        let printed = self
            .invoke(cwd, resource, route, Vec::new(), HISTORY_BYTES)
            .await?;
        iterations(&printed).ok_or(AzError::Unreadable("listIterations"))
    }

    /// The files of the whole change as of one iteration, from its merge base.
    pub(crate) async fn changes(
        &self,
        cwd: &str,
        location: &Location,
        number: u64,
        iteration: i64,
    ) -> Result<Changes, AzError> {
        let mut files = Vec::new();
        let mut skip = 0;
        loop {
            let mut route = pull_route(location, number);
            route.push(format!("iterationId={iteration}"));
            let query = vec![format!("$top={CHANGES_PER_PAGE}"), format!("$skip={skip}")];
            let resource = "pullRequestIterationChanges";
            let printed = self
                .invoke(cwd, resource, route, query, CHANGES_BYTES)
                .await?;
            let (page, next) =
                changes(&printed).ok_or(AzError::Unreadable("listIterationChanges"))?;
            files.extend(page);
            let truncated = match next {
                None => false,
                Some(next) if next <= skip || next >= MAX_CHANGES => true,
                Some(next) => {
                    skip = next;
                    continue;
                }
            };
            return Ok(Changes { files, truncated });
        }
    }

    pub(crate) async fn item(
        &self,
        cwd: &str,
        location: &Location,
        path: &str,
        commit: &str,
    ) -> Result<Item, AzError> {
        // `az devops invoke` does not escape a query value.
        let slash = if path.starts_with('/') { "" } else { "/" };
        let path = encode_component(&format!("{slash}{path}"));
        let query = vec![
            format!("path={path}"),
            "versionDescriptor.versionType=commit".to_owned(),
            format!("versionDescriptor.version={commit}"),
            "includeContent=true".to_owned(),
            // Encoded content cannot say that it is binary.
            "includeContentMetadata=true".to_owned(),
            // Without it Azure answers with the file's bytes.
            "$format=json".to_owned(),
        ];
        let route = repository_route(location);
        let printed = self.invoke(cwd, "items", route, query, ITEM_BYTES).await?;
        item(&printed).ok_or(AzError::Unreadable("readItemContent"))
    }

    /// Many files in one `az` run, by blob id, keyed by the lowercase id. One
    /// that only Azure's item read decodes, or too large, is left out.
    pub(crate) async fn blobs(
        &self,
        cwd: &str,
        location: &Location,
        ids: &[&str],
    ) -> Result<HashMap<String, Item>, AzError> {
        let mut asked: Vec<&str> = Vec::new();
        let mut keys = HashSet::new();
        // Azure states ids in uppercase and names entries in lowercase.
        for id in ids {
            if is_blob_id(id) && keys.insert(id.to_lowercase()) {
                asked.push(id);
            }
        }
        if asked.is_empty() {
            return Ok(HashMap::new());
        }
        let unreadable = AzError::Unreadable("readBlobs");
        let folder = tempfile::Builder::new()
            .prefix("t3-azure-blobs-")
            .tempdir()
            .map_err(|_| unreadable)?;
        let request = folder.path().join("ids.json");
        // `invoke` overwrites nothing, so the archive has a name nothing holds.
        let archive = folder.path().join("blobs.zip");
        let quoted: Vec<String> = asked.iter().map(|id| format!("\"{id}\"")).collect();
        tokio::fs::write(&request, format!("[{}]", quoted.join(",")))
            .await
            .map_err(|_| unreadable)?;
        let mut args = words(["devops", "invoke", "--detect", "true", "--area", "git"]);
        args.extend(words(["--resource", "blobs", "--api-version", API_VERSION]));
        args.push("--route-parameters".to_owned());
        args.extend(repository_route(location));
        args.extend(words(["--http-method", "POST", "--in-file"]));
        args.push(request.to_string_lossy().into_owned());
        args.extend(words([
            "--accept-media-type",
            "application/zip",
            "--out-file",
        ]));
        args.push(archive.to_string_lossy().into_owned());
        args.push("--only-show-errors".to_owned());
        self.run(cwd, None, args, None, MAX_BYTES).await?;
        let size = tokio::fs::metadata(&archive).await;
        if size.map_err(|_| unreadable)?.len() > ARCHIVE_BYTES {
            return Ok(HashMap::new());
        }
        let zip = tokio::fs::read(&archive).await.map_err(|_| unreadable)?;
        let entries = blob_zip(&zip, BLOB_BYTES, BLOBS_BYTES).ok_or(unreadable)?;
        let found = entries.into_iter().filter_map(|(id, bytes)| {
            keys.contains(&id).then(|| Some((id, blob_item(&bytes)?)))?
        });
        Ok(found.collect())
    }
}

fn repository_route(location: &Location) -> Vec<String> {
    vec![
        format!("project={}", location.project),
        format!("repositoryId={}", location.repository),
    ]
}

fn pull_route(location: &Location, number: u64) -> Vec<String> {
    let mut route = repository_route(location);
    route.push(format!("pullRequestId={number}"));
    route
}

/// `textOption`s for one command. `az` has one standard input, so each further
/// value that starts with `@` goes in a file of our own.
struct TextOptions {
    args: Vec<String>,
    stdin: Option<String>,
    _folder: Option<TempDir>,
}

impl TextOptions {
    fn new(values: &[(&str, &str)]) -> Result<Self, AzError> {
        let unwritten = AzError::Unreadable("listPullRequests");
        let mut found = Self {
            args: Vec::new(),
            stdin: None,
            _folder: None,
        };
        let mut filed = 0;
        for &(name, value) in values {
            let (arg, stdin) = option(name, value);
            let Some(value) = stdin else {
                found.args.push(arg);
                continue;
            };
            if found.stdin.is_none() {
                found.args.push(arg);
                found.stdin = Some(value);
                continue;
            }
            if found._folder.is_none() {
                let folder = tempfile::Builder::new()
                    .prefix("t3-azure-values-")
                    .tempdir()
                    .map_err(|_| unwritten)?;
                found._folder = Some(folder);
            }
            let folder = found._folder.as_ref().ok_or(unwritten)?;
            let file = folder.path().join(filed.to_string());
            std::fs::write(&file, value).map_err(|_| unwritten)?;
            found.args.push(format!("{name}=@{}", file.display()));
            filed += 1;
        }
        Ok(found)
    }
}
