//! `sourceControl.lookupRepository` and `sourceControl.cloneRepository`, what
//! "Add project" does with a GitHub repository, and the clones of
//! `projectClone.*` with their progress. Upstream
//! `SourceControlRepositoryService.ts` and `project/gitCloneProgress.ts`.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use regex::Regex;
use serde_json::{Value, json};
use talia_git::{Env, GitDriver, Invoke};
use talia_kernel::{CloneProgress, CloneSource, RepositoryCloner};
use talia_prims::{Clock, Random, SystemClock, SystemRandom};
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::branch::gitcafe;
use crate::clone_url::{self, Protocol};
use crate::github::HostSettings;
use crate::github::{Context, GitHub, GitHubError, RestRequest};
use crate::gitlab::Glab;
use crate::hosted::{Api, Hosted, Urls};
use crate::repository::{self, Locator};
use crate::tanstack_repository;

const CLONE_TIMEOUT: Duration = Duration::from_secs(120);
const LFS_POLL: Duration = Duration::from_secs(2);
/// Upstream's words for [`CLONE_TIMEOUT`].
const TIMED_OUT: &str = "The clone timed out after 2m.";

/// How a repository is cloned and looked up.
pub struct Repositories {
    pub(crate) git: GitDriver,
    pub(crate) github: GitHub,
    home: PathBuf,
    pub(crate) cwd: PathBuf,
    /// `GH_HOST`.
    pub(crate) default_host: Option<String>,
    /// What makes projects on GitLab.
    pub(crate) glab: Option<Glab>,
    /// What looks repositories up on the other forges.
    pub(crate) hosted: Option<Hosted>,
    pub(crate) api: Option<Arc<Api>>,
    /// Waits between looks at what Git LFS has downloaded.
    pub(crate) clock: Arc<dyn Clock>,
    /// The key a new `GitCafe` repository is asked for under.
    pub(crate) random: Arc<dyn Random>,
}

/// The wire form of the error.
pub(crate) type Failure = Value;

/// A failure upstream says no more of than `told`, if it says anything.
fn unfinished(operation: &str, provider: &str, told: Option<String>) -> Failure {
    let fixed = "The source control operation could not be completed.";
    refused(operation, provider, told.as_deref().unwrap_or(fixed))
}

pub(crate) fn refused(operation: &str, provider: &str, detail: impl Into<String>) -> Failure {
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
static PERCENT: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"(?s):\s+(\d+)%\s+\((\d+)/(\d+)\)(.*)$"));
/// Git reads the `@` of a query in a URL without a path as that of a user.
static BARE_QUERY: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"(?i)^([a-z][a-z0-9+.-]*://[^/?#]+)\?"));

/// The stage a line of git's progress starts with.
const STAGES: [(&str, &str); 8] = [
    ("remote: Enumerating objects", "counting"),
    ("remote: Counting objects", "counting"),
    ("remote: Compressing objects", "counting"),
    ("Receiving objects", "receiving"),
    ("Resolving deltas", "resolving"),
    ("Updating files", "checkout"),
    ("Checking out files", "checkout"),
    ("Filtering content", "checkout"),
];

/// `parseGitCloneProgressLine`.
fn progress_line(line: &str) -> Option<CloneProgress> {
    let line = line.trim();
    let (_, stage) = STAGES.iter().find(|(start, _)| line.starts_with(start))?;
    let without = CloneProgress {
        stage,
        percent: None,
        detail: None,
    };
    let found = PERCENT.as_ref().and_then(|p| p.captures(line));
    let Some(found) = found else {
        return Some(without);
    };
    let tail = found.get(4).map_or("", |tail| tail.as_str()).trim_end();
    let tail = tail.strip_suffix(", done.").map_or(tail, str::trim_end);
    if !tail.is_empty() && !tail.starts_with(',') {
        return Some(without);
    }
    let detail = tail.get(1..).unwrap_or_default().trim();
    // A number too long for any integer is past the end of the bar too.
    let percent = found[1].parse::<u64>().unwrap_or(u64::MAX).min(100);
    Some(CloneProgress {
        percent: u8::try_from(percent).ok(),
        detail: (!detail.is_empty() && detail != "done.").then(|| detail.to_owned()),
        ..without
    })
}

