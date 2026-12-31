//! `pullRequests.list` over the GitHub repositories of the projects
//! (`PullRequestService.list`, `GitHubPullRequestApi` for the two listings).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures_util::future::{BoxFuture, FutureExt, join_all};
use futures_util::stream::{self, StreamExt};
use indexmap::IndexMap;
use serde_json::{Map, Value, json};
use talia_app::Want;
use talia_git::{GitDriver, Invoke};
use talia_prims::Clock;
use talia_prims::uuid::UuidSource;
use talia_shell::ProjectShells;
use tokio_util::task::TaskTracker;

use crate::answers::{About, Answered, Marks};
use crate::azure::Az;
use crate::azure_page::{AzureListed, AzurePages};
use crate::bitbucket::Bitbucket;
use crate::bitbucket_page::{BitbucketListed, unavailable};
use crate::detail::Refusals;
use crate::forgejo::ForgejoCli;
use crate::gitcafe::GitCafe;
use crate::gitcafe_page::GitCafeListed;
use crate::github::rows::{self, ListRow, Slice};
use crate::github::{Context, GitHub, GitHubError, GraphQlRequest, HostSettings, RestRequest};
use crate::gitlab::Glab;
use crate::gitlab_page::Listed;
use crate::hosted::{Api, Forge};
use crate::kept::Kept;
use crate::origin::OriginHost;
use crate::origin_page::{OriginListed, OriginPages};
use crate::readings::Readings;
use crate::required::Required;
use crate::routing::Identity;
use crate::sign_in::SignIn;
use crate::summary::{ReadFailure, Reason};
use crate::sync::Notices;
use crate::tanstack;
use crate::tanstack_page::TanStackListed;
use crate::watch::Fingerprint;
use crate::{remote, repository};

const DEFAULT_LIMIT: usize = 99;
const SEARCH_MAX_ROWS: usize = 100;
const FALLBACK_MAX_ROWS: usize = 1_000;
const SEARCH_CHUNK: usize = 100;
const FILTERED_READS: usize = 5;
const LIST_TTL_MS: i64 = 30_000;
const CACHE_CAPACITY: usize = 512;
/// Upstream's `DIFF_CACHE_PATCH_BUDGET_BYTES`, at two bytes a character.
const DIFF_BUDGET_BYTES: usize = 32 * 1024 * 1024;
const VIEWER_TTL_MS: i64 = 10 * 60_000;
const COVERAGE_TTL_MS: i64 = 60 * 60_000;
/// How many repositories a list asks about at once (`SEARCH_COVERAGE_CONCURRENCY`).
const COVERAGE_CONCURRENCY: usize = 4;
const MERGEABILITY_DELAY: Duration = Duration::from_millis(350);
const MERGEABILITY_TIMEOUT: Duration = Duration::from_secs(2);
const GIT_TIMEOUT: Duration = Duration::from_secs(10);
/// What a GitHub host lets a client do to a pull request.
pub(crate) const ACTIONS: [&str; 11] = [
    "merge",
    "ready",
    "draft",
    "close",
    "reopen",
    "delete-branch",
    "update-branch",
    "enable-auto-merge",
    "disable-auto-merge",
    "revert",
    "approve-workflows",
];

/// One repository of the projects, listed once however many projects are on it.
#[derive(Clone, Debug)]
pub(crate) struct Repository {
    pub project_id: String,
    pub title: String,
    /// The project's folder.
    pub root: String,
    pub host: String,
    pub name: String,
    /// What a list's cursors name it by where not its name: Azure DevOps's
    /// canonical key, as a repository's name repeats across projects
    /// (`repositoryKey`).
    pub keyed: Option<String>,
    /// The login it is read with, as keys name it (upstream's
    /// `credentialScope`); empty for a forge with one login a host.
    pub login: String,
}

impl Repository {
    pub(crate) fn key(&self) -> String {
        let name = self.keyed.as_ref().unwrap_or(&self.name);
        format!("{} {}", self.host, name.to_lowercase())
    }

    /// How GitHub is asked for anything of this repository: under the login
    /// that Settings choose for it (`withRepositoryAccount`).
    pub(crate) fn context<'a>(&'a self, operation: &'a str) -> Context<'a> {
        Context::new(&self.host, operation).repository(&self.name)
    }

    /// The repositories read with one credential, which share a viewer, a
    /// search and a count (upstream's `credentialKey`).
    fn account(&self) -> (&str, &str) {
        (&self.host, &self.login)
    }
}

/// Where the last slice of a repository ended.
#[derive(Clone, Debug, Default)]
pub(crate) struct Cursor {
    pub(crate) updated_before: String,
    pub(crate) delivered: u64,
    pub(crate) seen_at: Vec<u64>,
    /// The host's own word for the place, where it has one.
    pub(crate) resume_after: Option<String>,
}

struct Input {
    state: String,
    involvement: String,
    limit: usize,
    query: String,
    filters: Option<Value>,
}

/// One repository's part of the answer.
struct Batch {
    key: String,
    entries: Vec<Value>,
    errors: Vec<Value>,
    truncated: bool,
    next_cursor: Option<String>,
}

/// Rows of one of the listings.
struct Page {
    rows: Vec<ListRow>,
    truncated: bool,
    /// The next slice starts where this one ended.
    continues: bool,
}

pub struct Listing {
    pub(crate) github: GitHub,
    pub(crate) git: GitDriver,
    projects: Want<dyn ProjectShells>,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) cache: Mutex<IndexMap<String, Answered>>,
    /// The last detail read of each pull request, served at once while a new
    /// one is read behind it (`lastGoodDetail`).
    pub(crate) seen: Mutex<IndexMap<String, (About, Value)>>,
    /// Shared with the summaries of GitHub, which note theirs too.
    pub(crate) readings: Arc<Readings>,
    pub(crate) marks: Mutex<Marks>,
    /// The reads behind an answer given at once.
    pub(crate) behind: TaskTracker,
    /// What outlives a restart.
    pub(crate) kept: Option<Arc<Kept>>,
    /// Where the files ticked as viewed are recorded, for a host that does not.
    pub(crate) store: Option<talia_store::Store>,
    /// The reads under way that others wait for instead of asking again.
    flights: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// The line counts of listed rows, by login and pull request.
    pub(crate) counts: Mutex<HashMap<String, (i64, Value, About)>>,
    /// How often the held ticks were dropped (`filesViewedEpoch`).
    pub(crate) tick_epoch: Mutex<u64>,
    viewers: Mutex<HashMap<String, (i64, String)>>,
    coverage: Mutex<HashMap<String, (i64, bool)>>,
    pub(crate) refused: Refusals,
    /// The checks each base branch requires, for the watch.
    pub(crate) required: Required,
    /// What reads the projects on GitLab.
    pub(crate) glab: Option<Glab>,
    /// What reads those on Forgejo and Gitea.
    gt: Option<ForgejoCli>,
    /// What reads those on Bitbucket.
    bitbucket: Option<Bitbucket>,
    /// What reads those on Azure DevOps.
    azure: Option<AzurePages>,
    pub(crate) gitcafe: Option<GitCafe>,
    /// What reads those on TanStack Source.
    hosted: Option<Arc<Api>>,
    /// What reads those on Cursor Origin.
    origin: Option<OriginPages>,
    /// Knows what the app's sign-in reaches.
    pub(crate) sign_in: Option<Arc<SignIn>>,
    pub(crate) notices: Arc<Notices>,
    /// Whose each credential is, by its fingerprint.
    pub(crate) identities: Mutex<IndexMap<String, (i64, Identity)>>,
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn requirement(reason: &Reason) -> Option<&'static str> {
    match reason {
        Reason::MissingTool => Some(
            "No GitHub credential on the server. Set GH_TOKEN, or install the GitHub CLI (https://cli.github.com/) and run `gh auth login`.",
        ),
        Reason::Unauthenticated => Some(
            "GitHub has no working credential for this host. Run `gh auth login`, or check the account and hosts in Settings → Source control & issues.",
        ),
        _ => None,
    }
}

fn read_error(name: &str, failure: Option<&ReadFailure>) -> String {
    if let Some(ReadFailure {
        reason: Reason::RateLimited(Some(at)),
        ..
    }) = failure
    {
        return format!(
            "Reads of {name} are paused due to a rate limit. {}",
            crate::github::retry_hint(*at)
        );
    }
    format!("{name} could not be read.")
}

