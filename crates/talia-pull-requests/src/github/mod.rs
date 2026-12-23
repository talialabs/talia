//! The one client of GitHub: every REST and GraphQL request goes through
//! here, so that they share the credential, eight slots, the quota reserve and
//! the pauses of a host (`GitHubRequestPolicy.ts`, `GitHubRest.ts`,
//! `gitHubGraphQlClient.ts`).

mod app;
mod batch;
mod credentials;
mod errors;
mod events;
mod limits;
mod pulls;
pub(crate) mod rows;
mod summary;
mod transport;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

pub use app::{APP_NAME, AppConfig, SignInFailure, SignInPrompt, Web, web_address};
pub use hyper::Method;
pub use hyper::header::HeaderMap;
use hyper::header::{HeaderName, HeaderValue};
use indexmap::IndexMap;
use serde_json::{Value, json};
pub(crate) use summary::actor;
use talia_prims::Clock;
use tokio::sync::{OnceCell, Semaphore};
pub use transport::{Answer, Transport};

pub use credentials::{
    Credential, GhProcess, HostSettings, NoSettings, decoded_settings, environment_token,
    host_accounts_for, is_github_host, normalize_host,
};
pub(crate) use errors::ACCESS_HINT_STAKES;
pub use errors::{CredentialError, GitHubError, Source, credential_access_hint, retry_hint};
pub use limits::{GraphQlProblem, LimitKind, rate_limit_kind};
pub use pulls::{HeadPullRequest, State, Wanted};

use credentials::Credentials;
pub(crate) use limits::{Limits, retry_at_from_header};

/// GitHub's secondary limits punish bursts.
const CONCURRENCY: usize = 8;
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
const DEFAULT_MAX_BYTES: usize = 8 * 1024 * 1024;

/// Where the two APIs of a host are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoints {
    pub rest: String,
    pub graphql: String,
}

/// `gitHubApiUrls`.
pub fn api_endpoints(host: &str) -> Endpoints {
    let host = normalize_host(host);
    let (rest, graphql) = if host == "github.com" {
        (
            "https://api.github.com".to_owned(),
            "https://api.github.com/graphql".to_owned(),
        )
    } else if host.ends_with(".ghe.com") {
        (
            format!("https://api.{host}"),
            format!("https://api.{host}/graphql"),
        )
    } else {
        (
            format!("https://{host}/api/v3"),
            format!("https://{host}/api/graphql"),
        )
    };
    Endpoints { rest, graphql }
}

pub type EndpointsFor = Arc<dyn Fn(&str) -> Endpoints + Send + Sync>;

/// What the client is made of. Tests give their own `gh`, clock and addresses.
pub struct GitHubConfig {
    pub gh: GhProcess,
    pub clock: Arc<dyn Clock>,
    pub settings: Arc<dyn HostSettings>,
    pub endpoints: EndpointsFor,
}

/// Which request this is, for errors, quota and the choice of account.
#[derive(Clone, Debug)]
pub struct Context<'a> {
    pub host: &'a str,
    /// Upstream's name of the operation.
    pub operation: &'a str,
    /// `owner/name` or an owner: Settings may choose a login for it.
    pub repository: Option<&'a str>,
    /// A person waits for the answer, so the quota reserve may be spent and a
    /// pause is tried anyway.
    pub interactive: bool,
    /// The credential to keep to, across account switches.
    pub pinned: Option<&'a Credential>,
}

impl<'a> Context<'a> {
    pub fn new(host: &'a str, operation: &'a str) -> Self {
        Self {
            host,
            operation,
            repository: None,
            interactive: false,
            pinned: None,
        }
    }

    #[must_use]
    pub fn repository(mut self, repository: &'a str) -> Self {
        self.repository = Some(repository);
        self
    }

    #[must_use]
    pub fn interactive(mut self, interactive: bool) -> Self {
        self.interactive = interactive;
        self
    }
}

