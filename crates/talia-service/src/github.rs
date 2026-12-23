//! SECURITY: the requests of `talia update`, all to GitHub's list of talia's
//! releases and to the files it names by number.
//!
//! - Every address is made here; only a redirect of GitHub leads elsewhere, to
//!   its file server, and each one has to be `https`.
//! - The token goes to `https://api.github.com` and to nobody else, a redirect
//!   included, and is in no text that this gives.
//! - An error names the host, never the address: that of the file server is
//!   signed, and whoever has it can fetch the file of a private repository.

use std::io::{Seek as _, SeekFrom, Write as _};
use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt as _, Empty};
use hyper::body::{Bytes, Incoming};
use hyper::header::{
    ACCEPT, AUTHORIZATION, CONTENT_LENGTH, CONTENT_RANGE, HeaderName, HeaderValue, LOCATION, RANGE,
    USER_AGENT,
};
use hyper::{Request, Response, StatusCode};
use talia_prims::{Clock, timeout};
use url::Url;

use crate::Around;
use crate::release::{Asset, Release};

/// Where talia's releases are.
pub(crate) const REPOSITORY: &str = "talialabs/talia";
const API: &str = "https://api.github.com";

/// As upstream (`cli/update.ts`, `cloud/pinnedRuntime.ts`).
const LIST_WAIT: Duration = Duration::from_secs(30);
const STALL: Duration = Duration::from_secs(60);
const RETRIES: [Duration; 3] = [
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
];
const CONNECT: Duration = Duration::from_secs(20);
const REDIRECTS: usize = 5;
/// A hundred releases with their notes are one or two megabytes.
const LIST_LIMIT: usize = 16 << 20;
const JSON: &str = "application/vnd.github+json";
const BYTES: &str = "application/octet-stream";