/// What Git LFS downloads in one piece shows only as the size of its parts.
fn lfs_progress(bytes: u64, percent: Option<u8>) -> CloneProgress {
    #[allow(clippy::cast_precision_loss, reason = "shown with two decimals")]
    let bytes = bytes as f64;
    let size = match bytes >= 1_073_741_824.0 {
        true => format!("{:.2} GiB", bytes / 1_073_741_824.0),
        false => format!("{:.1} MiB", bytes / 1_048_576.0),
    };
    CloneProgress {
        stage: "checkout",
        percent,
        detail: Some(format!("Downloading Git LFS objects: {size} in progress")),
    }
}

/// The bytes of the objects Git LFS has not finished downloading.
async fn partial_lfs_bytes(folder: &Path) -> u64 {
    let parts = folder.join(".git/lfs/incomplete");
    let Ok(mut parts) = tokio::fs::read_dir(parts).await else {
        return 0;
    };
    let mut total = 0;
    while let Ok(Some(part)) = parts.next_entry().await {
        // One that landed meanwhile counts at the next look.
        match part.metadata().await {
            Ok(meta) => total += meta.len(),
            Err(_) => return 0,
        }
    }
    total
}
/// Git leaves quotes inside a query token unescaped, so a quoted address is
/// taken as a whole first: up to the last closing quote.
static QUOTED_QUERY: LazyLock<Option<Regex>> = LazyLock::new(|| {
    pattern(
        r#"(?i)(?:(')([a-z][a-z0-9+.-]*://[^\s?]*)\?.*'|(")([a-z][a-z0-9+.-]*://[^\s?]*)\?.*")([\s:]|$)"#,
    )
});
static QUERY: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"(?i)\b([a-z][a-z0-9+.-]*://[^\s?]*)\?[^\s]*"));
/// Userinfo can contain `@`: all up to the last one before the host.
static USERINFO: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"(?i)\b([a-z][a-z0-9+.-]*://)[^\s/?#]+@"));

fn matches(pattern: &LazyLock<Option<Regex>>, text: &str) -> bool {
    pattern.as_ref().is_some_and(|p| p.is_match(text))
}