fn project_error(repository: &Repository, failure: Option<&ReadFailure>) -> Value {
    json!({
        "projectId": repository.project_id,
        "projectTitle": repository.title,
        "message": read_error(&repository.name, failure),
    })
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn strings(value: Option<&Value>) -> Vec<&str> {
    let list = value.and_then(Value::as_array);
    list.into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

/// `@me` in an author filter names the viewer.
pub(crate) fn author_filter<'a>(author: &'a str, viewer: &'a str) -> &'a str {
    let author = talia_prims::js::trim(author);
    let me = author.eq_ignore_ascii_case("me") || author.eq_ignore_ascii_case("@me");
    if me && !viewer.trim().is_empty() {
        viewer
    } else {
        author
    }
}

/// Labels and logins cannot hold quotes; without them nothing can be injected.
fn qualifier(value: &str) -> String {
    format!("\"{}\"", talia_prims::js::trim(&value.replace('"', "")))
}

fn filter_qualifiers(filters: Option<&Value>, viewer: &str) -> Vec<String> {
    let Some(filters) = filters else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for group in filters["labels"].as_array().into_iter().flatten() {
        let names: Vec<String> = strings(Some(group)).into_iter().map(qualifier).collect();
        if !names.is_empty() {
            found.push(format!("label:{}", names.join(",")));
        }
    }
    for label in strings(filters.get("excludedLabels")) {
        found.push(format!("-label:{}", qualifier(label)));
    }
    if let Some(author) = text(filters, "author") {
        found.push(format!(
            "author:{}",
            qualifier(author_filter(author, viewer))
        ));
    }
    if let Some(draft) = text(filters, "draft") {
        found.push(format!("draft:{}", draft == "only"));
    }
    if let Some(review) = text(filters, "review") {
        let review = match review {
            "changes-requested" => "changes_requested",
            "review-required" => "required",
            other => other,
        };
        found.push(format!("review:{review}"));
    }
    if let Some(checks) = text(filters, "checks") {
        let status = if checks == "passing" {
            "success"
        } else {
            "failure"
        };
        found.push(format!("status:{status}"));
    }
    found
}

/// Whether a row passes the filters.
pub(crate) fn matches_filters(row: &ListRow, filters: Option<&Value>, viewer: &str) -> bool {
    let Some(filters) = filters else {
        return true;
    };
    let labels: HashSet<String> = row
        .labels()
        .map(|name| name.trim().to_lowercase())
        .collect();
    let holds = |label: &str| labels.contains(&label.trim().to_lowercase());
    let draft = text(filters, "draft").is_none_or(|draft| row.is_draft == (draft == "only"));
    let review = text(filters, "review").is_none_or(|wanted| match row.review_decision {
        None => wanted == "none",
        Some(found) => found == wanted,
    });
    let checks = text(filters, "checks").is_none_or(|wanted| row.checks_state == Some(wanted));
    let groups = filters["labels"].as_array();
    let all_groups = groups
        .into_iter()
        .flatten()
        .all(|group| strings(Some(group)).into_iter().any(holds));
    let excluded = strings(filters.get("excludedLabels"))
        .into_iter()
        .any(holds);
    let author = text(filters, "author").is_none_or(|wanted| {
        row.author_login()
            .is_some_and(|login| login.eq_ignore_ascii_case(author_filter(wanted, viewer)))
    });
    draft && review && checks && all_groups && !excluded && author
}

/// `searchPhrase`: the words as one quoted phrase, unless they are qualifiers
/// of the reader's own.
fn search_phrase(query: &str) -> String {
    format!("\"{}\"", query.replace('\\', "\\\\").replace('"', "\\\""))
}

fn search_query(
    repositories: &[&str],
    input: &Input,
    viewer: &str,
    cursor: Option<&Cursor>,
) -> Option<String> {
    let part = |text: &str| {
        !text.is_empty()
            && text
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    };
    let named = |name: &&str| {
        name.trim()
            .split_once('/')
            .is_some_and(|(owner, name)| part(owner) && part(name))
    };
    if repositories.is_empty() || !repositories.iter().all(named) {
        return None;
    }
    let mut words = vec!["is:pr".to_owned()];
    let mut word = |text: &str| words.push(text.to_owned());
    match input.state.as_str() {
        "open" => word("is:open"),
        "closed" => {
            word("is:closed");
            word("is:unmerged");
        }
        "merged" => word("is:merged"),
        _ => {}
    }
    match input.involvement.as_str() {
        "authored" => word(&format!("author:{viewer}")),
        "reviewing" => word(&format!("review-requested:{viewer}")),
        _ => {}
    }
    if !input.query.is_empty() {
        word(&search_phrase(&input.query));
    }
    if let Some(cursor) = cursor {
        word(&format!("updated:<={}", cursor.updated_before));
    }
    words.extend(filter_qualifiers(input.filters.as_ref(), viewer));
    words.push("sort:updated-desc".to_owned());
    words.extend(
        repositories
            .iter()
            .map(|name| format!("repo:{}", name.trim())),
    );
    Some(words.join(" "))
}

/// The cursor a client hands back: `time|delivered|numbers`, and `|place` for a
/// host that pages by a token.
pub(crate) fn parse_cursor(raw: &str) -> Option<Cursor> {
    let mut parts = raw.split('|');
    let (at, delivered, seen) = (parts.next()?, parts.next()?, parts.next()?);
    let resume_after = parts.next();
    let named = |c: char| c.is_ascii_alphanumeric() || "_.:~+-".contains(c);
    let place = |place: &str| (1..=128).contains(&place.len()) && place.chars().all(named);
    if parts.next().is_some() || !resume_after.is_none_or(place) {
        return None;
    }
    let digits =
        |text: &str| (1..=9).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit());
    let shaped = at.len() >= 20
        && at.len() <= 35
        && at.bytes().enumerate().all(|(index, b)| match index {
            4 | 7 => b == b'-',
            10 => b == b'T',
            13 | 16 => b == b':',
            0..=18 => b.is_ascii_digit(),
            _ => b.is_ascii_digit() || matches!(b, b'.' | b'Z' | b'+' | b'-' | b':'),
        });
    if !shaped || !digits(delivered) {
        return None;
    }
    let seen_at = if seen.is_empty() {
        Vec::new()
    } else {
        seen.split(',')
            .map(|number| digits(number).then(|| number.parse().ok()).flatten())
            .collect::<Option<Vec<u64>>>()?
    };
    Some(Cursor {
        updated_before: at.to_owned(),
        delivered: delivered.parse().ok()?,
        seen_at,
        resume_after: resume_after.map(str::to_owned),
    })
}

pub(crate) fn cursor_at(
    previous: Option<&Cursor>,
    boundary: &str,
    fetched: &[(u64, &str)],
    delivered: usize,
) -> String {
    let mut seen: Vec<u64> = previous
        .filter(|previous| previous.updated_before == boundary)
        .map(|previous| previous.seen_at.clone())
        .unwrap_or_default();
    for (number, at) in fetched {
        if *at == boundary && !seen.contains(number) {
            seen.push(*number);
        }
    }
    let seen: Vec<String> = seen.iter().map(u64::to_string).collect();
    let delivered = previous.map_or(0, |previous| previous.delivered) + delivered as u64;
    format!("{boundary}|{delivered}|{}", seen.join(","))
}

/// What a cursor keeps of a row.
fn seen_as(row: &ListRow) -> (u64, &str) {
    (row.number, &row.updated_at)
}

/// The rows of a slice that the one before it has not sent.
pub(crate) fn unsent(row: &ListRow, cursor: Option<&Cursor>) -> bool {
    cursor.is_none_or(|cursor| {
        row.updated_at != cursor.updated_before || !cursor.seen_at.contains(&row.number)
    })
}

pub(crate) fn entry(repository: &Repository, row: &ListRow, viewer: &str, observed: i64) -> Value {
    let mut fields = Map::new();
    let mut put = |key: &str, value: Value| {
        fields.insert(key.to_owned(), value);
    };
    if let Some(stack) = &row.stack {
        put("stack", stack.clone());
    }
    put("viewer", json!(viewer));
    put("provider", json!("github"));
    put("host", json!(repository.host));
    put("projectId", json!(repository.project_id));
    put("projectTitle", json!(repository.title));
    put("repository", json!(repository.name));
    put("number", json!(row.number));
    for key in ["title", "url", "author", "headBranch", "baseBranch"] {
        put(key, row.fields[key].clone());
    }
    for key in ["state", "isDraft", "mergeability", "additions", "deletions"] {
        put(key, row.fields[key].clone());
    }
    put("createdAt", row.fields["createdAt"].clone());
    put("updatedAt", json!(row.updated_at));
    put("observedAt", json!(observed));
    if let Some(checks) = row.checks_state {
        put("checksState", json!(checks));
    }
    let requested = row
        .author_login()
        .is_none_or(|login| !login.eq_ignore_ascii_case(viewer))
        && row
            .requested
            .iter()
            .any(|login| login.eq_ignore_ascii_case(viewer));
    put("viewerReviewRequested", json!(requested));
    put("labels", row.fields["labels"].clone());
    if let Some(decision) = row.review_decision {
        put("reviewDecision", json!(decision));
    }
    Value::Object(fields)
}

/// The repositories read over GitHub's API, and how many are on each host that
/// is not.
pub(crate) fn partition(
    found: Vec<(String, Repository)>,
) -> (Vec<Repository>, Vec<(String, String, usize)>) {
    let mut supported = Vec::new();
    let mut unimplemented: Vec<(String, String, usize)> = Vec::new();
    for (kind, repository) in found {
        let host = repository.host.as_str();
        let github = kind == "github"
            || (kind == "unknown" && (host == "github.com" || remote::is_github_name(host)));
        if github {
            supported.push(repository);
        } else {
            match unimplemented.iter_mut().find(|(each, ..)| each == host) {
                Some((_, _, count)) => *count += 1,
                None => unimplemented.push((repository.host, kind, 1)),
            }
        }
    }
    (supported, unimplemented)
}

/// An Azure DevOps repository is asked for by its own name, and told apart by
/// its canonical key.
fn name_azure(repository: &mut Repository, shell: &Value) {
    let identity = &shell["repositoryIdentity"];
    let decoded = |name: &str| {
        let decoded = talia_prims::js::decode_uri_component(name);
        decoded.unwrap_or_else(|_| name.to_owned())
    };
    let name = text(identity, "name").map(decoded).or_else(|| {
        let mut segments = repository.name.split('/');
        let last = segments.rfind(|s| !s.is_empty() && *s != "_git");
        last.map(str::to_owned)
    });
    repository.keyed = text(identity, "canonicalKey").map(str::to_owned);
    if let Some(name) = name {
        repository.name = name;
    }
}

/// `canonicalRepositoryKey` of an Azure DevOps repository.
fn canonical_azure(key: &str) -> String {
    let key = key.to_lowercase();
    talia_fold::azure_key(&key).unwrap_or(key)
}

fn server_error(error: &GitHubError) -> bool {
    matches!(error, GitHubError::Response { status, .. } if *status >= 500)
}

impl Listing {
    pub fn new(
        github: GitHub,
        git: GitDriver,
        projects: Want<dyn ProjectShells>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            github,
            git,
            projects,
            clock,
            cache: Mutex::default(),
            counts: Mutex::default(),
            tick_epoch: Mutex::default(),
            viewers: Mutex::default(),
            coverage: Mutex::default(),
            refused: Refusals::default(),
            required: Required::default(),
            marks: Mutex::default(),
            behind: TaskTracker::new(),
            kept: None,
            store: None,
            glab: None,
            gt: None,
            bitbucket: None,
            azure: None,
            gitcafe: None,
            hosted: None,
            origin: None,
            sign_in: None,
            identities: Mutex::default(),
            flights: Mutex::default(),
            seen: Mutex::default(),
            readings: Arc::default(),
            notices: Arc::default(),
        }
    }

    /// Where the summaries note what they read, for the diffs.
    pub fn readings(&self) -> Arc<Readings> {
        Arc::clone(&self.readings)
    }

    /// Tells the sync of linked pull requests of new states.
    #[must_use]
    pub(crate) fn with_notices(mut self, notices: Arc<Notices>) -> Self {
        self.notices = notices;
        self
    }

    /// Keeps verified work to the app's sign-in only where it reaches.
    #[must_use]
    pub fn with_sign_in(mut self, sign_in: Arc<SignIn>) -> Self {
        self.sign_in = Some(sign_in);
        self
    }

    /// Keeps stacks, and the files ticked as viewed, across a restart.
    #[must_use]
    pub fn with_store(mut self, store: talia_store::Store) -> Self {
        self.store = Some(store);
        self
    }

    pub fn with_kept(mut self, kept: Arc<Kept>) -> Self {
        self.kept = Some(kept);
        self
    }

    /// Waits for the reads that run behind answers already given.
    pub async fn settled(&self) {
        self.behind.close();
        self.behind.wait().await;
        self.behind.reopen();
    }

    /// Also lists and shows the projects on GitLab, over a `glab` run with
    /// `env`.
    pub fn with_gitlab(mut self, env: HashMap<String, String>) -> Self {
        let glab = Glab::new(env, self.git.clone(), Arc::clone(&self.clock));
        self.glab = Some(glab);
        self
    }

    /// Also lists and shows the projects on Forgejo and Gitea, over a `gt` run
    /// with `env`.
    pub fn with_forgejo(mut self, env: HashMap<String, String>) -> Self {
        self.gt = Some(ForgejoCli::new(env, Arc::clone(&self.clock)));
        self
    }

    /// Also lists and shows the projects on Bitbucket, with the token that
    /// `settings` or `env` holds.
    pub fn with_bitbucket(
        mut self,
        env: HashMap<String, String>,
        settings: Arc<dyn HostSettings>,
    ) -> Self {
        self.bitbucket = Some(Bitbucket::new(env, settings, Arc::clone(&self.clock)));
        self
    }

    /// Also lists and shows the projects on GitCafe, over `api`.
    pub fn with_gitcafe(mut self, api: Arc<Api>, ids: Arc<dyn UuidSource>) -> Self {
        self.gitcafe = Some(GitCafe::new(api).with_ids(ids));
        self
    }

    /// The same for GitCafe.
    pub(crate) async fn on_gitcafe(&self, input: &Value) -> Option<(&GitCafe, Repository)> {
        let api = self.gitcafe.as_ref()?;
        // Another host's pull request needs no look at the projects.
        let host = input["host"].as_str();
        if host.is_some_and(|host| !GitCafe::serves(&host.to_lowercase())) {
            return None;
        }
        let repository = self.of_kind("gitcafe", input).await?;
        GitCafe::serves(&repository.host).then_some((api, repository))
    }

    /// Also lists and shows the projects on Azure DevOps, over an `az` run
    /// with `env`.
    pub fn with_azure(mut self, env: HashMap<String, String>) -> Self {
        let az = Az::new(env, self.git.clone(), Arc::clone(&self.clock));
        self.azure = Some(AzurePages::new(az));
        self
    }

    /// Also lists and shows the projects on TanStack Source, asked with `api`.
    #[must_use]
    pub fn with_hosted(mut self, api: Arc<Api>) -> Self {
        self.hosted = Some(api);
        self
    }

    /// The reader of Azure DevOps and the project's repository there, when
    /// `input` names a pull request of an Azure DevOps project, by its name or
    /// by its path.
    pub(crate) async fn on_azure(&self, input: &Value) -> Option<(&AzurePages, Repository)> {
        let pages = self.azure.as_ref()?;
        if let Some(own) = self.of_kind("azure-devops", input).await {
            return Some((pages, own));
        }
        let host = input["host"].as_str()?.to_lowercase();
        // Every project's remote is read below, so only for Azure's hosts.
        if !host.ends_with("dev.azure.com") && !host.ends_with(".visualstudio.com") {
            return None;
        }
        let wanted = talia_prims::js::trim(input["repository"].as_str()?);
        let wanted = canonical_azure(&format!("{host}/{wanted}"));
        let found = self.found(&json!({})).await.ok()?;
        let own = found.into_iter().find(|(kind, repository)| {
            let keyed = repository.keyed.as_deref();
            kind == "azure-devops" && keyed.is_some_and(|key| canonical_azure(key) == wanted)
        });
        Some((pages, own?.1))
    }

    /// Also lists and shows the projects on Cursor Origin.
    pub fn with_origin(mut self, host: OriginHost) -> Self {
        self.origin = Some(OriginPages::new(host));
        self
    }

    /// The reader of Cursor Origin and the repository there, when `input` names
    /// a pull request of it.
    pub(crate) async fn on_origin(&self, input: &Value) -> Option<(&OriginPages, Repository)> {
        let pages = self.origin.as_ref()?;
        // Origin has one host: another's needs no look at the projects.
        let host = input["host"].as_str();
        if host.is_some_and(|host| !host.eq_ignore_ascii_case(crate::origin::HOST)) {
            return None;
        }
        Some((pages, self.of_kind("cursor-origin", input).await?))
    }

    /// The reader of GitLab and the project's repository there, when `input`
    /// names a merge request of a GitLab project.
    pub(crate) async fn on_gitlab(&self, input: &Value) -> Option<(&Glab, Repository)> {
        let glab = self.glab.as_ref()?;
        Some((glab, self.of_kind("gitlab", input).await?))
    }

    /// The same for Forgejo and Gitea, whose public host, codeberg.org, is
    /// read without a checkout of it too.
    pub(crate) async fn on_forgejo(&self, input: &Value) -> Option<(&ForgejoCli, Repository)> {
        let gt = self.gt.as_ref()?;
        let repository = match self.of_kind("forgejo", input).await {
            Some(repository) => repository,
            None => self.on_public_host(input, "codeberg.org").await?,
        };
        Some((gt, repository))
    }

    /// The same for Bitbucket, whose public host is read without a checkout of
    /// it (`readsPublicHostWithoutCheckout`).
    pub(crate) async fn on_bitbucket(&self, input: &Value) -> Option<(&Bitbucket, Repository)> {
        let api = self.bitbucket.as_ref()?;
        let repository = match self.of_kind("bitbucket", input).await {
            Some(repository) => repository,
            None => self.on_public_host(input, "bitbucket.org").await?,
        };
        api.serves(&repository.host).then_some((api, repository))
    }

    /// The same for TanStack Source.
    pub(crate) async fn on_tanstack(&self, input: &Value) -> Option<(&Api, Repository)> {
        let api = self.hosted.as_deref()?;
        let host = input["host"].as_str();
        if host.is_some_and(|host| Forge::TanStackSource.host(host).is_none()) {
            return None;
        }
        let repository = match self.of_kind(tanstack::KIND, input).await {
            Some(repository) => repository,
            None => self.on_public_host(input, tanstack::HOST).await?,
        };
        Forge::TanStackSource.host(&repository.host)?;
        Some((api, repository))
    }

    /// The repository that `input` names on `public`, read for the selected
    /// project.
    async fn on_public_host(&self, input: &Value, public: &str) -> Option<Repository> {
        let host = input["host"].as_str()?.to_lowercase();
        if host != public {
            return None;
        }
        let id = input["projectId"].as_str()?;
        let name = talia_prims::js::trim(input["repository"].as_str()?);
        let shells = self.projects.get()?.list().await.ok()?;
        let shell = shells
            .iter()
            .filter_map(|shell| serde_json::to_value(shell).ok())
            .find(|shell| text(shell, "id") == Some(id))?;
        Some(Repository {
            project_id: id.to_owned(),
            title: text(&shell, "title").unwrap_or_default().to_owned(),
            root: text(&shell, "workspaceRoot").unwrap_or_default().to_owned(),
            host,
            name: name.to_owned(),
            keyed: None,
            login: String::new(),
        })
    }

    async fn of_kind(&self, wanted_kind: &str, input: &Value) -> Option<Repository> {
        let of_project = json!({ "projectId": input["projectId"].as_str()? });
        let found = self.found(&of_project).await.ok()?;
        let wanted = talia_prims::js::trim(input["repository"].as_str().unwrap_or_default());
        let host = input["host"].as_str().map(str::to_lowercase);
        let own = found.iter().find(|(kind, repository)| {
            kind == wanted_kind
                && repository.name.eq_ignore_ascii_case(wanted)
                && host.as_ref().is_none_or(|host| *host == repository.host)
        });
        if let Some((_, own)) = own {
            return Some(own.clone());
        }
        // Another repository of a host is read and acted on through any
        // checkout on it, the selected project's first (`requireProject`).
        // An Azure DevOps repository has to be the checkout's own.
        if !matches!(
            wanted_kind,
            "gitlab" | "bitbucket" | "forgejo" | "gitcafe" | "cursor-origin" | tanstack::KIND
        ) {
            return None;
        }
        let host = host?;
        let everywhere = self.found(&json!({})).await.ok()?;
        let (_, route) = found
            .into_iter()
            .chain(everywhere)
            .find(|(kind, one)| kind == wanted_kind && one.host == host)?;
        Some(Repository {
            name: wanted.to_owned(),
            ..route
        })
    }

    /// Forgets what has been answered, after a write, a push or a change of
    /// the accounts. Whose each token is stays known, and for its hour what
    /// GitHub's search covers for each login, as upstream's `searchCoverage`.
    pub fn invalidate(&self) {
        lock(&self.marks).forgot_all();
        lock(&self.seen).clear();
        self.readings.forget(|_| true);
        lock(&self.cache).clear();
        lock(&self.counts).clear();
        if let Some(kept) = &self.kept {
            kept.forget(|_| true);
        }
    }

    /// Forgets the answers about one pull request, for every project; lists
    /// and other pull requests keep theirs.
    pub(crate) fn forget(&self, about: &About) {
        lock(&self.marks).forgot(about);
        let other = |held: &About| !held.same_pull(about);
        lock(&self.seen).retain(|_, (held, _)| other(held));
        self.readings.forget(|held| held.same_pull(about));
        lock(&self.cache).retain(|_, held| held.about.as_ref().is_none_or(other));
        lock(&self.counts).retain(|_, (_, _, held)| other(held));
        if let Some(kept) = &self.kept {
            kept.forget(|held| held.same_pull(about));
        }
    }

    /// The same for a reference as a client names it.
    pub async fn forget_named(&self, input: &Value) {
        let number = input["number"].as_u64().unwrap_or_default();
        // As the project's remote names it, and as the client did.
        if let Some(name) = input["repository"].as_str() {
            let name = talia_prims::js::trim(name);
            let host = match input["host"].as_str() {
                Some(host) => Some(host.to_owned()),
                None => self.host_of(input).await,
            };
            let project = input["projectId"].as_str().unwrap_or_default();
            if let Some(host) = host {
                self.forget(&About::new(project, &host, name, number));
            }
        }
    }

    pub(crate) fn mark(&self, about: &About) -> u64 {
        lock(&self.marks).of(about)
    }

    /// The login `repository` is read with (upstream's `credentialScope`):
    /// the token's fingerprint, empty where there is none, which the read then
    /// reports.
    pub(crate) async fn read_as(&self, repository: &Repository) -> String {
        let (host, name) = (&repository.host, &repository.name);
        self.github.credential_scope(host, name).await
    }

    /// Which login each repository of a listing is read with.
    async fn list_logins(&self, input: &Value) -> String {
        let supported = self.repositories(input).await.map(|(found, _)| found);
        let mut logins = Vec::new();
        for repository in supported.unwrap_or_default() {
            let login = self.read_as(&repository).await;
            logins.push(format!("{}={login}", repository.key()));
        }
        logins.join(" ")
    }

    /// An answer given less than `ttl` ago, or `merged_ttl` for a merged pull
    /// request.
    pub(crate) fn held(&self, key: &str, ttl: i64, merged_ttl: i64) -> Option<Value> {
        let held = self.held_since(key, ttl, merged_ttl)?;
        Some(held.0)
    }

    /// [`Self::held`], with when the host was asked for it.
    pub(crate) fn held_since(&self, key: &str, ttl: i64, merged_ttl: i64) -> Option<(Value, i64)> {
        let cache = lock(&self.cache);
        let held = cache.get(key)?;
        let ttl = if held.value["state"] == "merged" {
            merged_ttl
        } else {
            ttl
        };
        (self.clock.now_millis() - held.at < ttl).then(|| (held.value.clone(), held.read_at))
    }

    /// Notes that the answer just kept was asked for at `read_at`.
    pub(crate) fn dated(&self, key: &str, read_at: i64) {
        if let Some(held) = lock(&self.cache).get_mut(key) {
            held.read_at = read_at;
        }
    }

    /// Forgets one answer.
    pub(crate) fn release(&self, key: &str) {
        lock(&self.cache).shift_remove(key);
    }

    pub(crate) fn hold(&self, key: String, answer: Value) {
        self.hold_entry(key, None, answer);
    }

    /// Holds an answer about one pull request, to be forgotten with it.
    pub(crate) fn hold_about(&self, key: String, about: About, answer: Value) {
        self.hold_entry(key, Some(about), answer);
    }

    /// The same for an answer whose read began at `mark`: not held when the
    /// pull request was forgotten meanwhile, since it may lack what was done.
    pub(crate) fn hold_read(&self, key: String, about: About, mark: u64, answer: Value) {
        let mut cache = lock(&self.cache);
        // Whoever forgets marks first and clears this cache then.
        if self.mark(&about) == mark {
            self.put(&mut cache, key, Some(about), answer);
        }
    }

    fn hold_entry(&self, key: String, about: Option<About>, value: Value) {
        self.put(&mut lock(&self.cache), key, about, value);
    }

    fn put(
        &self,
        cache: &mut IndexMap<String, Answered>,
        key: String,
        about: Option<About>,
        value: Value,
    ) {
        cache.shift_remove(&key);
        while cache.len() >= CACHE_CAPACITY {
            cache.shift_remove_index(0);
        }
        let diff = key.starts_with("diff ");
        let at = self.clock.now_millis();
        let answered = Answered {
            at,
            read_at: at,
            value,
            about,
        };
        cache.insert(key, answered);
        if !diff {
            return;
        }
        // The patches together stay within their budget, the newest first.
        let mut bytes = 0;
        let mut over = Vec::new();
        for (key, held) in cache.iter().rev() {
            if key.starts_with("diff ") {
                bytes += held.value["patch"].as_str().map_or(0, str::len) * 2;
                if bytes > DIFF_BUDGET_BYTES {
                    over.push(key.clone());
                }
            }
        }
        for key in over {
            cache.shift_remove(&key);
        }
    }

    /// Held while one caller reads what `key` names, so that those who ask
    /// meanwhile find its answer (`Cache.get` upstream).
    pub(crate) fn flight(&self, key: String) -> Arc<tokio::sync::Mutex<()>> {
        let mut flights = lock(&self.flights);
        if flights.len() >= CACHE_CAPACITY {
            flights.retain(|_, held| Arc::strong_count(held) > 1);
        }
        Arc::clone(flights.entry(key).or_default())
    }

    /// A cheap read of whether anything a watch reports may have changed, or
    /// `None` where it cannot say.
    pub async fn watch_fingerprint(
        &self,
        input: &Value,
    ) -> Result<Option<Fingerprint>, ReadFailure> {
        if let Some((glab, repository)) = self.on_gitlab(input).await {
            let number = input["number"].as_u64().unwrap_or_default();
            return self.gitlab_fingerprint(glab, &repository, number).await;
        }
        // Forgejo's, Bitbucket's, Azure DevOps', GitCafe's and Origin's are not read.
        if self.on_forgejo(input).await.is_some()
            || self.on_bitbucket(input).await.is_some()
            || self.on_azure(input).await.is_some()
            || self.on_gitcafe(input).await.is_some()
            || self.on_tanstack(input).await.is_some()
            || self.on_origin(input).await.is_some()
        {
            return Ok(None);
        }
        let repository = self.addressed(input).await;
        let repository = repository.map_err(|error| ReadFailure::of_wire(&error))?;
        let Some((owner, name)) = repository.name.split_once('/') else {
            return Ok(None);
        };
        let request = GraphQlRequest {
            query: include_str!("github/queries/watch_fingerprint.graphql")
                .trim_end()
                .to_owned(),
            operation_name: "PullRequestWatchFingerprint".to_owned(),
            variables: json!({
                "owner": owner,
                "name": name,
                "number": input["number"],
                "mergeQueue": repository.host == "github.com",
            }),
            max_bytes: None,
            timeout: None,
        };
        let context = repository.context("getPullRequestWatchFingerprint");
        let answer = self.github.graphql(&context, request).await;
        let data = answer.and_then(crate::github::GraphQlAnswer::strict);
        let data = match data {
            Ok(data) => data,
            Err(GitHubError::NotFound { .. }) => return Ok(None),
            Err(error) => return Err(ReadFailure::from(error)),
        };
        Ok(fingerprint(&data["repository"]["pullRequest"]))
    }

    /// Upstream's `pullRequests.list`, or its error.
    pub async fn list(&self, input: &Value) -> Result<Value, Value> {
        let mark = lock(&self.marks).of_all();
        let key = format!("list {} {input}", self.list_logins(input).await);
        if let Some(held) = self.held(&key, LIST_TTL_MS, LIST_TTL_MS) {
            return Ok(held);
        }
        let answer = self.list_uncached(input).await?;
        let mut cache = lock(&self.cache);
        // Not when everything was forgotten meanwhile, as with a change of the
        // accounts. Whoever forgets marks first and clears this cache then.
        if lock(&self.marks).of_all() == mark {
            self.put(&mut cache, key, None, answer.clone());
        }
        drop(cache);
        Ok(answer)
    }

    async fn list_uncached(&self, raw: &Value) -> Result<Value, Value> {
        let cursors = self.cursors(raw)?;
        let input = Input {
            state: text(raw, "state").unwrap_or("open").to_owned(),
            involvement: text(raw, "involvement").unwrap_or("all").to_owned(),
            limit: raw["limit"]
                .as_u64()
                .and_then(|limit| usize::try_from(limit).ok())
                .unwrap_or(DEFAULT_LIMIT),
            query: talia_prims::js::trim(text(raw, "query").unwrap_or_default()).to_owned(),
            filters: raw.get("filters").filter(|f| !f.is_null()).cloned(),
        };
        let found = self.found(raw).await?;
        let of = |wanted: &str| -> Vec<Repository> {
            let matching = found.iter().filter(|(kind, _)| kind == wanted);
            matching.map(|(_, repository)| repository.clone()).collect()
        };
        let (lab, forge) = (of("gitlab"), of("forgejo"));
        let served = |host: &str| self.bitbucket.as_ref().is_some_and(|api| api.serves(host));
        let mut bucket = of("bitbucket");
        bucket.retain(|repository| served(&repository.host));
        let azures = of("azure-devops");
        let mut cafes = of("gitcafe");
        let cafe_served = |host: &str| self.gitcafe.is_some() && GitCafe::serves(host);
        cafes.retain(|repository| cafe_served(&repository.host));
        let sources = of(tanstack::KIND);
        let origins = of("cursor-origin");
        let (mut supported, mut unimplemented) = partition(found);
        for repository in &mut supported {
            repository.login = self.read_as(repository).await;
        }
        unimplemented.retain(|(host, kind, _)| match kind.as_str() {
            "gitlab" => self.glab.is_none(),
            "forgejo" => self.gt.is_none(),
            "bitbucket" => !served(host),
            "azure-devops" => self.azure.is_none(),
            "gitcafe" => !cafe_served(host),
            tanstack::KIND => self.hosted.is_none(),
            "cursor-origin" => self.origin.is_none(),
            _ => true,
        });
        let lab = async {
            match &self.glab {
                Some(glab) if !lab.is_empty() => {
                    self.gitlab_list(glab, &lab, raw, input.limit, cursors.as_ref())
                        .await
                }
                _ => Listed::default(),
            }
        };
        let forge = async {
            match &self.gt {
                Some(gt) if !forge.is_empty() => {
                    self.forgejo_list(gt, &forge, raw, input.limit, cursors.as_ref())
                        .await
                }
                _ => Listed::default(),
            }
        };
        let bucket = async {
            match &self.bitbucket {
                Some(api) if !bucket.is_empty() => {
                    self.bitbucket_list(api, &bucket, raw, input.limit, cursors.as_ref())
                        .await
                }
                _ => BitbucketListed::default(),
            }
        };
        let azure = async {
            match &self.azure {
                Some(pages) if !azures.is_empty() => {
                    self.azure_list(pages, &azures, raw, input.limit, cursors.as_ref())
                        .await
                }
                _ => AzureListed::default(),
            }
        };
        let cafe = async {
            match &self.gitcafe {
                Some(api) if !cafes.is_empty() => {
                    self.gitcafe_list(api, &cafes, raw, input.limit, cursors.as_ref())
                        .await
                }
                _ => GitCafeListed::default(),
            }
        };
        let source = async {
            match &self.hosted {
                Some(api) if !sources.is_empty() => {
                    self.tanstack_list(api, &sources, raw, input.limit, cursors.as_ref())
                        .await
                }
                _ => TanStackListed::default(),
            }
        };
        let origin = async {
            match &self.origin {
                Some(pages) if !origins.is_empty() => {
                    self.origin_list(pages, &origins, raw, input.limit, cursors.as_ref())
                        .await
                }
                _ => OriginListed::default(),
            }
        };

        // By account, each with the repository its viewer is asked with.
        let mut accounts: Vec<&Repository> = Vec::new();
        for repository in &supported {
            let account = repository.account();
            match accounts.iter_mut().find(|each| each.account() == account) {
                Some(first) if repository.name < first.name => *first = repository,
                Some(_) => {}
                None => accounts.push(repository),
            }
        }
        let selected: Vec<&Repository> = supported
            .iter()
            .filter(|repository| {
                cursors
                    .as_ref()
                    .is_none_or(|cursors| cursors.contains_key(&repository.key()))
            })
            .collect();
        let cursor_of = |repository: &Repository| {
            cursors
                .as_ref()
                .and_then(|cursors| cursors.get(&repository.key()))
        };
        let github = async {
            let viewers: Vec<Result<String, ReadFailure>> =
                join_all(accounts.iter().map(|first| self.viewer(first))).await;
            // Repositories of one account that stopped at one time are
            // searched together.
            let mut groups: Vec<(String, Vec<(&Repository, &str)>)> = Vec::new();
            for repository in &selected {
                let account = repository.account();
                let at = accounts.iter().position(|each| each.account() == account);
                let Some(Some(Ok(viewer))) = at.map(|at| viewers.get(at)) else {
                    continue;
                };
                let at = cursor_of(repository).map_or("", |c| c.updated_before.as_str());
                let key = format!("{}\n{}\n{at}", account.0, account.1);
                match groups.iter_mut().find(|(each, _)| *each == key) {
                    Some((_, group)) => group.push((repository, viewer.as_str())),
                    None => groups.push((key, vec![(repository, viewer.as_str())])),
                }
            }
            let reads = groups.iter().flat_map(|(_, group)| {
                group
                    .chunks(SEARCH_CHUNK)
                    .map(|chunk| self.read_together(chunk, &input, raw, &cursors))
            });
            let batches: Vec<Batch> = join_all(reads).await.into_iter().flatten().collect();
            (viewers, batches)
        };
        // Side by side: a host that hangs holds up no other.
        let (lab, forge, bucket, azure, cafe, source, origin, (viewers, batches)) =
            tokio::join!(lab, forge, bucket, azure, cafe, source, origin, github);
        let (bucket, bucket_failure) = (bucket.listed, bucket.failure);
        let (azure, azure_failure) = (azure.listed, azure.failure);
        let (cafe, cafe_failure) = (cafe.listed, cafe.failure);
        let (source, source_failure) = (source.listed, source.failure);
        let (origin, origin_failure) = (origin.listed, origin.failure);
        let viewer_of = |repository: &Repository| {
            let account = repository.account();
            let at = accounts.iter().position(|each| each.account() == account)?;
            viewers.get(at)
        };

        let mut providers = Vec::new();
        let mut known = Map::new();
        let mut hosts: Vec<&str> = Vec::new();
        for first in &accounts {
            if !hosts.contains(&first.host.as_str()) {
                hosts.push(&first.host);
            }
        }
        for host in hosts {
            let of_host = accounts.iter().zip(&viewers);
            let of_host = of_host.filter(|(first, _)| first.host == host);
            // One account of the host that answers makes it usable.
            let login = of_host.clone().find_map(|(_, viewer)| viewer.as_ref().ok());
            let failure = of_host
                .clone()
                .find_map(|(_, viewer)| viewer.as_ref().err());
            let detail = match (login, failure) {
                (Some(login), _) => {
                    known.insert(host.to_owned(), json!(login));
                    Value::Null
                }
                (None, Some(failure)) => {
                    json!(requirement(&failure.reason).unwrap_or(&failure.detail))
                }
                (None, None) => Value::Null,
            };
            let count = supported.iter().filter(|r| r.host == host).count();
            providers.push(json!({
                "host": host,
                "kind": "github",
                "searchesOnHost": true,
                "actions": ACTIONS,
                "projectCount": count,
                "configured": login.is_some(),
                "detail": detail,
            }));
        }
        for (host, kind, count) in &unimplemented {
            providers.push(json!({
                "host": host,
                "kind": kind,
                "searchesOnHost": false,
                "actions": [],
                "projectCount": count,
                "configured": false,
                "detail": "This host cannot be browsed here yet.",
            }));
        }

        let mut readable = false;
        let mut errors = Vec::new();
        let mut blocking: Vec<&ReadFailure> = Vec::new();
        for repository in &selected {
            match viewer_of(repository) {
                Some(Ok(_)) => readable = true,
                other => {
                    let failure = other.and_then(|viewer| viewer.as_ref().err());
                    blocking.extend(failure);
                    errors.push(project_error(repository, failure));
                }
            }
        }
        known.extend(lab.viewers);
        providers.extend(lab.providers);
        errors.extend(lab.errors);
        known.extend(forge.viewers);
        providers.extend(forge.providers);
        errors.extend(forge.errors);
        known.extend(bucket.viewers);
        providers.extend(bucket.providers);
        errors.extend(bucket.errors);
        known.extend(azure.viewers);
        providers.extend(azure.providers);
        errors.extend(azure.errors);
        known.extend(cafe.viewers);
        providers.extend(cafe.providers);
        errors.extend(cafe.errors);
        known.extend(source.viewers);
        providers.extend(source.providers);
        errors.extend(source.errors);
        known.extend(origin.viewers);
        providers.extend(origin.providers);
        errors.extend(origin.errors);
        let elsewhere = lab.read
            || forge.read
            || bucket.read
            || azure.read
            || cafe.read
            || source.read
            || origin.read;
        if !readable && !elsewhere {
            let answer = json!({
                "viewers": known,
                "providers": providers,
                "entries": [],
                "errors": errors,
                "truncated": false,
                "nextCursors": {},
            });
            let unusable = blocking
                .iter()
                .find(|failure| requirement(&failure.reason).is_some());
            // GitHub's failure is said first, unless only Bitbucket's asks the
            // user for something.
            let of_bucket = bucket_failure
                .map(|failure| unavailable(&failure, "list"))
                .or_else(|| azure_failure.map(|it| crate::azure_page::unavailable(it, "list")))
                .or_else(|| cafe_failure.map(|it| crate::gitcafe_page::unavailable(&it, "list")))
                .or_else(|| source_failure.map(|it| tanstack::unavailable(&it, "list")))
                .or_else(|| origin_failure.map(|it| crate::origin::unavailable(&it, "list")));
            let asks = |wire: &Value| wire["_tag"] == "PullRequestUnavailableError";
            let mut error = match (unusable, of_bucket) {
                (Some(failure), _) => failure.wire(),
                (None, Some(of_bucket)) if asks(&of_bucket) || blocking.is_empty() => of_bucket,
                (None, _) => match blocking.first() {
                    Some(failure) => failure.wire(),
                    None => return Ok(answer),
                },
            };
            if error["_tag"] == "PullRequestOperationError" {
                error["operation"] = json!("list");
            }
            error["listResult"] = answer;
            return Err(error);
        }

        let mut next = Map::new();
        for repository in &selected {
            let unread = !matches!(viewer_of(repository), Some(Ok(_)));
            if unread && let Some(cursor) = raw["cursors"].get(repository.key()) {
                next.insert(repository.key(), cursor.clone());
            }
        }
        next.extend(lab.next);
        next.extend(forge.next);
        next.extend(bucket.next);
        next.extend(azure.next);
        next.extend(cafe.next);
        next.extend(source.next);
        next.extend(origin.next);
        let mut entries = lab.entries;
        entries.extend(forge.entries);
        entries.extend(bucket.entries);
        entries.extend(azure.entries);
        entries.extend(cafe.entries);
        entries.extend(source.entries);
        entries.extend(origin.entries);
        let mut truncated = lab.truncated
            || forge.truncated
            || bucket.truncated
            || azure.truncated
            || cafe.truncated
            || source.truncated
            || origin.truncated;
        for batch in batches {
            if let Some(cursor) = batch.next_cursor {
                next.insert(batch.key, json!(cursor));
            }
            truncated |= batch.truncated;
            entries.extend(batch.entries);
            errors.extend(batch.errors);
        }
        entries.sort_by(|a, b| {
            let at = |v: &Value| text(v, "updatedAt").unwrap_or_default().to_owned();
            at(b).cmp(&at(a))
        });
        Ok(json!({
            "viewers": known,
            "providers": providers,
            "entries": entries,
            "errors": errors,
            "truncated": truncated || !next.is_empty(),
            "nextCursors": next,
        }))
    }

    fn cursors(&self, raw: &Value) -> Result<Option<HashMap<String, Cursor>>, Value> {
        let Some(given) = raw.get("cursors").and_then(Value::as_object) else {
            return Ok(None);
        };
        let decoded = given.iter().map(|(key, value)| {
            let cursor = value.as_str().and_then(parse_cursor);
            cursor.map(|cursor| (key.clone(), cursor)).ok_or_else(|| {
                json!({
                    "_tag": "PullRequestOperationError",
                    "operation": "list",
                    "detail": "The list could not be carried on from where it left off.",
                })
            })
        });
        decoded.collect::<Result<_, _>>().map(Some)
    }

    /// The repositories of the projects the input names, and the hosts among
    /// them that cannot be read, with their kind and how many are on each.
    pub(crate) async fn repositories(
        &self,
        input: &Value,
    ) -> Result<(Vec<Repository>, Vec<(String, String, usize)>), Value> {
        Ok(partition(self.found(input).await?))
    }

    /// The repositories of the projects the input names, each once, with the
    /// kind of forge it is on.
    pub(crate) async fn found(&self, input: &Value) -> Result<Vec<(String, Repository)>, Value> {
        let unread = || {
            json!({
                "_tag": "PullRequestOperationError",
                "operation": "listProjects",
                "detail": "The project list could not be read.",
            })
        };
        let projects = self.projects.get().ok_or_else(unread)?;
        let shells = projects.list().await.map_err(|_| unread())?;
        let only = text(input, "projectId");
        let among = input.get("projectIds").and_then(Value::as_array);
        let host_wanted = text(input, "host").map(str::to_lowercase);

        let mut found: Vec<(String, Repository)> = Vec::new();
        let mut seen = HashSet::new();
        for shell in shells {
            let Ok(shell) = serde_json::to_value(&shell) else {
                continue;
            };
            let Some(id) = text(&shell, "id") else {
                continue;
            };
            if only.is_some_and(|only| only != id)
                || among.is_some_and(|among| !among.iter().any(|v| v.as_str() == Some(id)))
            {
                continue;
            }
            let Some((kind, host, name)) = self.repository_of(&shell).await else {
                continue;
            };
            if host_wanted.as_ref().is_some_and(|wanted| *wanted != host) {
                continue;
            }
            let mut repository = Repository {
                project_id: id.to_owned(),
                title: text(&shell, "title").unwrap_or_default().to_owned(),
                root: text(&shell, "workspaceRoot").unwrap_or_default().to_owned(),
                host,
                name,
                keyed: None,
                login: String::new(),
            };
            if kind == "azure-devops" {
                name_azure(&mut repository, &shell);
            }
            if seen.insert(repository.key()) {
                found.push((kind, repository));
            }
        }
        Ok(found)
    }

    /// The project the input names as a place to read github.com from, also where
    /// its folder names no repository.
    pub(crate) async fn selected(&self, input: &Value) -> Option<Repository> {
        let wanted = text(input, "projectId")?;
        let shells = self.projects.get()?.list().await.ok()?;
        shells.into_iter().find_map(|shell| {
            let shell = serde_json::to_value(&shell).ok()?;
            (text(&shell, "id") == Some(wanted)).then(|| Repository {
                project_id: wanted.to_owned(),
                title: text(&shell, "title").unwrap_or_default().to_owned(),
                root: text(&shell, "workspaceRoot").unwrap_or_default().to_owned(),
                host: "github.com".to_owned(),
                name: String::new(),
                keyed: None,
                login: String::new(),
            })
        })
    }

    /// The kind of forge, the host and the name of a project's repository.
    async fn repository_of(&self, shell: &Value) -> Option<(String, String, String)> {
        let identity = &shell["repositoryIdentity"];
        if !identity.is_object() {
            let root = text(shell, "workspaceRoot")?;
            let (host, name) = self.remote_of(Path::new(root)).await?;
            return Some(("github".to_owned(), host, name));
        }
        let name = text(identity, "displayName")
            .map(str::to_owned)
            .or_else(|| {
                let owner = text(identity, "owner")?;
                Some(format!("{owner}/{}", text(identity, "name")?))
            });
        // A Forgejo server is its host and port, which only the canonical key
        // of an HTTP remote lacks (`changeRequestHost`).
        let web = match text(identity, "provider") {
            Some("forgejo") => identity["locator"]["remoteUrl"]
                .as_str()
                .and_then(crate::forgejo::web_address),
            _ => None,
        };
        let host = web.map(|(authority, _)| authority).or_else(|| {
            text(identity, "canonicalKey")
                .and_then(|key| key.split('/').next())
                .map(str::to_lowercase)
        });
        match (text(identity, "provider"), host, name) {
            (Some(kind), Some(host), Some(name)) => Some((kind.to_owned(), host, name)),
            _ => None,
        }
    }

    /// Every project's repository, those of several projects each time.
    pub(crate) async fn checkouts(&self) -> Vec<Repository> {
        let Some(projects) = self.projects.get() else {
            return Vec::new();
        };
        let mut found = Vec::new();
        for shell in projects.list().await.unwrap_or_default() {
            let Ok(shell) = serde_json::to_value(&shell) else {
                continue;
            };
            let Some(id) = text(&shell, "id") else {
                continue;
            };
            let Some((kind, host, name)) = self.repository_of(&shell).await else {
                continue;
            };
            let mut repository = Repository {
                project_id: id.to_owned(),
                title: text(&shell, "title").unwrap_or_default().to_owned(),
                root: text(&shell, "workspaceRoot").unwrap_or_default().to_owned(),
                host,
                name,
                keyed: None,
                login: String::new(),
            };
            if kind == "azure-devops" {
                name_azure(&mut repository, &shell);
            }
            found.push(repository);
        }
        found
    }

    /// The GitHub repository of a folder whose identity is not looked up yet.
    async fn remote_of(&self, root: &Path) -> Option<(String, String)> {
        let args = ["remote", "-v"];
        let invoke = Invoke::new("PullRequestService.resolveRepository", root, args)
            .allow_failure()
            .timeout(GIT_TIMEOUT)
            .max_output(1024 * 1024);
        let done = self.git.run(invoke).await.ok()?;
        let found = repository::resolve(&done.stdout, "", None, "github.com").1?;
        Some((found.host.clone(), found.name_with_owner()))
    }

    /// Who `repository` is read as.
    pub(crate) async fn viewer(&self, repository: &Repository) -> Result<String, ReadFailure> {
        let host = &repository.host;
        let now = self.clock.now_millis();
        // Whose answer it is goes by the token asked with.
        let token = self.read_as(repository).await;
        let held = format!("{host}\n{token}");
        if let Some((at, login)) = lock(&self.viewers).get(&held)
            && now - at < VIEWER_TTL_MS
        {
            return Ok(login.clone());
        }
        // Without a login for the repository the host's own is asked.
        let context = Context {
            repository: (!token.is_empty()).then_some(repository.name.as_str()),
            ..Context::new(host, "getRoutingIdentity").interactive(true)
        };
        let response = self.github.rest(&context, RestRequest::get("user")).await?;
        let login = response
            .json()
            .and_then(|user| text(&user, "login").map(str::to_owned))
            .ok_or_else(|| ReadFailure {
                reason: Reason::Failed,
                detail: "GitHub returned an invalid user.".to_owned(),
                operation: "list",
            })?;
        lock(&self.viewers).insert(held, (now, login.clone()));
        Ok(login)
    }

    /// One query about `repository`, whose answer may have no errors.
    pub(crate) async fn graphql(
        &self,
        repository: &Repository,
        operation: &str,
        name: &str,
        query: &str,
        variables: Value,
    ) -> Result<Value, GitHubError> {
        let request = GraphQlRequest {
            query: query.trim_end().to_owned(),
            operation_name: name.to_owned(),
            variables,
            max_bytes: None,
            timeout: None,
        };
        let context = repository.context(operation);
        self.github.graphql(&context, request).await?.strict()
    }

    async fn search(
        &self,
        of: &Repository,
        operation: &str,
        stacks: bool,
        variables: Value,
    ) -> Result<Value, GitHubError> {
        let (name, query) = if stacks {
            (
                "PullRequestSearchWithStacks",
                include_str!("github/queries/search_with_stacks.graphql"),
            )
        } else {
            (
                "PullRequestSearch",
                include_str!("github/queries/search.graphql"),
            )
        };
        let data = self.graphql(of, operation, name, query, variables).await?;
        Ok(data["search"].clone())
    }

    /// `searchPullRequests`: one search over several repositories that are read
    /// as one login, that of the first of them.
    async fn search_across(
        &self,
        first: &Repository,
        repositories: &[&str],
        input: &Input,
        viewer: &str,
        cursor: Option<&Cursor>,
        seen: &HashSet<String>,
    ) -> Result<Option<Page>, GitHubError> {
        let Some(q) = search_query(repositories, input, viewer, cursor) else {
            return Ok(None);
        };
        let host = first.host.as_str();
        let stacks = host.eq_ignore_ascii_case("github.com");
        let ended_short = Mutex::new(false);
        let wanted = (input.limit + 1).min(SEARCH_MAX_ROWS) + seen.len();
        let collected = collect(
            wanted,
            |after, rows| {
                let (q, ended_short) = (&q, &ended_short);
                async move {
                    let rows = rows.clamp(1, SEARCH_MAX_ROWS);
                    let variables =
                        json!({ "q": q, "first": rows, "after": after, "stats": false });
                    let found = self
                        .search(first, "searchPullRequests", stacks, variables)
                        .await?;
                    let mut page = rows::slice(&found, host);
                    if page.end.is_some() && page.raw < rows {
                        *lock(ended_short) = true;
                        page.end = None;
                    }
                    Ok(page)
                }
                .boxed()
            },
            |_| false,
        )
        .await?;
        let raw_items = collected.rows.len();
        let items: Vec<ListRow> = collected
            .rows
            .into_iter()
            .filter(|row| row.repository.is_some())
            .filter(|row| {
                let repository = row.repository.as_deref().unwrap_or_default();
                let held = format!("{}#{}", repository.trim().to_lowercase(), row.number);
                cursor.is_none_or(|cursor| row.updated_at != cursor.updated_before)
                    || !seen.contains(&held)
            })
            .collect();
        let dropped = raw_items - items.len();
        let truncated = collected.truncated
            || *lock(&ended_short)
            || collected.raw.saturating_sub(dropped) > input.limit;
        let mut rows = items;
        rows.truncate(input.limit);
        Ok(Some(Page {
            rows,
            truncated,
            continues: true,
        }))
    }

    /// `listPullRequests`: one repository, by search, or by its own listing
    /// where search answers nothing.
    async fn list_one(
        &self,
        repository: &Repository,
        input: &Input,
        viewer: &str,
        cursor: Option<&Cursor>,
    ) -> Result<Page, ReadFailure> {
        let host = repository.host.as_str();
        let invalid = || ReadFailure {
            reason: Reason::Failed,
            detail: "The repository name is not valid.".to_owned(),
            operation: "list",
        };
        let q = search_query(&[&repository.name], input, viewer, cursor).ok_or_else(invalid)?;
        let (owner, name) = repository.name.split_once('/').ok_or_else(invalid)?;
        let seen: HashSet<u64> = cursor
            .map(|cursor| cursor.seen_at.iter().copied().collect())
            .unwrap_or_default();
        let matches = |row: &ListRow| {
            let state = input.state == "all" || row.fields["state"] == input.state.as_str();
            let mine = |login: &str| login.eq_ignore_ascii_case(viewer);
            let involved = match input.involvement.as_str() {
                "all" => true,
                "authored" => row.author_login().is_some_and(mine),
                _ => row.team_requested || row.requested.iter().any(|login| mine(login)),
            };
            state && involved && matches_filters(row, input.filters.as_ref(), viewer)
        };
        let listing_serves = cursor.is_none() && input.query.is_empty();

        let requested = input.limit + 1 + seen.len();
        let searched = collect(
            requested,
            |after, rows| {
                let q = &q;
                async move {
                    let first = rows.clamp(1, SEARCH_MAX_ROWS);
                    let variables =
                        json!({ "q": q, "first": first, "after": after, "stats": true });
                    let found = self
                        .search(repository, "listPullRequests", false, variables)
                        .await?;
                    Ok(rows::slice(&found, host))
                }
                .boxed()
            },
            |_| false,
        )
        .await;
        let searched = searched.map(|collected| {
            let raw_items = collected.rows.len();
            let mut rows: Vec<ListRow> = collected
                .rows
                .into_iter()
                .filter(|row| {
                    !(cursor.is_some_and(|c| row.updated_at == c.updated_before)
                        && seen.contains(&row.number))
                })
                .collect();
            let dropped = raw_items - rows.len();
            let truncated =
                collected.truncated || collected.raw.saturating_sub(dropped) > input.limit;
            rows.truncate(input.limit);
            Page {
                rows,
                truncated,
                continues: true,
            }
        });
        let listed = match searched {
            Ok(page) if !page.rows.is_empty() || !listing_serves => page,
            Err(error) if !(listing_serves && server_error(&error)) => return Err(error.into()),
            _ => {
                let states: &[&str] = match input.state.as_str() {
                    "open" => &["OPEN"],
                    "closed" => &["CLOSED", "MERGED"],
                    "merged" => &["MERGED"],
                    _ => &["OPEN", "CLOSED", "MERGED"],
                };
                let requested = input.limit + 1;
                let collected = collect(
                    requested.max(FALLBACK_MAX_ROWS),
                    |after, rows| {
                        async move {
                            let rows = if after.is_none() {
                                rows.min(requested)
                            } else {
                                rows
                            };
                            let variables = json!({
                                "owner": owner,
                                "name": name,
                                "states": states,
                                "first": rows.clamp(1, SEARCH_MAX_ROWS),
                                "after": after,
                                "stats": true,
                            });
                            let data = self
                                .graphql(
                                    repository,
                                    "listPullRequests",
                                    "PullRequestList",
                                    include_str!("github/queries/list.graphql"),
                                    variables,
                                )
                                .await?;
                            Ok(rows::slice(&data["repository"]["pullRequests"], host))
                        }
                        .boxed()
                    },
                    |rows| rows.iter().filter(|row| matches(row)).count() >= input.limit,
                )
                .await?;
                let mut rows: Vec<ListRow> = collected
                    .rows
                    .into_iter()
                    .filter(|row| matches(row))
                    .collect();
                let truncated = collected.truncated || rows.len() > input.limit;
                rows.truncate(input.limit);
                Page {
                    rows,
                    truncated,
                    continues: false,
                }
            }
        };
        let mut page = listed;
        if host.eq_ignore_ascii_case("github.com") && !page.rows.is_empty() {
            self.add_stacks(repository, &mut page.rows).await;
        }
        Ok(page)
    }

    /// Where each row stands in a stack. Without an answer the rows stay as
    /// they are.
    async fn add_stacks(&self, repository: &Repository, rows: &mut [ListRow]) {
        let Some((owner, name)) = repository.name.split_once('/') else {
            return;
        };
        for chunk in rows.chunks_mut(SEARCH_CHUNK) {
            let mut declared = String::new();
            let mut selected = String::new();
            let mut variables = Map::new();
            for (at, row) in chunk.iter().enumerate() {
                declared.push_str(&format!(
                    "$_{at}_owner:String!$_{at}_name:String!$_{at}_number:Int!"
                ));
                selected.push_str(&format!(
                    "_{at}_repository:repository(owner:$_{at}_owner name:$_{at}_name){{pullRequest(number:$_{at}_number){{stack{{number size baseRefName}}stackEntry{{position}}}}}}"
                ));
                variables.insert(format!("_{at}_owner"), json!(owner));
                variables.insert(format!("_{at}_name"), json!(name));
                variables.insert(format!("_{at}_number"), json!(row.number));
            }
            let query = format!(
                "query PullRequestStackMembership({declared}){{rateLimit{{cost}} {selected}}}"
            );
            let answered = self
                .graphql(
                    repository,
                    "listPullRequestStackMemberships",
                    "PullRequestStackMembership",
                    &query,
                    Value::Object(variables),
                )
                .await;
            let Ok(data) = answered else {
                tracing::warn!(host = %repository.host, "pull request stack membership enrichment failed");
                continue;
            };
            for (at, row) in chunk.iter_mut().enumerate() {
                let pull = &data[format!("_{at}_repository")]["pullRequest"];
                if let Some(stack) = rows::stack(pull) {
                    row.stack = Some(stack);
                }
            }
        }
    }

    /// Asks again for what GitHub had not worked out when it listed the rows.
    async fn resolve_mergeability(&self, of: &Repository, rows: &mut [ListRow]) {
        let pending = |row: &ListRow| {
            row.fields["state"] == "open" && row.fields["mergeability"] == "unknown"
        };
        let mut ids: Vec<&str> = Vec::new();
        for row in rows.iter().filter(|row| pending(row)) {
            if let Some(id) = row.node_id.as_deref()
                && !ids.contains(&id)
            {
                ids.push(id);
            }
        }
        if ids.is_empty() {
            return;
        }
        let never = std::future::pending::<()>();
        let _ = talia_prims::timeout(self.clock.as_ref(), MERGEABILITY_DELAY, never).await;
        let batches = join_all(ids.chunks(SEARCH_CHUNK).map(|chunk| async move {
            let asked = self.graphql(
                of,
                "listMergeability",
                "PullRequestMergeability",
                include_str!("github/queries/mergeability.graphql"),
                json!({ "ids": chunk }),
            );
            let asked = talia_prims::timeout(self.clock.as_ref(), MERGEABILITY_TIMEOUT, asked);
            match asked.await {
                Some(Ok(data)) => data["nodes"].as_array().cloned().unwrap_or_default(),
                _ => Vec::new(),
            }
        }))
        .await;
        let found: Vec<Value> = batches.into_iter().flatten().collect();
        for row in rows.iter_mut() {
            if !pending(row) {
                continue;
            }
            let Some(id) = row.node_id.as_deref() else {
                continue;
            };
            let Some(now) = found.iter().find(|node| node["id"] == id) else {
                continue;
            };
            if now["state"] == "OPEN"
                && now["headRefName"] == row.fields["headBranch"]
                && now["baseRefName"] == row.fields["baseBranch"]
                && now["updatedAt"] == row.updated_at.as_str()
            {
                let mergeability = match now["mergeable"].as_str() {
                    Some("MERGEABLE") => "mergeable",
                    Some("CONFLICTING") => "conflicting",
                    _ => "unknown",
                };
                row.fields
                    .insert("mergeability".to_owned(), json!(mergeability));
            }
        }
    }

    fn held_coverage(&self, key: &str) -> Option<bool> {
        let now = self.clock.now_millis();
        let coverage = lock(&self.coverage);
        let (at, covered) = coverage.get(key)?;
        (now - at < COVERAGE_TTL_MS).then_some(*covered)
    }

    /// Whether search knows the repository at all. Lists that are read at the
    /// same time ask once.
    async fn covered(&self, repository: &Repository, viewer: &str) -> bool {
        let key = format!("{} {}", repository.key(), self.read_as(repository).await);
        if let Some(covered) = self.held_coverage(&key) {
            return covered;
        }
        let flight = self.flight(format!("coverage {key}"));
        let _turn = flight.lock().await;
        if let Some(covered) = self.held_coverage(&key) {
            return covered;
        }
        let now = self.clock.now_millis();
        let input = Input {
            state: "all".to_owned(),
            involvement: "all".to_owned(),
            limit: 1,
            query: String::new(),
            filters: None,
        };
        let names = [repository.name.as_str()];
        let found = self
            .search_across(repository, &names, &input, viewer, None, &HashSet::new())
            .await;
        match found {
            Ok(page) => {
                let covered = page.is_some_and(|page| !page.rows.is_empty());
                lock(&self.coverage).insert(key, (now, covered));
                covered
            }
            Err(_) => false,
        }
    }

    /// One repository's slice, read on its own.
    async fn read_slice(
        &self,
        repository: &Repository,
        viewer: &str,
        input: &Input,
        cursor: Option<&Cursor>,
        given: Option<&Value>,
    ) -> Batch {
        // Before the host is asked, so that a slow answer keeps its true age.
        let observed = self.clock.now_millis();
        match self.list_one(repository, input, viewer, cursor).await {
            Ok(mut page) => {
                self.resolve_mergeability(repository, &mut page.rows).await;
                if page.continues {
                    request_viewer(&mut page.rows, input, viewer);
                }
                let items: Vec<&ListRow> =
                    page.rows.iter().filter(|row| unsent(row, cursor)).collect();
                let entries = items
                    .iter()
                    .filter(|row| matches_filters(row, input.filters.as_ref(), viewer))
                    .map(|row| entry(repository, row, viewer, observed))
                    .collect();
                let oldest = page.rows.iter().map(|row| row.updated_at.as_str()).min();
                let next_cursor =
                    oldest
                        .filter(|_| page.continues && page.truncated)
                        .map(|oldest| {
                            let fetched: Vec<(u64, &str)> = page.rows.iter().map(seen_as).collect();
                            cursor_at(cursor, oldest, &fetched, items.len())
                        });
                Batch {
                    key: repository.key(),
                    entries,
                    errors: Vec::new(),
                    truncated: page.truncated,
                    next_cursor,
                }
            }
            Err(failure) => {
                let mut error = project_error(repository, Some(&failure));
                let reason = match failure.reason {
                    Reason::MissingTool => Some("missing-tool"),
                    Reason::Unauthenticated => Some("unauthenticated"),
                    Reason::RateLimited(_) => Some("rate-limited"),
                    Reason::NotFound => Some("not-found"),
                    _ => None,
                };
                if let Some(reason) = reason {
                    error["reason"] = json!(reason);
                }
                Batch {
                    key: repository.key(),
                    entries: Vec::new(),
                    errors: vec![error],
                    // The same slice is tried again with the next load.
                    truncated: cursor.is_some(),
                    next_cursor: cursor.and(given).and_then(Value::as_str).map(str::to_owned),
                }
            }
        }
    }

    /// Reads a repository until it has a page of rows that pass the filters.
    async fn read_repository(
        &self,
        repository: &Repository,
        viewer: &str,
        input: &Input,
        raw: &Value,
        cursor: Option<&Cursor>,
    ) -> Batch {
        let given = raw["cursors"].get(repository.key());
        let mut batch = self
            .read_slice(repository, viewer, input, cursor, given)
            .await;
        let mut reads = 1;
        while input.filters.is_some()
            && batch.errors.is_empty()
            && batch.entries.len() < input.limit
            && reads < FILTERED_READS
        {
            let Some(at) = batch.next_cursor.as_deref().and_then(parse_cursor) else {
                break;
            };
            let next = self
                .read_slice(repository, viewer, input, Some(&at), given)
                .await;
            // A slice that failed keeps the cursor before it.
            if !next.errors.is_empty() {
                break;
            }
            let mut entries = std::mem::take(&mut batch.entries);
            entries.extend(next.entries);
            batch = Batch { entries, ..next };
            reads += 1;
        }
        batch
    }

    fn read_together<'a>(
        &'a self,
        chunk: &'a [(&'a Repository, &'a str)],
        input: &'a Input,
        raw: &'a Value,
        cursors: &'a Option<HashMap<String, Cursor>>,
    ) -> BoxFuture<'a, Vec<Batch>> {
        async move {
            let cursor_of = |repository: &Repository| {
                cursors
                    .as_ref()
                    .and_then(|cursors| cursors.get(&repository.key()))
            };
            let Some(&(first, viewer)) = chunk.first() else {
                return Vec::new();
            };
            let names: Vec<&str> = chunk.iter().map(|(r, _)| r.name.as_str()).collect();
            let seen: HashSet<String> = chunk
                .iter()
                .flat_map(|(repository, _)| {
                    let name = repository.name.trim().to_lowercase();
                    cursor_of(repository)
                        .map(|cursor| cursor.seen_at.clone())
                        .unwrap_or_default()
                        .into_iter()
                        .map(move |number| format!("{name}#{number}"))
                })
                .collect();
            let cursor = cursor_of(first);
            let observed = self.clock.now_millis();
            let searched = self
                .search_across(first, &names, input, viewer, cursor, &seen)
                .await;
            let Ok(Some(mut page)) = searched else {
                return join_all(chunk.iter().map(|(repository, viewer)| {
                    self.read_repository(repository, viewer, input, raw, cursor_of(repository))
                }))
                .await;
            };

            // Search says nothing of a repository it does not index.
            let answered: HashSet<String> = page
                .rows
                .iter()
                .filter_map(|row| row.repository.as_deref())
                .map(str::to_lowercase)
                .collect();
            for (repository, _) in chunk {
                if answered.contains(&repository.name.to_lowercase()) {
                    let now = self.clock.now_millis();
                    let login = self.read_as(repository).await;
                    let key = format!("{} {login}", repository.key());
                    lock(&self.coverage).insert(key, (now, true));
                }
            }
            // A full first slice may only have cut the rows off.
            let cut = cursor.is_none() && page.truncated;
            let silent: Vec<BoxFuture<'_, Option<String>>> = chunk
                .iter()
                .map(|&(repository, _)| (repository, repository.name.to_lowercase()))
                .filter(|(_, name)| !answered.contains(name))
                .map(|(repository, name)| {
                    async move {
                        let known = !cut && self.covered(repository, viewer).await;
                        (!known).then_some(name)
                    }
                    .boxed()
                })
                .collect();
            let silent = stream::iter(silent).buffer_unordered(COVERAGE_CONCURRENCY);
            let unresolved = silent
                .filter_map(std::future::ready)
                .collect::<HashSet<String>>();
            // Neither waits for the other, and no repository for the one before it.
            let (unresolved, ()) =
                tokio::join!(unresolved, self.resolve_mergeability(first, &mut page.rows));
            request_viewer(&mut page.rows, input, viewer);
            let boundary = page.rows.iter().map(|row| row.updated_at.as_str()).min();

            join_all(chunk.iter().map(|&(repository, viewer)| {
                let name = repository.name.to_lowercase();
                let fetched: Vec<&ListRow> = page
                    .rows
                    .iter()
                    .filter(|row| {
                        row.repository
                            .as_deref()
                            .is_some_and(|found| found.trim().eq_ignore_ascii_case(&name))
                    })
                    .collect();
                let alone = fetched.is_empty() && unresolved.contains(&name);
                let here = cursor_of(repository);
                let (truncated, page_continues) = (page.truncated, page.continues);
                async move {
                    if alone {
                        return self
                            .read_repository(repository, viewer, input, raw, here)
                            .await;
                    }
                    let items: Vec<&&ListRow> =
                        fetched.iter().filter(|row| unsent(row, here)).collect();
                    let entries = items
                        .iter()
                        .filter(|row| matches_filters(row, input.filters.as_ref(), viewer))
                        .map(|row| entry(repository, row, viewer, observed))
                        .collect();
                    let next_cursor =
                        boundary
                            .filter(|_| truncated && page_continues)
                            .map(|boundary| {
                                let fetched: Vec<(u64, &str)> =
                                    fetched.iter().map(|row| seen_as(row)).collect();
                                cursor_at(here, boundary, &fetched, items.len())
                            });
                    Batch {
                        key: repository.key(),
                        entries,
                        errors: Vec::new(),
                        truncated,
                        next_cursor,
                    }
                }
            }))
            .await
        }
        .boxed()
    }
}

