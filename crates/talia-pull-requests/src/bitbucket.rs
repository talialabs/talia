//! Bitbucket's REST API as the pull request pages and the branch lookup read it
//! (`BitbucketApi`). It is only read from. The token goes to the API's address
//! and nowhere else: a redirect or a next page that names another origin is
//! refused, not followed.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use hyper::header::{ACCEPT, AUTHORIZATION, HeaderMap, HeaderValue, LOCATION};
use serde_json::Value;
use talia_prims::Clock;
use tokio::sync::Semaphore;
use url::Url;

use crate::github::{HostSettings, Method, Transport};
use crate::hosted::bitbucket::{DEFAULT_API, credential};

/// Upstream's largest answer; a longer diff is cut there.
pub(crate) const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_REDIRECTS: usize = 3;
const CONCURRENCY: usize = 4;
const TIMEOUT: Duration = Duration::from_secs(30);

/// Why a read failed. None of these holds anything the credential was in.
#[derive(Debug, Clone, thiserror::Error)]
pub(crate) enum BitbucketError {
    /// 401 or 403, or a 429 for a request with no token.
    #[error("{}", refused(*.status, *.credentialed))]
    Refused { status: u16, credentialed: bool },
    #[error("{}", answered(*.0))]
    Status(u16),
    #[error("The response pointed at {0}, outside the configured Bitbucket.")]
    Elsewhere(String),
    #[error("Failed to send the Bitbucket request.")]
    Unsent,
    #[error("Bitbucket returned an unreadable {0} response.")]
    Unreadable(&'static str),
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
            Self::Status(_) => "BitbucketResponseError",
            Self::Elsewhere(_) => "BitbucketUntrustedUrlError",
            Self::Unsent => "BitbucketRequestError",
            Self::Unreadable(_) | Self::Commit | Self::NoAccount => "BitbucketResponseDecodeError",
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
            Self::Status(429) => "rate-limited",
            Self::Status(404) => "not-found",
            _ => "failed",
        }
    }

    /// Whether a part of a page is shown without what failed: not where asking
    /// is what is refused (`recoverRead`).
    pub(crate) fn recoverable(&self) -> bool {
        !matches!(
            self,
            Self::Refused { status: 429, .. } | Self::Status(429) | Self::Secret(_)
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

    /// A GET of `path`, its redirects followed while they stay at the API.
    pub(crate) async fn get(&self, path: &str) -> Result<Body, BitbucketError> {
        let (settings, _) = self.settings.bitbucket();
        let secrets = self.settings.secrets();
        let credential = credential(&settings, &self.env, secrets.as_deref()).await;
        let credential = credential.map_err(|unread| BitbucketError::Secret(unread.0))?;
        let authorization = credential.as_ref().and_then(|held| held.header());
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
        if let Some(value) = &authorization {
            headers.insert(AUTHORIZATION, value.clone());
        }
        let mut url = self.address(path)?;
        let _permit = self.requests.acquire().await.ok();
        for hop in 0.. {
            let asked = self.http.send_following(
                0,
                Method::GET,
                url.as_str(),
                headers.clone(),
                None,
                MAX_BYTES,
                None,
            );
            let answer = talia_prims::timeout(self.clock.as_ref(), TIMEOUT, asked)
                .await
                .and_then(Result::ok)
                .ok_or(BitbucketError::Unsent)?;
            let status = answer.status;
            if (300..400).contains(&status)
                && hop < MAX_REDIRECTS
                && let Some(location) = answer.headers.get(LOCATION)
            {
                let location = location.to_str().map_err(|_| elsewhere(None))?;
                let next = url.join(location).map_err(|_| elsewhere(None))?;
                url = self.address(next.as_str())?;
                continue;
            }
            let credentialed = authorization.is_some();
            return match status {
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
            };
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

fn elsewhere(url: Option<&Url>) -> BitbucketError {
    let origin = url.map(|url| url.origin().ascii_serialization());
    BitbucketError::Elsewhere(origin.unwrap_or_else(|| "an unreadable url".to_owned()))
}
