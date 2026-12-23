//! Bitbucket's REST API as the pull request pages and the branch lookup read and
//! write it (`BitbucketApi`). The token goes to the API's address and nowhere
//! else: a redirect or a next page that names another origin is refused, not
//! followed. A write is one request: no redirect of its is followed, and
//! nothing sends it again. Only a pipeline's log is followed to the server that
//! stores it, without the token. After a 429, reads that nobody waits for are
//! not asked until Bitbucket said to try again (`SourceControlRateLimit`).

use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use hyper::header::{
    ACCEPT, AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, HeaderMap, HeaderValue, LOCATION,
    RETRY_AFTER,
};
use serde_json::Value;
use talia_prims::Clock;
use tokio::sync::Semaphore;
use url::Url;

use crate::github::{
    Answer, GitHubError, HostSettings, Limits, Method, Transport, retry_at_from_header, retry_hint,
};
use crate::hosted::bitbucket::{DEFAULT_API, credential};

/// Upstream's largest answer; a longer diff is cut there.
pub(crate) const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_REDIRECTS: usize = 3;
const CONCURRENCY: usize = 4;
const TIMEOUT: Duration = Duration::from_secs(30);
/// What a pause is kept under, whichever API is configured.
const LIMITED_HOST: &str = "bitbucket.org";

tokio::task_local! {
    static WAITED_FOR: bool;
}

/// Runs `work` as something a person waits for, whose reads go out during a
/// pause (`SourceControlRateLimit.Interactive`).
pub(crate) async fn waited_for<T>(work: impl Future<Output = T>) -> T {
    WAITED_FOR.scope(true, work).await
}

/// As background work, even where somebody waits for what it is part of.
pub(crate) async fn unwaited<T>(work: impl Future<Output = T>) -> T {
    WAITED_FOR.scope(false, work).await
}

/// Whether a person waits for the work under way.
pub(crate) fn is_waited_for() -> bool {
    WAITED_FOR.try_with(|waited| *waited).unwrap_or_default()
}

/// What one request's answer is noted under.
struct Turn {
    scope: &'static str,
    lease: u64,
}

/// Why a request failed. None of these holds anything the credential was in.
#[derive(Debug, Clone, thiserror::Error)]
pub(crate) enum BitbucketError {
    /// 401 or 403, or a 429 for a request with no token.
    #[error("{}", refused(*.status, *.credentialed))]
    Refused { status: u16, credentialed: bool },
    #[error("{}", answered(*.0))]
    Status(u16),
    /// A 429 that named when to ask again.
    #[error("{}", answered(429))]
    Limited(i64),
    /// Not asked, after a 429.
    #[error("bitbucket requests to bitbucket.org are paused due to a rate limit. {}", retry_hint(*.0))]
    Paused(i64),
    #[error("The response pointed at {0}, outside the configured Bitbucket.")]
    Elsewhere(String),
    #[error("Failed to send the Bitbucket request.")]
    Unsent,
    #[error("Bitbucket returned an unreadable {0} response.")]
    Unreadable(&'static str),
    /// An answer that `BitbucketApi` itself cannot read.
    #[error("Bitbucket returned invalid JSON for the requested resource.")]
    Invalid,
    #[error(
        "Could not read the credential from the secret provider \"{0}\". Unlock or fix it in Settings, then try again."
    )]
    Secret(String),
    #[error("A Bitbucket repository is addressed as workspace/repository.")]
    Repository,
    #[error("The named commit was not a commit sha.")]
    Commit,
    #[error("Bitbucket returned no account name for the configured credentials.")]
    NoAccount,
    #[error("No Bitbucket repository remote was detected for {0}.")]
    NoRemote(String),
}

fn refused(status: u16, credentialed: bool) -> &'static str {
    if !credentialed {
        return "Bitbucket isn't connected. Add your Bitbucket token in Settings → Source control & issues.";
    }
    if status == 403 {
        return "Your Bitbucket token can't access this repository or action.";
    }
    "Bitbucket rejected the configured credentials. Check Settings → Source control & issues (an access token there takes precedence over an API token); API tokens require \"Create API token with scopes\" for Bitbucket, not classic Atlassian API tokens."
}