/// A search for what awaits the viewer also finds what awaits their team.
fn request_viewer(rows: &mut [ListRow], input: &Input, viewer: &str) {
    if input.involvement != "reviewing" {
        return;
    }
    for row in rows {
        if !row
            .requested
            .iter()
            .any(|login| login.eq_ignore_ascii_case(viewer))
        {
            row.requested.push(viewer.to_owned());
        }
    }
}

struct Collected {
    rows: Vec<ListRow>,
    raw: usize,
    truncated: bool,
}

/// Pages of up to a hundred until `wanted` rows have arrived, `enough` holds,
/// or GitHub has no more.
async fn collect<'a, F>(
    wanted: usize,
    mut page: F,
    enough: impl Fn(&[ListRow]) -> bool,
) -> Result<Collected, GitHubError>
where
    F: FnMut(Option<String>, usize) -> BoxFuture<'a, Result<Slice, GitHubError>>,
{
    let mut rows = Vec::new();
    let mut raw = 0;
    let mut seen = HashSet::new();
    let mut after = None;
    let mut truncated = false;
    loop {
        let read = page(after, wanted.saturating_sub(raw)).await?;
        raw += read.raw;
        rows.extend(read.rows);
        let Some(next) = read.end else { break };
        if seen.contains(&next) || raw >= wanted || enough(&rows) {
            truncated = true;
            break;
        }
        seen.insert(next.clone());
        after = Some(next);
    }
    Ok(Collected {
        rows,
        raw,
        truncated,
    })
}