/// `redactUrlCredentials`: what git echoes is shown to a person.
fn without_credentials(text: &str) -> String {
    let mut text = text.to_owned();
    // Of the two quotes only one matched, so the other's groups are empty.
    let patterns = [
        (&QUOTED_QUERY, "${1}${2}${1}${3}${4}${3}${5}"),
        (&QUERY, "$1"),
        (&USERINFO, "$1"),
    ];
    for (pattern, kept) in patterns {
        if let Some(pattern) = pattern.as_ref() {
            text = pattern.replace_all(&text, kept).into_owned();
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
            glab: None,
            hosted: None,
            api: None,
            clock: Arc::new(SystemClock::new()),
            random: Arc::new(SystemRandom),
        }
    }

    /// Publishes to GitLab too, through `glab` as `env` finds it.
    #[must_use]
    pub fn with_gitlab(mut self, env: HashMap<String, String>) -> Self {
        let clock = Arc::clone(&self.clock);
        self.glab = Some(Glab::new(env, self.git.clone(), clock));
        self
    }

    /// Looks up on GitLab, Forgejo, Bitbucket and Azure DevOps too, with the
    /// programs and variables of `env` and the tokens of `settings`.
    #[must_use]
    pub fn with_hosts(
        mut self,
        env: HashMap<String, String>,
        settings: Arc<dyn HostSettings>,
    ) -> Self {
        let clock = Arc::clone(&self.clock);
        self.hosted = Some(Hosted::new(env, self.git.clone(), clock, settings));
        self
    }

    /// Publishes to and looks up on TanStack Source, over `api`.
    #[must_use]
    pub fn with_hosted(mut self, api: Arc<Api>) -> Self {
        self.api = Some(api);
        self
    }

    /// Asks `api` in the place of Cursor Origin's own, for a test to answer.
    #[must_use]
    pub fn with_origin_api(mut self, api: String) -> Self {
        if let Some(hosted) = &mut self.hosted {
            hosted.origin.set_api(api);
        }
        self
    }

    #[must_use]
    pub fn with_random(mut self, random: Arc<dyn Random>) -> Self {
        self.random = random;
        self
    }

    #[must_use]
    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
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
        let asked = input["repository"].as_str().unwrap_or_default();
        // As JavaScript trims, which also takes a byte order mark away.
        let asked = talia_prims::js::trim(asked);
        self.clone_urls(provider, asked, &cwd)
            .await
            .map_err(|told| unfinished("lookupRepository", provider, told))
    }

    /// Where the forge says `asked` is cloned from; a failure holds what
    /// upstream tells the reader of it, if anything.
    async fn clone_urls(
        &self,
        provider: &str,
        asked: &str,
        cwd: &Path,
    ) -> Result<Value, Option<String>> {
        let found = match provider {
            "github" => self.github_urls(asked, cwd).await?,
            "tanstack-source" => {
                let api = self.api.as_deref().ok_or(None)?;
                let found = tanstack_repository::looked_up(api, asked)
                    .await
                    .ok_or(None)?;
                Urls {
                    name_with_owner: found.name,
                    url: found.url.clone(),
                    ssh_url: found.url,
                }
            }
            "gitcafe" => {
                let api = self.api.as_ref().ok_or(None)?;
                let url = self.primary_url(cwd).await;
                let found = gitcafe::looked_up(api, url.as_deref(), asked).await?;
                Urls {
                    name_with_owner: found.repository.clone(),
                    url: found.url(),
                    ssh_url: found.ssh_url(),
                }
            }
            _ => {
                let hosted = self.hosted.as_ref().ok_or(None)?;
                let cwd = cwd.to_string_lossy();
                let found = hosted.clone_urls(provider, &cwd, asked).await;
                found.map_err(|unanswered| unanswered.told)?
            }
        };
        Ok(json!({
            "provider": provider,
            "nameWithOwner": found.name_with_owner,
            "url": found.url,
            "sshUrl": found.ssh_url,
        }))
    }

    async fn github_urls(&self, asked: &str, cwd: &Path) -> Result<Urls, Option<String>> {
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
                        owner: self.viewer(&host).await?,
                        name: bare.to_owned(),
                        host,
                    }),
                    false => None,
                }
            }
        };
        let Some(locator) = locator else {
            return Err(Some("Repositories are named owner/name.".to_owned()));
        };
        let name = locator.name_with_owner();
        let request = RestRequest::get(format!("repos/{name}"));
        let context = Context::new(&locator.host, "getRepository")
            .repository(&name)
            .interactive(true);
        let response = self
            .github
            .rest(&context, request)
            .await
            .map_err(|error| match error {
                GitHubError::NotFound { .. } => Some(format!(
                    "Repository {}/{} was not found. Check the owner and name and try again.",
                    locator.owner, locator.name
                )),
                _ => None,
            })?;
        let found = response.json().unwrap_or_default();
        let text = |key: &str| {
            let text = found[key].as_str().filter(|text| !text.is_empty());
            text.map(str::to_owned).ok_or(None)
        };
        Ok(Urls {
            name_with_owner: text("full_name")?,
            url: text("html_url")?,
            ssh_url: text("ssh_url")?,
        })
    }

    async fn viewer(&self, host: &str) -> Result<String, Option<String>> {
        let context = Context::new(host, "getViewer").interactive(true);
        let response = self
            .github
            .rest(&context, RestRequest::get("user"))
            .await
            .map_err(|_| None)?;
        response
            .json()
            .and_then(|user| user["login"].as_str().map(str::to_owned))
            .ok_or(None)
    }

    /// The address of the folder's primary remote, if it has one.
    pub(crate) async fn primary_url(&self, cwd: &Path) -> Option<String> {
        let name = self.git.primary_remote_name(cwd).await.ok()?;
        let key = format!("remote.{name}.url");
        let args = ["config", "--get", &key];
        let invoke = Invoke::new("GitCafeSourceControlProvider.resolveTarget", cwd, args)
            .allow_failure()
            .timeout(Duration::from_secs(5));
        let url = self.git.run(invoke).await.ok()?.stdout;
        let url = talia_prims::js::trim(&url);
        (!url.is_empty()).then(|| url.to_owned())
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

    /// `prepareClone`: what git is to be given, and that nothing is in the
    /// way. The folder above the destination is made.
    async fn prepare_clone(&self, input: &Value) -> Result<CloneSource, Failure> {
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
            found = self
                .clone_urls(named, talia_prims::js::trim(asked), parent)
                .await
                .map_err(|told| unfinished("cloneRepository", named, told))?;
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
        Ok(CloneSource {
            destination,
            shown_url: redacted(&url),
            url,
            repository: found,
            protocol: protocol.to_owned(),
        })
    }

    /// Refuses a destination that holds something, and makes the folder above
    /// one that is not there.
    async fn destination(&self, typed: &str) -> Result<PathBuf, Failure> {
        let refuse = |detail: &str| refused("cloneRepository", "unknown", detail);
        if typed.trim().is_empty() {
            return Err(refuse("Choose a destination path before cloning."));
        }
        let destination = resolved(&self.cwd, &self.home, typed.trim());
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

    /// One `git clone` of `url` into `job.folder`.
    async fn run_clone(
        &self,
        job: &Job<'_>,
        url: &str,
        ssh_fallback: bool,
    ) -> Result<(), CloneFailure> {
        let failed = |detail: &str| CloneFailure {
            detail: detail.to_owned(),
            refused_sign_in: false,
            unknown_host_key: false,
        };
        let mut env: Env = [
            // Progress at once, and no prompt that would wait without a terminal.
            ("GIT_PROGRESS_DELAY", "0"),
            ("GIT_TERMINAL_PROMPT", "0"),
            ("LANGUAGE", "C"),
        ]
        .map(|(name, value)| (OsString::from(name), OsString::from(value)))
        .into_iter()
        .collect();
        if ssh_fallback {
            // No window asking for a password; the ssh agent still answers.
            env.insert("SSH_ASKPASS".into(), "".into());
            env.insert("SSH_ASKPASS_REQUIRE".into(), "never".into());
        }
        let url = BARE_QUERY
            .as_ref()
            .map_or(url.into(), |p| p.replace(url, "${1}/?"));
        // What git says of the folder it was given is said of the destination.
        let shown = |line: &str| match job.folder_name == job.destination_name {
            true => line.to_owned(),
            false => line.replace(job.folder_name, job.destination_name),
        };
        let filtering = Mutex::new(None);
        let mut tail: Vec<String> = Vec::new();
        let mut on_line = |line: &str| match progress_line(line) {
            Some(progress) => {
                if line.trim_start().starts_with("Filtering content") {
                    *filtering.lock().unwrap_or_else(PoisonError::into_inner) = progress.percent;
                }
                if let Some(listener) = job.progress {
                    // Nobody may be listening.
                    let _ = listener.send(progress);
                }
            }
            None => {
                let line = line.trim();
                if line.is_empty() || line.starts_with("Cloning into") {
                    return;
                }
                tail.push(without_credentials(&shown(line)));
                if tail.len() > 4 {
                    tail.remove(0);
                }
            }
        };
        let watch = async {
            let Some(listener) = job.progress else {
                match std::future::pending::<std::convert::Infallible>().await {}
            };
            let mut previous = 0;
            loop {
                self.clock.sleep(LFS_POLL).await;
                let current = partial_lfs_bytes(job.folder).await;
                if current > 0 && current != previous {
                    let percent = *filtering.lock().unwrap_or_else(PoisonError::into_inner);
                    let _ = listener.send(lfs_progress(current, percent));
                }
                previous = current;
            }
        };
        let git = match job.cancel {
            Some(cancel) => self.git.with_cancel(cancel.clone()),
            None => self.git.clone(),
        };
        let run = git.clone_repository(
            job.parent,
            &url,
            job.folder_name,
            &env,
            job.timeout,
            &mut on_line,
        );
        let done = tokio::select! {
            done = run => done,
            never = watch => match never {},
        };
        let code = done.map_err(|error| match job.timeout {
            Some(_) if error.is_timeout() => failed(TIMED_OUT),
            _ => failed("The repository could not be cloned."),
        })?;
        if code == 0 {
            return Ok(());
        }
        let tail = tail.join(" ");
        Err(CloneFailure {
            refused_sign_in: matches(&REFUSED_SIGN_IN, &tail),
            unknown_host_key: matches(&UNKNOWN_HOST_KEY, &tail),
            detail: match tail.is_empty() {
                true => "The repository could not be cloned.".to_owned(),
                false => tail,
            },
        })
    }

    /// The clone, tried the other way when the first is turned away
    /// (`fallbackClone`). The answer is the URL that worked, as clients see it.
    async fn run_with_fallback(
        &self,
        job: Job<'_>,
        source: &CloneSource,
        found: &Value,
    ) -> Result<String, String> {
        let told = source.shown_url.clone();
        let Err(first) = self.run_clone(&job, &source.url, false).await else {
            return Ok(told);
        };
        if job.cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err(first.detail);
        }
        match fallback(&source.protocol, &source.url, &told, found) {
            // Over SSH and turned away: HTTPS has `gh`'s credential helper.
            Some(("https", other)) if first.refused_sign_in || first.unknown_host_key => {
                self.run_clone(&job, &other, false)
                    .await
                    .map_err(|second| {
                        format!(
                            "{} Cloning over HTTPS instead also failed: {}",
                            first.detail, second.detail
                        )
                    })?;
                Ok(redacted(&other))
            }
            Some(("ssh", other)) if first.refused_sign_in => {
                self.run_clone(&job, &other, true).await.map_err(|second| {
                    format!(
                        "{} Cloning over SSH instead also failed: {} Run `gh auth setup-git` on the server or add an SSH key to your GitHub account, then retry.",
                        sentence(&first.detail),
                        sentence(&second.detail)
                    )
                })?;
                Ok(redacted(&other))
            }
            _ => Err(first.detail),
        }
    }

    /// `cloneRepository`. `input` is the request's payload.
    pub async fn clone_repository(&self, input: &Value) -> Result<Value, Failure> {
        let source = self.prepare_clone(input).await?;
        let provider = input["provider"].as_str().unwrap_or("unknown");
        let failed = |detail: String| refused("cloneRepository", provider, detail);
        let cannot = || failed("The repository could not be cloned.".to_owned());
        let destination = &source.destination;
        let (Some(parent), Some(name)) = (destination.parent(), destination.file_name()) else {
            return Err(cannot());
        };
        let name = name.to_string_lossy();
        let job = Job {
            parent,
            folder: destination,
            folder_name: &name,
            destination_name: &name,
            timeout: Some(CLONE_TIMEOUT),
            progress: None,
            cancel: None,
        };
        let told = self
            .run_with_fallback(job, &source, &source.repository)
            .await
            .map_err(failed)?;
        Ok(json!({
            "cwd": destination.to_string_lossy(),
            "remoteUrl": told,
            "repository": source.repository,
        }))
    }
}

