//! The requests to hosts that need a key: the trackers' and these forges'. The server sends them with
//! the pull requests' transport (redirects as `fetch` follows them, without
//! the key to another origin); a test answers them itself.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use hyper::Method;
use hyper::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue, USER_AGENT};
use serde_json::Value;

use super::token::Token;
use crate::github::Transport;

/// More than any tracker's answer.
const MAX_BODY: usize = 64 * 1024 * 1024;
/// As many as `fetch` follows.
const MAX_REDIRECTS: usize = 20;

pub struct HttpRequest {
    /// `GET`, `POST`, `PUT` or `PATCH`.
    pub method: &'static str,
    pub url: String,
    /// The value of the `Authorization` header, which holds the key.
    pub authorization: Token,
    pub body: Option<Value>,
    pub timeout: Duration,
    /// The `User-Agent`, for a host that is told one.
    pub agent: Option<&'static str>,
    /// Whether redirects are followed here; a caller that must choose which
    /// says no and gets the redirect itself.
    pub follow: bool,
}

pub struct HttpResponse {
    pub status: u16,
    /// Names in lower case.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        let mut headers = self.headers.iter();
        headers
            .find(|(found, _)| found == name)
            .map(|(_, value)| value.as_str())
    }
}

/// No answer came. What happened is not passed on: it can name the address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unreachable;

#[async_trait]
pub trait Http: Send + Sync + 'static {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, Unreachable>;

    /// As `send`, for an answer that is not JSON, which the host is told.
    async fn send_accepting(
        &self,
        request: HttpRequest,
        _accept: &'static str,
    ) -> Result<HttpResponse, Unreachable> {
        self.send(request).await
    }
}

/// The server's own.
#[derive(Default)]
pub struct Network(Transport);

impl Network {
    #[must_use]
    pub fn shared() -> Arc<dyn Http> {
        Arc::new(Self::default())
    }
}

#[async_trait]
impl Http for Network {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, Unreachable> {
        self.send_accepting(request, "application/json").await
    }

    async fn send_accepting(
        &self,
        request: HttpRequest,
        accept: &'static str,
    ) -> Result<HttpResponse, Unreachable> {
        let method = Method::from_bytes(request.method.as_bytes()).map_err(|_| Unreachable)?;
        // Trimmed as `fetch` trims a header value: a key file written by hand
        // may end in a newline.
        let value = request.authorization.expose();
        let value = value.trim_matches(['\t', '\n', '\r', ' ']);
        let mut authorization = HeaderValue::from_str(value).map_err(|_| Unreachable)?;
        authorization.set_sensitive(true);
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, authorization);
        headers.insert(ACCEPT, HeaderValue::from_static(accept));
        let body = match &request.body {
            None => None,
            Some(body) => {
                headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
                Some(talia_json::stringify(body).into_bytes())
            }
        };
        if let Some(agent) = request.agent {
            headers.insert(USER_AGENT, HeaderValue::from_static(agent));
        }
        let follow = if request.follow { MAX_REDIRECTS } else { 0 };
        let url = &request.url;
        let send = self
            .0
            .send_following(follow, method, url, headers, body, MAX_BODY, None);
        let answer = tokio::time::timeout(request.timeout, send)
            .await
            .map_err(|_| Unreachable)?
            .map_err(|_| Unreachable)?;
        // A byte outside ASCII is read as Latin-1, as `fetch` reads it.
        let headers = answer.headers.iter().map(|(name, value)| {
            let value = value.as_bytes().iter().copied().map(char::from);
            (name.as_str().to_owned(), value.collect())
        });
        Ok(HttpResponse {
            status: answer.status,
            headers: headers.collect(),
            body: answer.body,
        })
    }
}