/// One REST request. `path` is relative to the API root, with its query.
#[derive(Clone, Debug)]
pub struct RestRequest {
    pub method: Method,
    pub path: String,
    pub body: Option<Value>,
    /// Defaults to `application/vnd.github+json`.
    pub accept: Option<&'static str>,
    /// Revalidates a cached answer: 304 then succeeds without spending quota.
    pub if_none_match: Option<String>,
    pub max_bytes: Option<usize>,
    pub timeout: Option<Duration>,
}

impl RestRequest {
    pub fn get(path: impl Into<String>) -> Self {
        Self::new(Method::GET, path)
    }

    pub fn new(method: Method, path: impl Into<String>) -> Self {
        Self {
            method,
            path: path.into(),
            body: None,
            accept: None,
            if_none_match: None,
            max_bytes: None,
            timeout: None,
        }
    }

    #[must_use]
    pub fn body(mut self, body: Value) -> Self {
        self.body = Some(body);
        self
    }
}

#[derive(Debug)]
pub struct RestResponse {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: String,
    /// The answer was longer than the cap and `body` is its start.
    pub truncated: bool,
    /// The body is not UTF-8: a binary file.
    pub invalid_utf8: bool,
}

impl RestResponse {
    pub fn header(&self, name: &str) -> Option<String> {
        header_text(&self.headers, name)
    }

    pub fn json(&self) -> Option<Value> {
        serde_json::from_str(&self.body).ok()
    }
}

/// One GraphQL request.
#[derive(Clone, Debug)]
pub struct GraphQlRequest {
    pub query: String,
    pub operation_name: String,
    pub variables: Value,
    pub max_bytes: Option<usize>,
    pub timeout: Option<Duration>,
}

/// One entry of `errors`.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub kind: Option<String>,
    pub path: Option<Vec<Value>>,
    pub message: String,
}

impl Problem {
    fn described(&self) -> String {
        match &self.path {
            Some(path) if !path.is_empty() => {
                let path: Vec<String> = path
                    .iter()
                    .map(|s| s.as_str().map_or_else(|| s.to_string(), str::to_owned))
                    .collect();
                format!("{} (at {})", self.message, path.join("."))
            }
            _ => self.message.clone(),
        }
    }

    /// Missing for every credential, or a resource the caller asked for by id.
    fn is_not_found_only(&self) -> bool {
        if self.kind.as_deref() != Some("NOT_FOUND") {
            return false;
        }
        match &self.path {
            None => true,
            Some(path) => {
                path.iter().skip(1).all(Value::is_number)
                    || (path.len() == 2
                        && path[0] == "repository"
                        && ["issue", "pullRequest", "issueOrPullRequest"]
                            .iter()
                            .any(|name| path[1] == *name))
            }
        }
    }
}

/// A 200 answer: data, and what GitHub could not give.
#[derive(Debug)]
pub struct GraphQlAnswer {
    pub data: Value,
    pub problems: Vec<Problem>,
    /// The answer's `date`, in milliseconds.
    pub date: Option<i64>,
    status: u16,
    host: String,
    operation: String,
    credential: Option<Source>,
    account: Option<String>,
}

impl GraphQlAnswer {
    /// The error the answer's `errors` amount to.
    pub fn error(&self) -> Option<GitHubError> {
        if self.problems.is_empty() {
            return None;
        }
        let errors: Vec<String> = self.problems.iter().map(Problem::described).collect();
        let host = self.host.clone();
        let operation = self.operation.clone();
        Some(if self.problems.iter().all(Problem::is_not_found_only) {
            let repository_visible = self.problems.iter().all(|p| {
                p.path
                    .as_ref()
                    .is_some_and(|path| path.len() > 1 && path[0] == "repository")
            });
            GitHubError::NotFound {
                host,
                operation,
                errors,
                credential: self.credential,
                account: self.account.clone(),
                repository_visible,
            }
        } else {
            GitHubError::Response {
                host,
                operation,
                status: self.status,
                errors,
                types: self.problems.iter().map(|p| p.kind.clone()).collect(),
            }
        })
    }

    /// The data of an answer without errors.
    pub fn strict(self) -> Result<Value, GitHubError> {
        match self.error() {
            Some(error) => Err(error),
            None => Ok(self.data),
        }
    }
}