fn answered(status: u16) -> String {
    if status == 429 {
        "Bitbucket's rate limit was reached. Try again later.".to_owned()
    } else {
        format!("Bitbucket returned HTTP {status}.")
    }
}

impl BitbucketError {
    /// Upstream's name for the failure.
    pub(crate) fn tag(&self) -> &'static str {
        match self {
            Self::Refused { .. } => "BitbucketAuthenticationError",
            Self::Status(_) | Self::Limited(_) => "BitbucketResponseError",
            Self::Paused(_) => "SourceControlRateLimitPausedError",
            Self::Elsewhere(_) => "BitbucketUntrustedUrlError",
            Self::Unsent => "BitbucketRequestError",
            Self::Unreadable(_) | Self::Invalid | Self::Commit | Self::NoAccount => {
                "BitbucketResponseDecodeError"
            }
            Self::Secret(_) => "SettingsSecretUnresolvedError",
            Self::Repository => "BitbucketRepositoryLocatorError",
            Self::NoRemote(_) => "BitbucketRepositoryRemoteNotFoundError",
        }
    }

    /// The provider's word for it (`bitbucketProviderFailure`).
    pub(crate) fn reason(&self) -> &'static str {
        match self {
            Self::Refused {
                status: 403,
                credentialed: true,
            } => "forbidden",
            Self::Refused { .. } | Self::Secret(_) => "unauthenticated",
            Self::Status(429) | Self::Limited(_) | Self::Paused(_) => "rate-limited",
            Self::Status(404) => "not-found",
            _ => "failed",
        }
    }

    /// Whether a part of a page is shown without what failed: not where asking
    /// is what is refused (`recoverRead`).
    pub(crate) fn recoverable(&self) -> bool {
        !matches!(
            self,
            Self::Refused { status: 429, .. }
                | Self::Status(429)
                | Self::Limited(_)
                | Self::Paused(_)
                | Self::Secret(_)
        )
    }
}

/// The body of a 2xx answer.
pub(crate) struct Body {
    pub bytes: Vec<u8>,
    pub truncated: bool,
}

pub(crate) struct Bitbucket {
    env: HashMap<String, String>,
    settings: Arc<dyn HostSettings>,
    clock: Arc<dyn Clock>,
    http: Transport,
    requests: Semaphore,
    limits: Limits,
}