/// Where one `git clone` runs.
struct Job<'a> {
    /// Git runs here, so that a relative URL means what it did when typed.
    parent: &'a Path,
    folder: &'a Path,
    /// `folder` as seen from `parent`.
    folder_name: &'a str,
    destination_name: &'a str,
    timeout: Option<Duration>,
    progress: Option<&'a UnboundedSender<CloneProgress>>,
    cancel: Option<&'a CancellationToken>,
}

#[async_trait]
impl RepositoryCloner for Repositories {
    fn resolve_destination(&self, typed: &str) -> PathBuf {
        resolved(&self.cwd, &self.home, typed.trim())
    }

    async fn prepare(&self, input: &Value) -> Result<CloneSource, Value> {
        self.prepare_clone(input).await
    }

    async fn clone_repository(&self, input: &Value) -> Result<Value, Value> {
        // The inherent one, which `sourceControl.cloneRepository` answers with.
        Self::clone_repository(self, input).await
    }

    async fn clone_to(
        &self,
        source: &CloneSource,
        folder: &Path,
        progress: UnboundedSender<CloneProgress>,
        cancel: CancellationToken,
    ) -> Result<(), String> {
        let destination = &source.destination;
        let cannot = || "The repository could not be cloned.".to_owned();
        let (Some(parent), Some(name)) = (destination.parent(), destination.file_name()) else {
            return Err(cannot());
        };
        let within = folder.strip_prefix(parent).map_err(|_| cannot())?;
        let (within, name) = (within.to_string_lossy(), name.to_string_lossy());
        let job = Job {
            parent,
            folder,
            folder_name: &within,
            destination_name: &name,
            timeout: None,
            progress: Some(&progress),
            cancel: Some(&cancel),
        };
        // Upstream's tracked clone passes no looked-up repository on.
        self.run_with_fallback(job, source, &Value::Null)
            .await
            .map(drop)
    }
}