struct Inner {
    credentials: Credentials,
    clock: Arc<dyn Clock>,
    endpoints: EndpointsFor,
    limits: Limits,
    slots: Semaphore,
    http: transport::Transport,
    /// `gh`'s `http_unix_socket`, asked once (`GitHubHttpClient.ts`).
    socket: OnceCell<Option<PathBuf>>,
    /// The last `etag` and answer of each polled REST read.
    validators: Mutex<IndexMap<String, Validator>>,
    /// Until when a change stream is not asked for again: an account's on a
    /// host, or one pull request's.
    paused_feeds: Mutex<HashMap<String, i64>>,
    app: OnceLock<app::App>,
    batches: batch::Batches,
}

struct Validator {
    etag: String,
    answer: Value,
    at: i64,
}

/// How long an `etag` is asked with, and how many are kept.
const VALIDATOR_MS: i64 = 60 * 60_000;
const VALIDATORS: usize = 512;

/// Clones share the credentials, the slots and the pauses.
#[derive(Clone)]
pub struct GitHub(Arc<Inner>);

tokio::task_local! {
    /// The credential an operation is kept to for its whole length, and the
    /// host it is for (`PinnedGitHubCredential`).
    static KEPT: (String, Credential);
}

/// Runs `work` with `credential` the only one GitHub at `host` is asked under,
/// so that what was checked as one account is not sent as another.
pub(crate) async fn keeping<F: Future>(host: &str, credential: Credential, work: F) -> F::Output {
    KEPT.scope((normalize_host(host), credential), work).await
}

/// `work` kept to the caller's credential, for a task that outlives the call.
pub(crate) fn carrying<F>(work: F) -> impl Future<Output = F::Output> + Send
where
    F: Future + Send + 'static,
    F::Output: Send,
{
    let kept = KEPT.try_with(Clone::clone).ok();
    async move {
        match kept {
            Some(kept) => KEPT.scope(kept, work).await,
            None => work.await,
        }
    }
}

/// Whether the work this is called in is kept to a credential.
pub(crate) fn is_kept() -> bool {
    KEPT.try_with(|_| ()).is_ok()
}

/// `work` in a task of its own, which goes on when the caller's future is
/// dropped. It is kept to the caller's credential as the caller was.
pub(crate) fn detached<F>(work: F) -> tokio::task::JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    match KEPT.try_with(Clone::clone) {
        Ok(kept) => tokio::spawn(KEPT.scope(kept, work)),
        Err(_) => tokio::spawn(work),
    }
}

struct Sent {
    response: RestResponse,
    credential: Credential,
    /// The pause's lease.
    lease: u64,
}