impl Bitbucket {
    pub(crate) fn new(
        env: HashMap<String, String>,
        settings: Arc<dyn HostSettings>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            env,
            settings,
            clock,
            http: Transport::default(),
            requests: Semaphore::new(CONCURRENCY),
            limits: Limits::default(),
        }
    }

    fn base(&self) -> Option<&str> {
        let base = self.env.get("T3CODE_BITBUCKET_API_BASE_URL");
        base.map(String::as_str).filter(|base| !base.is_empty())
    }

    /// Whether the configured API has the repositories of `host`
    /// (`BitbucketServesHost`): another API's hosts are its own business.
    pub(crate) fn serves(&self, host: &str) -> bool {
        self.base().is_some() || host == "bitbucket.org" || host.ends_with(".bitbucket.org")
    }

    /// The address asked for `path`, which is under the API or a full URL that
    /// the API gave.
    fn address(&self, path: &str) -> Result<Url, BitbucketError> {
        let base = self.base().unwrap_or(DEFAULT_API);
        let api = Url::parse(base).map_err(|_| BitbucketError::Unsent)?;
        if path.starts_with("https://") || path.starts_with("http://") {
            let url = Url::parse(path).map_err(|_| elsewhere(None))?;
            if url.origin() != api.origin() {
                return Err(elsewhere(Some(&url)));
            }
            return Ok(url);
        }
        let joined = format!("{}{path}", base.trim_end_matches('/'));
        Url::parse(&joined).map_err(|_| BitbucketError::Unsent)
    }

    /// The headers of one request, and whether it carries the credential.
    async fn headers(&self) -> Result<(HeaderMap, bool), BitbucketError> {
        let (settings, _) = self.settings.bitbucket();
        let secrets = self.settings.secrets();
        let credential = credential(&settings, &self.env, secrets.as_deref()).await;
        let credential = credential.map_err(|unread| BitbucketError::Secret(unread.0))?;
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
        let authorization = credential.as_ref().and_then(|held| held.header());
        let credentialed = authorization.is_some();
        if let Some(value) = authorization {
            headers.insert(AUTHORIZATION, value);
        }
        Ok((headers, credentialed))
    }

    /// The turn of one request: refused while Bitbucket asked to be left
    /// alone, unless it is a change or somebody waits for it. The token and
    /// asking without one are paused apart.
    fn turn(&self, changes: bool, credentialed: bool) -> Result<Turn, BitbucketError> {
        let scope = if credentialed { "" } else { "anonymous" };
        let waited = changes || is_waited_for();
        let now = self.clock.now_millis();
        match self.limits.check(LIMITED_HOST, scope, waited, now) {
            Ok(lease) => Ok(Turn { scope, lease }),
            Err(GitHubError::Paused { retry_at, .. }) if credentialed => {
                Err(BitbucketError::Paused(retry_at))
            }
            Err(_) => Err(BitbucketError::Refused {
                status: 429,
                credentialed,
            }),
        }
    }

    /// Notes what an answer says about the limit; a 429 that says when to
    /// ask again is the failure that says so.
    fn settle(&self, turn: &Turn, answer: &Answer) -> Result<(), BitbucketError> {
        let now = self.clock.now_millis();
        let Turn { scope, lease } = *turn;
        match answer.status {
            429 => {
                let after = answer.headers.get(RETRY_AFTER);
                let after = after.and_then(|value| value.to_str().ok());
                let retry_at = retry_at_from_header(after, now);
                self.limits
                    .record_rate_limit(LIMITED_HOST, scope, lease, retry_at, now);
                // Without a token it is the token that is asked for.
                if let Some(retry_at) = retry_at.filter(|_| scope.is_empty()) {
                    return Err(BitbucketError::Limited(retry_at));
                }
            }
            200..300 => self.limits.record_success(LIMITED_HOST, scope, lease, now),
            _ => {}
        }
        Ok(())
    }

    /// One request to `url`, no redirect followed.
    async fn exchange(
        &self,
        method: Method,
        url: &Url,
        headers: HeaderMap,
        body: Option<Vec<u8>>,
        max_bytes: usize,
    ) -> Result<Answer, BitbucketError> {
        let asked =
            self.http
                .send_following(0, method, url.as_str(), headers, body, max_bytes, None);
        talia_prims::timeout(self.clock.as_ref(), TIMEOUT, asked)
            .await
            .and_then(Result::ok)
            .ok_or(BitbucketError::Unsent)
    }

    /// A GET of `path`, its redirects followed while they stay at the API.
    pub(crate) async fn get(&self, path: &str) -> Result<Body, BitbucketError> {
        let (headers, credentialed) = self.headers().await?;
        let mut url = self.address(path)?;
        let _permit = self.requests.acquire().await.ok();
        let turn = self.turn(false, credentialed)?;
        for hop in 0.. {
            let answer = self
                .exchange(Method::GET, &url, headers.clone(), None, MAX_BYTES)
                .await?;
            if (300..400).contains(&answer.status)
                && hop < MAX_REDIRECTS
                && let Some(next) = self.redirected(&url, &answer)?
            {
                url = next;
                continue;
            }
            self.settle(&turn, &answer)?;
            return read(answer, credentialed);
        }
        Err(BitbucketError::Unsent)
    }

    /// Where an answer points, if the API's own origin.
    fn redirected(&self, url: &Url, answer: &Answer) -> Result<Option<Url>, BitbucketError> {
        let Some(location) = answer.headers.get(LOCATION) else {
            return Ok(None);
        };
        let location = location.to_str().map_err(|_| elsewhere(None))?;
        let next = url.join(location).map_err(|_| elsewhere(None))?;
        self.address(next.as_str()).map(Some)
    }

    /// A change at `path`, sent once. A redirect is not followed, not one of
    /// the API's own either: it would send the change a second time.
    pub(crate) async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Body, BitbucketError> {
        let (mut headers, credentialed) = self.headers().await?;
        let url = self.address(path)?;
        let body = match body {
            Some(value) => {
                headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
                Some(talia_json::stringify(value).into_bytes())
            }
            None => {
                headers.insert(CONTENT_LENGTH, HeaderValue::from_static("0"));
                None
            }
        };
        let _permit = self.requests.acquire().await.ok();
        let turn = self.turn(true, credentialed)?;
        let answer = self
            .exchange(method, &url, headers, body, MAX_BYTES)
            .await?;
        self.settle(&turn, &answer)?;
        if (300..400).contains(&answer.status) {
            // One that names another server is said to.
            self.redirected(&url, &answer)?;
        }
        read(answer, credentialed)
    }

    /// The log at `path`, cut at `max_bytes`. Bitbucket sends a finished one's
    /// reader on to where it is stored: the token stays behind as soon as that
    /// is another origin, and an `https` API is never left for plain HTTP.
    pub(crate) async fn log(&self, path: &str, max_bytes: usize) -> Result<Body, BitbucketError> {
        let (mut headers, credentialed) = self.headers().await?;
        let mut url = self.address(path)?;
        let api = url.clone();
        let _permit = self.requests.acquire().await.ok();
        let turn = self.turn(false, credentialed)?;
        for hop in 0.. {
            let answer = self
                .exchange(Method::GET, &url, headers.clone(), None, max_bytes)
                .await?;
            if (300..400).contains(&answer.status)
                && hop < MAX_REDIRECTS
                && let Some(location) = answer.headers.get(LOCATION)
            {
                let location = location.to_str().map_err(|_| elsewhere(None))?;
                url = url.join(location).map_err(|_| elsewhere(None))?;
                if url.scheme() != "https" && url.scheme() != api.scheme() {
                    return Err(elsewhere(Some(&url)));
                }
                if url.origin() != api.origin() {
                    headers.remove(AUTHORIZATION);
                }
                continue;
            }
            self.settle(&turn, &answer)?;
            // Asked without a credential, Bitbucket says 404 as if the log
            // were gone.
            if answer.status == 404 && !credentialed {
                return Err(BitbucketError::Refused {
                    status: 401,
                    credentialed,
                });
            }
            return read(answer, credentialed);
        }
        Err(BitbucketError::Unsent)
    }

    /// The JSON that `operation` reads from `path`.
    pub(crate) async fn json(
        &self,
        path: &str,
        operation: &'static str,
    ) -> Result<Value, BitbucketError> {
        let body = self.get(path).await?;
        serde_json::from_slice(&body.bytes).map_err(|_| BitbucketError::Unreadable(operation))
    }

    /// One page of a list, and the address of the one after it.
    pub(crate) async fn page(
        &self,
        path: &str,
        operation: &'static str,
    ) -> Result<(Vec<Value>, Option<String>), BitbucketError> {
        let mut page = self.json(path, operation).await?;
        let Value::Array(values) = page["values"].take() else {
            return Err(BitbucketError::Unreadable(operation));
        };
        let next = page["next"].as_str().map(talia_prims::js::trim);
        let next = next.filter(|next| !next.is_empty()).map(str::to_owned);
        Ok((values, next))
    }
}

/// What an answer that was not followed on means.
fn read(answer: Answer, credentialed: bool) -> Result<Body, BitbucketError> {
    // A 204 among them, which upstream takes for a body it could not read.
    let status = answer.status;
    match status {
        200..300 => Ok(Body {
            bytes: answer.body,
            truncated: answer.truncated,
        }),
        401 | 403 => Err(BitbucketError::Refused {
            status,
            credentialed,
        }),
        429 if !credentialed => Err(BitbucketError::Refused {
            status,
            credentialed,
        }),
        _ => Err(BitbucketError::Status(status)),
    }
}

fn elsewhere(url: Option<&Url>) -> BitbucketError {
    let origin = url.map(|url| url.origin().ascii_serialization());
    BitbucketError::Elsewhere(origin.unwrap_or_else(|| "an unreadable url".to_owned()))
}