/// `toPullRequestWatchFingerprint`.
fn fingerprint(pr: &Value) -> Option<Fingerprint> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let count = |value: &Value| value.as_u64().unwrap_or_default().to_string();
    let newest = |connection: &Value| {
        let nodes = connection["nodes"].as_array().into_iter().flatten();
        nodes
            .filter_map(|node| node["lastEditedAt"].as_str())
            .max()
            .unwrap_or_default()
            .to_owned()
    };
    let states = |counts: &Value| {
        let mut shown: Vec<String> = counts
            .as_array()
            .into_iter()
            .flatten()
            .filter(|each| each["count"].as_u64().unwrap_or_default() > 0)
            .map(|each| format!("{}:{}", text(&each["state"]), count(&each["count"])))
            .collect();
        shown.sort();
        shown.join(",")
    };
    if pr.is_null() {
        return None;
    }
    let contexts = &pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["contexts"];
    Some(Fingerprint {
        covers_detail: false,
        status: [
            text(&pr["state"]),
            text(&pr["mergeable"]),
            text(&pr["headRefOid"]),
            states(&contexts["checkRunCountsByState"]),
            states(&contexts["statusContextCountsByState"]),
            count(&pr["mergeQueueRemovals"]["filteredCount"]),
        ]
        .join(" "),
        remarks: [
            count(&pr["comments"]["totalCount"]),
            newest(&pr["comments"]),
            count(&pr["reviews"]["totalCount"]),
            newest(&pr["reviews"]),
            count(&pr["reviewThreads"]["totalCount"]),
        ]
        .join(" "),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cursor_is_read_back_or_refused() {
        let read = parse_cursor("2026-01-02T00:00:08Z|2|8,9").unwrap();
        assert_eq!((read.delivered, read.seen_at), (2, vec![8, 9]));
        assert!(parse_cursor("2026-01-02T00:00:08.5+01:00|0|").is_some());
        for bad in [
            "later",
            "2026-01-02T00:00:08Z|x|",
            "2026-01-02 OR repo:x|1|",
        ] {
            assert!(parse_cursor(bad).is_none(), "{bad}");
        }
    }
}