/// Whether all that is missing is in a repository that was read: then it is
/// missing for every credential, and asking again would blame whichever one
/// cannot read the repository (`missingInRepository`).
fn missing_in_repository(errors: &[Value]) -> bool {
    let is_alias = |name: &str| {
        name == "repository"
            || (name.strip_prefix('_'))
                .and_then(|rest| rest.strip_suffix("_repository"))
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    !errors.is_empty()
        && errors.iter().all(|error| {
            let path = error["path"].as_array();
            error["type"] == "NOT_FOUND"
                && path
                    .is_some_and(|path| path.len() == 2 && path[0].as_str().is_some_and(is_alias))
        })
}

/// Whether an answer says the app's sign-in does not reach what was asked.
fn refused_to_app(response: &RestResponse) -> bool {
    let says_so = |message: &str| {
        message
            .to_ascii_lowercase()
            .contains("not accessible by integration")
    };
    match response.status {
        404 => true,
        403 => rest_messages(&response.body).iter().any(|m| says_so(m)),
        // GraphQL answers 200 and leaves out what this token may not see.
        200 => response.json().is_some_and(|body| {
            body["errors"].as_array().is_some_and(|errors| {
                !missing_in_repository(errors)
                    && errors.iter().any(|error| {
                        matches!(error["type"].as_str(), Some("NOT_FOUND" | "FORBIDDEN"))
                            || error["message"].as_str().is_some_and(says_so)
                    })
            })
        }),
        _ => false,
    }
}

fn header_text(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

/// The messages of a REST error body.
fn rest_messages(body: &str) -> Vec<String> {
    let Ok(Value::Object(body)) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    let message = match body.get("message") {
        None => None,
        Some(Value::String(message)) => Some(message.clone()),
        Some(_) => return Vec::new(),
    };
    let errors = match body.get("errors") {
        None => &Vec::new(),
        Some(Value::Array(errors)) => errors,
        Some(_) => return Vec::new(),
    };
    let mut messages: Vec<String> = message.into_iter().collect();
    for error in errors {
        let text = |key: &str| error.get(key).and_then(Value::as_str);
        if let Some(error) = error.as_str() {
            messages.push(error.to_owned());
        } else if !error.is_object() {
            return Vec::new();
        } else if let Some(message) = text("message") {
            messages.push(message.to_owned());
        } else if let (Some(field), Some(code)) = (text("field"), text("code")) {
            messages.push(format!("{field} {code}"));
        }
    }
    messages
}

impl GitHub {
    pub fn new(config: GitHubConfig) -> Self {
        Self(Arc::new(Inner {
            credentials: Credentials::new(config.gh, Arc::clone(&config.clock), config.settings),
            clock: config.clock,
            endpoints: config.endpoints,
            limits: Limits::default(),
            slots: Semaphore::new(CONCURRENCY),
            http: transport::Transport::default(),
            socket: OnceCell::new(),
            validators: Mutex::default(),
            paused_feeds: Mutex::default(),
            app: OnceLock::new(),
            batches: batch::Batches::default(),
        }))
    }

    /// Lets the server's GitHub App sign in. Only the first is kept.
    #[must_use]
    pub fn with_app(self, config: AppConfig) -> Self {
        let _ = self.0.app.set(app::App::new(config));
        self
    }

    pub fn clock(&self) -> &Arc<dyn Clock> {
        &self.0.clock
    }

    /// The credential requests about `repository` carry: a token saved in
    /// Settings, else a login a rule of Settings picked, else the app's
    /// sign-in, else the user's own (`GitHubRequestPolicy.choose`).
    pub async fn credential(
        &self,
        host: &str,
        repository: Option<&str>,
    ) -> Result<Credential, GitHubError> {
        if let Ok((kept_for, kept)) = KEPT.try_with(Clone::clone) {
            let host = normalize_host(host);
            if kept_for != host {
                let operation = "credential".to_owned();
                return Err(GitHubError::Authentication { host, operation });
            }
            return Ok(kept);
        }
        let credentials = &self.0.credentials;
        if self.app_for(host).is_some()
            && credentials.saved(host).await?.is_none()
            && !credentials.ruled(host, repository).await
        {
            match self.app_token(host).await {
                Ok(Some(token)) => {
                    let host = normalize_host(host);
                    return Ok(Credential::new(&host, token, Source::App, None));
                }
                Ok(None) => {}
                // A sign-in that cannot refresh just now steps aside for the
                // user's own credential.
                Err(failure) => {
                    let own = self.own_credential(host, repository).await;
                    return own.map_err(|_| failure.into());
                }
            }
        }
        self.own_credential(host, repository).await
    }

    /// [`crate::AgentLogins`]'s token: never the app's sign-in.
    pub(crate) async fn token_for_agent(
        &self,
        host: &str,
        repository: &str,
    ) -> Option<talia_provider::Secret> {
        self.0.credentials.for_agent(host, repository).await
    }

    /// A variable of the server's environment, as `gh` is run with it.
    pub(crate) fn variable(&self, name: &str) -> Option<String> {
        self.0.credentials.env(name)
    }

    /// The same without the app's sign-in.
    pub async fn own_credential(
        &self,
        host: &str,
        repository: Option<&str>,
    ) -> Result<Credential, GitHubError> {
        Ok(self.0.credentials.get(host, repository).await?.0)
    }

    /// Sends, and once more under the user's own credential when GitHub told
    /// the app's sign-in that it may not (`refusedToApp`).
    async fn answered(
        &self,
        context: &Context<'_>,
        resource: &str,
        request: &RestRequest,
        url: String,
    ) -> Result<Sent, GitHubError> {
        let sent = self.send(context, resource, request, url.clone()).await?;
        // A credential that work is kept to is never handed on to another.
        if context.pinned.is_some()
            || is_kept()
            || sent.credential.source != Source::App
            || !refused_to_app(&sent.response)
        {
            return Ok(sent);
        }
        let Ok(own) = self.own_credential(context.host, context.repository).await else {
            return Ok(sent);
        };
        let again = Context {
            pinned: Some(&own),
            ..*context
        };
        self.send(&again, resource, request, url).await
    }

    /// The fingerprint of that credential; empty when there is none, which the
    /// read then reports.
    pub async fn credential_scope(&self, host: &str, repository: &str) -> String {
        self.credential(host, Some(repository))
            .await
            .map(|c| c.fingerprint)
            .unwrap_or_default()
    }

    async fn send(
        &self,
        context: &Context<'_>,
        resource: &str,
        request: &RestRequest,
        url: String,
    ) -> Result<Sent, GitHubError> {
        let inner = &self.0;
        let host = normalize_host(context.host);
        let credential = match context.pinned {
            Some(pinned) => pinned.clone(),
            None => self.credential(&host, context.repository).await?,
        };
        let _slot = inner.slots.acquire().await;
        let scope = credential.fingerprint.as_str();
        let now = inner.clock.now_millis();
        inner
            .limits
            .admit(&host, resource, scope, context.interactive, now)?;
        let lease = inner.limits.check(&host, scope, context.interactive, now)?;

        let failed = |cause: String| GitHubError::Request {
            host: host.clone(),
            operation: context.operation.to_owned(),
            cause,
        };
        let mut headers = HeaderMap::new();
        let mut put = |name: &'static str, value: &str| -> Result<(), GitHubError> {
            let value = HeaderValue::from_str(value).map_err(|error| failed(error.to_string()))?;
            headers.insert(HeaderName::from_static(name), value);
            Ok(())
        };
        put("user-agent", "talia")?;
        put("x-github-api-version", "2022-11-28")?;
        put("authorization", &format!("Bearer {}", credential.token()))?;
        put(
            "accept",
            request.accept.unwrap_or("application/vnd.github+json"),
        )?;
        if let Some(etag) = &request.if_none_match {
            put("if-none-match", etag)?;
        }
        if request.body.is_some() {
            put("content-type", "application/json")?;
        } else if request.method == Method::PUT {
            // GitHub refuses a `PUT` that does not say how long it is.
            put("content-length", "0")?;
        }
        let body = request
            .body
            .as_ref()
            .map(|body| body.to_string().into_bytes());
        let max = request.max_bytes.unwrap_or(DEFAULT_MAX_BYTES);
        // One deadline covers the headers and the body: a host that stalls
        // must not hold a shared slot.
        // `gh`'s socket stands for the TLS connection to a host. A plain
        // address is only ever a test's own server, gone to as it is.
        let socket = match url.starts_with("https:") {
            true => {
                let asked = || inner.credentials.unix_socket();
                inner.socket.get_or_init(asked).await.as_deref()
            }
            false => None,
        };
        let exchange = inner
            .http
            .send(request.method.clone(), &url, headers, body, max, socket);
        let limit = request.timeout.unwrap_or(DEFAULT_TIMEOUT);
        let answer = talia_prims::timeout(inner.clock.as_ref(), limit, exchange)
            .await
            .ok_or_else(|| failed("TimeoutError".to_owned()))?
            .map_err(failed)?;
        let (body, invalid_utf8) = match String::from_utf8(answer.body) {
            Ok(body) => (body, false),
            Err(error) => (String::from_utf8_lossy(error.as_bytes()).into_owned(), true),
        };
        let response = RestResponse {
            status: answer.status,
            headers: answer.headers,
            body,
            truncated: answer.truncated,
            invalid_utf8,
        };
        Ok(Sent {
            response,
            credential,
            lease,
        })
    }

    /// Records what an answer says of the quota, and turns a refusal into its
    /// error. `limit` is the kind of rate limit the answer is, if one.
    fn settle(
        &self,
        context: &Context<'_>,
        resource: &str,
        sent: &Sent,
        limit: Option<LimitKind>,
    ) -> Result<(), GitHubError> {
        let inner = &self.0;
        let host = normalize_host(context.host);
        let operation = context.operation.to_owned();
        let scope = sent.credential.fingerprint.as_str();
        let now = inner.clock.now_millis();
        let header = |name: &str| sent.response.header(name);
        let exhausted = inner.limits.observe(&host, scope, &header, now);
        if let Some(kind) = limit {
            let retry_at =
                retry_at_from_header(header("retry-after").as_deref(), now).or_else(|| {
                    let reset = header("x-ratelimit-reset")?.trim().parse::<f64>().ok()?;
                    let reset = (reset * 1000.0) as i64;
                    (reset > now).then_some(reset)
                });
            // Only a confirmed primary limit is enforced by the quota.
            let primary = kind == LimitKind::Primary && exhausted.as_deref() == Some(resource);
            if !primary {
                inner
                    .limits
                    .record_rate_limit(&host, scope, sent.lease, retry_at, now);
            }
            return Err(GitHubError::RateLimit {
                host,
                operation,
                retry_at,
                resource: primary.then(|| resource.to_owned()),
            });
        }
        match sent.response.status {
            401 => {
                // The source may hold a newer token than the one refused.
                self.refuse_app_token(&host, sent.credential.token());
                inner.credentials.invalidate(&host);
                Err(GitHubError::Authentication { host, operation })
            }
            404 => Err(GitHubError::NotFound {
                host,
                operation,
                errors: Vec::new(),
                credential: Some(sent.credential.source),
                account: sent.credential.account.clone(),
                repository_visible: false,
            }),
            status if (200..300).contains(&status) || status == 304 => {
                inner.limits.record_success(&host, scope, sent.lease, now);
                Ok(())
            }
            status => Err(GitHubError::Response {
                host,
                operation,
                status,
                errors: rest_messages(&sent.response.body),
                types: Vec::new(),
            }),
        }
    }

    pub async fn rest(
        &self,
        context: &Context<'_>,
        request: RestRequest,
    ) -> Result<RestResponse, GitHubError> {
        let base = (self.0.endpoints)(context.host).rest;
        let url = format!("{base}/{}", request.path.trim_start_matches('/'));
        // REST spends `core`; search would need another resource.
        let sent = self.answered(context, "core", &request, url).await?;
        let response = &sent.response;
        let header = |name: &str| response.header(name);
        let limit = rate_limit_kind(response.status, &header, None, Some(&response.body));
        // A 304 counts only for a request that asked for it.
        if response.status == 304 && request.if_none_match.is_none() && limit.is_none() {
            let _ = self.settle(context, "core", &sent, None);
            return Err(GitHubError::Response {
                host: normalize_host(context.host),
                operation: context.operation.to_owned(),
                status: 304,
                errors: Vec::new(),
                types: Vec::new(),
            });
        }
        self.settle(context, "core", &sent, limit)?;
        Ok(sent.response)
    }

    /// A REST read that is asked again and again: with the `etag` of the last
    /// answer, so that an unchanged one costs nothing against the limit
    /// (`revalidatedRestRead`). `None` is an answer that is no JSON.
    pub async fn revalidated(
        &self,
        context: &Context<'_>,
        path: &str,
    ) -> Result<Option<Value>, GitHubError> {
        let host = normalize_host(context.host);
        // The request carries the credential whose answer the `etag` is.
        let credential = self.credential(&host, context.repository).await?;
        let key = format!(
            "{}\0{host}\0{}\0{path}",
            credential.fingerprint, context.operation
        );
        let now = self.0.clock.now_millis();
        let previous = self
            .validators()
            .get(&key)
            .filter(|held| now - held.at < VALIDATOR_MS)
            .map(|held| (held.etag.clone(), held.answer.clone()));
        let mut request = RestRequest::get(path);
        request.if_none_match = previous.as_ref().map(|(etag, _)| etag.clone());
        let pinned = Context {
            pinned: Some(&credential),
            ..*context
        };
        let response = self.rest(&pinned, request).await?;
        let (etag, answer) = match previous {
            Some(previous) if response.status == 304 => previous,
            _ => {
                let Some(answer) = response.json().filter(|_| !response.truncated) else {
                    return Ok(None);
                };
                let etag = response.header("etag").unwrap_or_default();
                (etag.trim().to_owned(), answer)
            }
        };
        let mut validators = self.validators();
        validators.shift_remove(&key);
        if !etag.is_empty() {
            if validators.len() >= VALIDATORS {
                validators.shift_remove_index(0);
            }
            let held = Validator {
                etag,
                answer: answer.clone(),
                at: now,
            };
            validators.insert(key, held);
        }
        Ok(Some(answer))
    }

    fn validators(&self) -> MutexGuard<'_, IndexMap<String, Validator>> {
        let held = self.0.validators.lock();
        held.unwrap_or_else(PoisonError::into_inner)
    }

    pub async fn graphql(
        &self,
        context: &Context<'_>,
        query: GraphQlRequest,
    ) -> Result<GraphQlAnswer, GitHubError> {
        let url = (self.0.endpoints)(context.host).graphql;
        let request = RestRequest {
            body: Some(json!({
                "query": query.query,
                "operationName": query.operation_name,
                "variables": query.variables,
            })),
            accept: Some("application/json"),
            max_bytes: query.max_bytes,
            timeout: query.timeout,
            ..RestRequest::new(Method::POST, "")
        };
        let sent = self.answered(context, "graphql", &request, url).await?;
        let response = &sent.response;
        let header = |name: &str| response.header(name);
        let success = (200..300).contains(&response.status);
        let parsed = success.then(|| response.json()).flatten();
        let problems: Vec<Problem> = parsed
            .as_ref()
            .and_then(|body| body["errors"].as_array())
            .into_iter()
            .flatten()
            .map(|error| Problem {
                kind: error["type"].as_str().map(str::to_owned),
                path: error["path"].as_array().cloned(),
                message: error["message"].as_str().unwrap_or_default().to_owned(),
            })
            .collect();
        let seen: Vec<GraphQlProblem<'_>> = problems
            .iter()
            .map(|p| GraphQlProblem {
                kind: p.kind.as_deref(),
                message: Some(&p.message),
            })
            .collect();
        let limit = if success {
            let seen = (!seen.is_empty()).then_some(seen.as_slice());
            rate_limit_kind(response.status, &header, seen, None)
        } else {
            rate_limit_kind(response.status, &header, None, Some(&response.body))
        };
        self.settle(context, "graphql", &sent, limit)?;
        let host = normalize_host(context.host);
        let operation = context.operation.to_owned();
        let status = response.status;
        let Some(mut body) = parsed.filter(|_| !response.truncated) else {
            return Err(GitHubError::Response {
                host,
                operation,
                status,
                errors: Vec::new(),
                types: Vec::new(),
            });
        };
        let date = response
            .header("date")
            .and_then(|date| talia_prims::DateTimeUtc::parse(&date))
            .map(talia_prims::DateTimeUtc::millis);
        Ok(GraphQlAnswer {
            data: body["data"].take(),
            problems,
            date,
            status,
            host,
            operation,
            credential: Some(sent.credential.source),
            account: sent.credential.account.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_missing_in_a_repository_that_was_read_is_not_asked_for_again() {
        let not_found = |path: Value| serde_json::json!({ "type": "NOT_FOUND", "path": path });
        for path in [["repository", "pullRequest"], ["_12_repository", "issue"]] {
            let errors = [not_found(serde_json::json!(path))];
            assert!(missing_in_repository(&errors), "{errors:?}");
        }
        let all = [
            not_found(serde_json::json!(["repository"])),
            not_found(serde_json::json!(["_x_repository", "issue"])),
        ];
        for error in all {
            assert!(!missing_in_repository(&[error]));
        }
        assert!(!missing_in_repository(&[]));
    }
}
