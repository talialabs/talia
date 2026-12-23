//! The requests to `GitCafe`'s and TanStack Source's APIs (`GitCafeApi.ts`,
//! `TanStackSourceApi.ts`). The token goes to the forge's own hosts and no
//! other, and a redirect is followed only within the same API.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use talia_prims::js::{slice, utf16_len};
use url::Url;

use super::forge::{Forge, Reason};
use super::http::{Http, HttpRequest, HttpResponse};
use super::login::Logins;
use super::token::Token;

const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REDIRECTS: usize = 3;
const MAX_PROBLEM_TEXT: usize = 300;

/// A request that has no answer to give.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{detail}")]
pub struct ApiError {
    pub reason: Reason,
    pub detail: String,
    /// When a limited request may be tried again, in epoch milliseconds.
    pub retry_at: Option<i64>,
    /// The request may have arrived and been done: no answer, a 5xx, or a
    /// success that could not be read.
    pub unclear: bool,
    /// The HTTP status, when the host answered with a refusal.
    pub status: Option<u16>,
}

impl ApiError {
    pub(crate) fn failed(detail: impl Into<String>) -> Self {
        Self {
            reason: Reason::Failed,
            detail: detail.into(),
            retry_at: None,
            unclear: false,
            status: None,
        }
    }
}

pub struct Api {
    pub http: Arc<dyn Http>,
    pub logins: Logins,
}

/// A problem's text on one line, not too long; `None` when it says nothing.
fn bounded(text: &str) -> Option<String> {
    let line: Vec<&str> = text
        .split(talia_prims::js::is_js_whitespace)
        .filter(|word| !word.is_empty())
        .collect();
    let line = line.join(" ");
    if line.is_empty() {
        return None;
    }
    Some(match utf16_len(&line) > MAX_PROBLEM_TEXT {
        true => format!("{}…", slice(&line, 0, Some(MAX_PROBLEM_TEXT as i64))),
        false => line,
    })
}

/// What a refusal says of itself: the first of these fields it has. What a
/// host says is not trusted with its own token, which goes before the text is
/// cut: a cut token would no longer be found.
fn problem(body: &[u8], fields: [&str; 2], token: &str) -> Option<String> {
    let problem: Value = serde_json::from_slice(body).ok()?;
    let problem = problem.as_object()?;
    // Upstream reads neither when one of them is no text.
    let texts = fields.map(|field| problem.get(field));
    if texts.iter().flatten().any(|text| !text.is_string()) {
        return None;
    }
    let first = texts.into_iter().flatten().next()?;
    bounded(&first.as_str()?.replace(token, "[redacted]"))
}

/// Where a redirect leads, when it may be followed.
fn redirect(method: &str, from: &Url, answer: &HttpResponse, below: &str) -> Option<Url> {
    if !matches!(answer.status, 301 | 302 | 303 | 307 | 308) {
        return None;
    }
    // 307 and 308 keep the method and body; the others only safely repeat a
    // read.
    if method != "GET" && !matches!(answer.status, 307 | 308) {
        return None;
    }
    let target = from.join(answer.header("location")?).ok()?;
    let within = target.origin() == from.origin()
        && target.username().is_empty()
        && target.password().is_none()
        && target.path().starts_with(below);
    within.then_some(target)
}

impl Api {
    /// Words of a host from a successful answer, cut and without its token as
    /// a refusal's are; `None` when they say nothing or there is no login.
    pub(crate) async fn quoted(&self, forge: Forge, host: &str, text: &str) -> Option<String> {
        let login = self.logins.get(forge, forge.host(host)?).await.ok()?;
        bounded(&text.replace(login.token.expose(), "[redacted]"))
    }

    /// The body of a successful answer. `path` is below the API's root and
    /// starts with `/`.
    /// # Errors
    ///
    /// The host is not the forge's, there is no login, or no good answer came.
    pub async fn request(
        &self,
        forge: Forge,
        host: &str,
        method: &'static str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<String, ApiError> {
        let sent = self.answered(forge, host, method, path, body, None);
        let answer = sent.await?;
        Ok(String::from_utf8_lossy(&answer.body).into_owned())
    }

    /// A successful answer to a read of `accept`, with its headers, under the
    /// same rules as `request`.
    /// # Errors
    /// As `request`.
    pub async fn response(
        &self,
        forge: Forge,
        host: &str,
        path: &str,
        accept: &'static str,
    ) -> Result<HttpResponse, ApiError> {
        let accept = Some(accept);
        self.answered(forge, host, "GET", path, None, accept).await
    }

    async fn answered(
        &self,
        forge: Forge,
        host: &str,
        method: &'static str,
        path: &str,
        body: Option<&Value>,
        accept: Option<&'static str>,
    ) -> Result<HttpResponse, ApiError> {
        let Some(own) = forge.host(host) else {
            let product = forge.label();
            let hosts = forge.hosts().join(" and ");
            return Err(ApiError::failed(format!(
                "{product} lives on {hosts}, not {host}."
            )));
        };
        let login = self.logins.get(forge, own).await;
        let login = login.map_err(|error| ApiError {
            reason: error.reason,
            detail: error.message,
            retry_at: None,
            unclear: false,
            status: None,
        })?;
        let (root, below) = match forge {
            Forge::GitCafe => ("/api", "/api/"),
            Forge::TanStackSource => ("/api/v1", "/api/v1/"),
        };
        let unreachable = || ApiError::failed(format!("Could not reach {}.", forge.label()));
        let mut url =
            Url::parse(&format!("https://{own}{root}{path}")).map_err(|_| unreachable())?;
        let mut hops = 0;
        let answer = loop {
            let request = HttpRequest {
                method,
                url: url.to_string(),
                authorization: Token::new(format!("Bearer {}", login.token.expose())),
                body: body.cloned(),
                timeout: TIMEOUT,
                agent: Some("talia"),
                follow: false,
            };
            let sent = match accept {
                Some(accept) => self.http.send_accepting(request, accept).await,
                None => self.http.send(request).await,
            };
            let answer = sent.map_err(|_| ApiError {
                unclear: true,
                status: None,
                ..unreachable()
            })?;
            match redirect(method, &url, &answer, below).filter(|_| hops < MAX_REDIRECTS) {
                Some(next) => url = next,
                None => break answer,
            }
            hops += 1;
        };
        if (200..300).contains(&answer.status) {
            return Ok(answer);
        }
        if answer.status == 401 {
            self.logins.invalidate(forge, own, &login);
        }
        let reason = match answer.status {
            401 => Reason::Unauthenticated,
            429 => Reason::RateLimited,
            404 => Reason::NotFound,
            _ => Reason::Failed,
        };
        let fields = match forge {
            Forge::GitCafe => ["detail", "title"],
            Forge::TanStackSource => ["error", "message"],
        };
        let detail = problem(&answer.body, fields, login.token.expose())
            .unwrap_or_else(|| format!("{} answered HTTP {}.", forge.label(), answer.status));
        let retry_at = (forge == Forge::TanStackSource && answer.status == 429)
            .then(|| answer.header("retry-after"))
            .flatten()
            .and_then(|seconds| seconds.trim().parse::<f64>().ok())
            .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
            .map(|seconds| {
                let now = self.logins.now();
                now.saturating_add((seconds * 1_000.0) as i64)
            });
        Err(ApiError {
            reason,
            detail,
            retry_at,
            unclear: answer.status >= 500,
            status: Some(answer.status),
        })
    }
}