fn sentence(text: &str) -> String {
    match text.ends_with(['.', '!', '?']) {
        true => text.to_owned(),
        false => format!("{text}."),
    }
}

/// The other way to try a clone (`fallbackClone`): from SSH to HTTPS, and from
/// an HTTPS URL of a GitHub host to SSH, unless one was asked for.
fn fallback(
    protocol: &str,
    url: &str,
    told: &str,
    found: &Value,
) -> Option<(&'static str, String)> {
    let (next, other) = match clone_url::protocol(url)? {
        Protocol::Ssh if protocol != "ssh" => {
            let https = match found["sshUrl"].as_str() == Some(url) {
                true => found["url"].as_str().map(str::to_owned),
                false => clone_url::for_protocol(url, Protocol::Https),
            };
            ("https", https?)
        }
        Protocol::Https
            if protocol != "https"
                && url.to_ascii_lowercase().starts_with("https://")
                && told == url
                && talia_vcs::recognize_remote(url)
                    .is_some_and(|forge| forge.kind.as_str() == "github") =>
        {
            ("ssh", clone_url::for_protocol(url, Protocol::Ssh)?)
        }
        _ => return None,
    };
    (other != url).then_some((next, other))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::{Value, json};

    use super::{fallback, lfs_progress, progress_line, redacted, resolved, without_credentials};

    fn told(progress: Option<talia_kernel::CloneProgress>) -> Value {
        match progress {
            Some(it) => {
                json!({ "stage": it.stage, "percent": it.percent, "detail": it.detail })
            }
            None => Value::Null,
        }
    }

    #[test]
    fn progress_is_read_as_upstream_reads_it() {
        let recorded: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected/progress.json")).unwrap();
        for case in recorded["lines"].as_array().unwrap() {
            let line = case[0].as_str().unwrap();
            assert_eq!(told(progress_line(line)), case[1], "{line:?}");
        }
        for case in recorded["lfs"].as_array().unwrap() {
            let bytes = case[0].as_u64().unwrap();
            let percent = case[1]["percent"]
                .as_u64()
                .map(|p| u8::try_from(p).unwrap());
            assert_eq!(told(Some(lfs_progress(bytes, percent))), case[1], "{bytes}");
        }
    }

    #[test]
    fn what_git_echoes_is_redacted_as_upstream_redacts_it() {
        let recorded: Vec<(String, String)> =
            serde_json::from_str(include_str!("../tests/upstream/expected/redact.json")).unwrap();
        for (line, expected) in recorded {
            assert_eq!(without_credentials(&line), expected, "{line:?}");
        }
    }

    #[test]
    fn ssh_is_tried_after_https_for_every_host_that_is_githubs() {
        let next = |url: &str| fallback("auto", url, url, &Value::Null).map(|(next, _)| next);
        for url in [
            "https://github.com/a/b.git",
            "https://acme.ghe.com/a/b.git",
            "https://github.example.test/a/b.git",
            "https://code.github.example.test/a/b",
        ] {
            assert_eq!(next(url), Some("ssh"), "{url}");
        }
        for url in [
            "https://gitlab.com/a/b.git",
            "https://example.test/a/b.git",
            // Taken for Forgejo, as upstream takes it.
            "https://github.forgejo.example.test/a/b.git",
        ] {
            assert_eq!(next(url), None, "{url}");
        }
    }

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