/// A token of GitHub. It cannot be printed.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl Token {
    /// None for one that is empty, which counts as none.
    #[must_use]
    pub fn new(text: &str) -> Option<Self> {
        let text = text.trim();
        (!text.is_empty()).then(|| Self(text.to_owned()))
    }

    /// None when it has a character that cannot be sent.
    fn header(&self) -> Option<HeaderValue> {
        let mut value = HeaderValue::from_str(&format!("Bearer {}", self.0)).ok()?;
        value.set_sensitive(true);
        Some(value)
    }
}

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token")
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum Failure {
    #[error("{host} answered {status}")]
    Status { host: String, status: u16 },
    /// Too many requests, until this time if it is said (milliseconds since 1970).
    #[error("GitHub takes no more requests from this address for now")]
    Limited { until: Option<i64> },
    #[error("{host} could not be reached: {why}")]
    Unreachable { host: String, why: String },
    #[error("the connection to {host} broke off")]
    Interrupted { host: String },
    #[error("{host} sent nothing for {} seconds", .wait.as_secs())]
    Slow { host: String, wait: Duration },
    #[error("{host} was to be reached without https, which this does not do")]
    Insecure { host: String },
    #[error("the answer led from one address to the next without an end")]
    Redirects,
    #[error("the list is not one of releases")]
    Shape,
    #[error("{0}")]
    Unexpected(String),
    #[error("it could not be written: {0}")]
    Disk(#[from] std::io::Error),
}

impl Failure {
    /// Whether the same request can go well a moment later.
    fn passes(&self) -> bool {
        match self {
            Self::Status { status, .. } => *status >= 500 || matches!(status, 408 | 429),
            Self::Unreachable { .. } | Self::Interrupted { .. } | Self::Slow { .. } => true,
            _ => false,
        }
    }
}

type Pool = talia_net::Client<Empty<Bytes>>;

pub(crate) struct GitHub {
    pool: Pool,
    clock: Arc<dyn Clock>,
    token: Option<HeaderValue>,
    /// A test's server, which gets `<origin>/<host><path>` for each request.
    stand_in: Option<String>,
}

fn host(url: &Url) -> String {
    url.host_str()
        .unwrap_or("a server without a name")
        .to_owned()
}

fn unexpected(what: &str) -> Failure {
    Failure::Unexpected(what.to_owned())
}

/// The last cause, which says what happened and names no address of ours.
fn deepest(error: &(dyn std::error::Error + 'static)) -> String {
    let mut last = error;
    while let Some(next) = last.source() {
        last = next;
    }
    last.to_string()
}

fn header(response: &Response<Incoming>, name: &HeaderName) -> Option<String> {
    let value = response.headers().get(name)?;
    value.to_str().ok().map(str::to_owned)
}

impl GitHub {
    pub(crate) fn new(around: &Around, token: Option<&Token>) -> Result<Self, String> {
        let token = token.map(|token| {
            token.header().ok_or_else(|| {
                "The GitHub token has a character that no token has. Check `--github-token` (or \
                 GH_TOKEN / GITHUB_TOKEN)."
                    .to_owned()
            })
        });
        let tls = match &around.stand_in {
            // It speaks plain HTTP, and this machine may have no certificates.
            Some(_) => talia_tls::client_config_or_none(),
            None => talia_tls::client_config().map_err(|error| {
                format!("GitHub cannot be asked, because {error} on this machine.")
            })?,
        };
        Ok(Self {
            pool: talia_net::client(talia_net::connector_within(tls, CONNECT)),
            clock: Arc::clone(&around.clock),
            token: token.transpose()?,
            stand_in: around.stand_in.clone(),
        })
    }

    pub(crate) fn has_token(&self) -> bool {
        self.token.is_some()
    }

    /// The answer to a GET of `url`, after its redirects, and who gave it. It
    /// is a good one: 200, or 206 for the rest of a file from `from` on.
    async fn get(
        &self,
        mut url: Url,
        accept: &'static str,
        from: u64,
    ) -> Result<(String, Response<Incoming>), Failure> {
        for _ in 0..=REDIRECTS {
            let host = host(&url);
            // Whoever is on the way could answer anything else.
            if url.scheme() != "https" {
                return Err(Failure::Insecure { host });
            }
            let is_api = url.origin().ascii_serialization() == API;
            let target = match (&self.stand_in, url.as_str().strip_prefix("https://")) {
                (Some(origin), Some(rest)) => format!("{origin}/{rest}"),
                _ => url.as_str().to_owned(),
            };
            let mut request = Request::get(target)
                .header(USER_AGENT, "talia")
                .header(ACCEPT, accept);
            if is_api {
                request = request.header("x-github-api-version", "2022-11-28");
                if let Some(token) = &self.token {
                    request = request.header(AUTHORIZATION, token.clone());
                }
            }
            if from > 0 {
                request = request.header(RANGE, format!("bytes={from}-"));
            }
            let request = request
                .body(Empty::new())
                .map_err(|_| unexpected("the answer led to an address that cannot be asked"))?;
            let response = self.pool.request(request).await;
            let response = response.map_err(|error| Failure::Unreachable {
                host: host.clone(),
                why: deepest(&error),
            })?;
            let status = response.status();
            if matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
                let next = header(&response, &LOCATION);
                let next = next.and_then(|next| url.join(&next).ok());
                url = next.ok_or_else(|| unexpected("the answer led nowhere"))?;
                // A name and password in an address would be sent.
                let _ = (url.set_username(""), url.set_password(None));
                continue;
            }
            if is_api && let Some(until) = self.limited(&response) {
                return Err(Failure::Limited { until });
            }
            if status == StatusCode::OK || (from > 0 && status == StatusCode::PARTIAL_CONTENT) {
                return Ok((host, response));
            }
            return Err(Failure::Status {
                host,
                status: status.as_u16(),
            });
        }
        Err(Failure::Redirects)
    }

    /// Whether GitHub refuses because it was asked too often, and until when
    /// (docs.github.com, "Rate limits for the REST API").
    fn limited(&self, response: &Response<Incoming>) -> Option<Option<i64>> {
        if !matches!(response.status().as_u16(), 403 | 429) {
            return None;
        }
        let number = |name| {
            let value = header(response, &HeaderName::from_static(name))?;
            value.trim().parse::<i64>().ok()
        };
        if let Some(seconds) = number("retry-after") {
            let until = seconds.saturating_mul(1000);
            return Some(Some(self.clock.now_millis().saturating_add(until)));
        }
        (number("x-ratelimit-remaining") == Some(0))
            .then(|| number("x-ratelimit-reset").map(|at| at.saturating_mul(1000)))
    }

    /// One page of the list of releases.
    pub(crate) async fn releases(&self, count: u32, page: u32) -> Result<Vec<Release>, Failure> {
        let url = format!("{API}/repos/{REPOSITORY}/releases?per_page={count}&page={page}");
        let url = Url::parse(&url).map_err(|error| unexpected(&error.to_string()))?;
        let slow = Failure::Slow {
            host: host(&url),
            wait: LIST_WAIT,
        };
        let read = async {
            let (_, response) = self.get(url, JSON, 0).await?;
            let body = self.body(response, LIST_LIMIT).await?;
            let text = String::from_utf8_lossy(&body);
            talia_json::from_str(&text).map_err(|_| Failure::Shape)
        };
        timeout(&*self.clock, LIST_WAIT, read)
            .await
            .unwrap_or(Err(slow))
    }

    async fn body(&self, response: Response<Incoming>, limit: usize) -> Result<Vec<u8>, Failure> {
        let mut body = response.into_body();
        let mut all = Vec::new();
        while let Some(frame) = body.frame().await {
            let frame = frame.map_err(|error| unexpected(&deepest(&error)))?;
            let Ok(chunk) = frame.into_data() else {
                continue;
            };
            if all.len() + chunk.len() > limit {
                return Err(unexpected("the answer is longer than it can be"));
            }
            all.extend_from_slice(&chunk);
        }
        Ok(all)
    }

    /// Fetches `asset` into `file`, which is empty: as many bytes as GitHub's
    /// list says and no more. After a break it goes on from where it was.
    pub(crate) async fn download(
        &self,
        asset: &Asset,
        file: &mut std::fs::File,
        mut progress: impl FnMut(u64),
    ) -> Result<(), Failure> {
        // By its number: the address in the list is one more thing to trust.
        let url = format!("{API}/repos/{REPOSITORY}/releases/assets/{}", asset.id);
        let url = Url::parse(&url).map_err(|error| unexpected(&error.to_string()))?;
        let mut received = 0;
        let mut retries = RETRIES.iter();
        loop {
            let tried = self
                .attempt(&url, asset.size, file, &mut received, &mut progress)
                .await;
            let error = match tried {
                Ok(()) => return Ok(()),
                Err(error) => error,
            };
            match retries.next().filter(|_| error.passes()) {
                Some(wait) => self.clock.sleep(*wait).await,
                None => return Err(error),
            }
        }
    }

    async fn attempt(
        &self,
        url: &Url,
        size: u64,
        file: &mut std::fs::File,
        received: &mut u64,
        progress: &mut impl FnMut(u64),
    ) -> Result<(), Failure> {
        let slow = |host: &str| Failure::Slow {
            host: host.to_owned(),
            wait: STALL,
        };
        let asked = timeout(&*self.clock, STALL, self.get(url.clone(), BYTES, *received)).await;
        let (host, response) = asked.unwrap_or_else(|| Err(slow(&host(url))))?;
        if response.status() == StatusCode::PARTIAL_CONTENT {
            let last = size.saturating_sub(1);
            let expected = format!("bytes {received}-{last}/{size}");
            if header(&response, &CONTENT_RANGE).as_ref() != Some(&expected) {
                return Err(unexpected(
                    "another part of the file came than was asked for",
                ));
            }
        } else {
            *received = 0;
        }
        let wrong = || unexpected("the file has another size than GitHub's list says");
        let announced = header(&response, &CONTENT_LENGTH).and_then(|it| it.parse::<u64>().ok());
        if announced.is_some_and(|length| length != size - *received) {
            return Err(wrong());
        }
        file.set_len(*received)?;
        file.seek(SeekFrom::Start(*received))?;
        progress(*received);
        let mut body = response.into_body();
        while *received < size {
            let frame = timeout(&*self.clock, STALL, body.frame()).await;
            let frame = match frame.ok_or_else(|| slow(&host))? {
                None => break,
                Some(frame) => frame.map_err(|_| Failure::Interrupted { host: host.clone() })?,
            };
            let Ok(chunk) = frame.into_data() else {
                continue;
            };
            if chunk.len() as u64 > size - *received {
                return Err(wrong());
            }
            file.write_all(&chunk)?;
            *received += chunk.len() as u64;
            progress(*received);
        }
        if *received < size {
            return Err(Failure::Interrupted { host });
        }
        Ok(())
    }
}
