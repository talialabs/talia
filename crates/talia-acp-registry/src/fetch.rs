//! Gets the registry's index and its archives.
//!
//! HTTPS only. Plain HTTP is taken from this computer alone, which is how a
//! test stands in for the registry, and a redirect never leaves HTTPS for it.

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use http_body_util::{BodyExt as _, Empty};
use hyper::Request;
use hyper::body::{Bytes, Incoming};
use hyper::header::{LOCATION, USER_AGENT};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use url::Url;

const MOST_REDIRECTS: usize = 20;

#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    #[error("the address is not one this server may ask")]
    Address,
    #[error("the server answered {0}")]
    Status(u16),
    #[error("{0}")]
    Network(String),
}

/// Where the registry's files come from.
#[async_trait]
pub trait Fetch: Send + Sync {
    /// The body at `url`, after its redirects. Only a 2xx answer has one.
    async fn get(&self, url: &str) -> Result<Box<dyn Body>, FetchError>;
}

/// A body, piece by piece.
#[async_trait]
pub trait Body: Send {
    async fn chunk(&mut self) -> Result<Option<Vec<u8>>, FetchError>;
}

/// Whether `url` may be asked at all.
fn allowed(url: &Url) -> bool {
    let local = matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
    url.username().is_empty()
        && url.password().is_none_or(str::is_empty)
        && (url.scheme() == "https" || (url.scheme() == "http" && local))
}

/// Where a redirect from `from` to `location` leads, if it may be followed.
fn onward(from: &Url, location: &str) -> Option<Url> {
    let to = from.join(location).ok()?;
    let stays_safe = from.scheme() != "https" || to.scheme() == "https";
    (allowed(&to) && stays_safe).then_some(to)
}

type Pool = Client<HttpsConnector<HttpConnector>, Empty<Bytes>>;

/// The network.
#[derive(Default)]
pub struct Https(OnceLock<Option<Pool>>);

#[allow(
    deprecated,
    reason = "ring: aws-lc-rs is a C library that takes minutes to build"
)]
fn connect() -> Option<Pool> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let connector = HttpsConnectorBuilder::new()
        .with_provider_and_native_roots(provider)
        .map_err(|error| tracing::warn!(%error, "no TLS for the ACP Registry"))
        .ok()?
        .https_or_http()
        .enable_http1()
        .build();
    Some(Client::builder(TokioExecutor::new()).build(connector))
}

struct Received(Incoming);

#[async_trait]
impl Body for Received {
    async fn chunk(&mut self) -> Result<Option<Vec<u8>>, FetchError> {
        while let Some(frame) = self.0.frame().await {
            let frame = frame.map_err(|error| FetchError::Network(error.to_string()))?;
            if let Ok(data) = frame.into_data() {
                return Ok(Some(data.to_vec()));
            }
        }
        Ok(None)
    }
}

#[async_trait]
impl Fetch for Https {
    async fn get(&self, url: &str) -> Result<Box<dyn Body>, FetchError> {
        let pool = self.0.get_or_init(connect).as_ref();
        let pool = pool.ok_or_else(|| FetchError::Network("TLS is not set up".to_owned()))?;
        let mut url = Url::parse(url).map_err(|_| FetchError::Address)?;
        if !allowed(&url) {
            return Err(FetchError::Address);
        }
        for _ in 0..=MOST_REDIRECTS {
            let request = Request::get(url.as_str())
                .header(USER_AGENT, "talia")
                .body(Empty::new())
                .map_err(|_| FetchError::Address)?;
            let response = pool
                .request(request)
                .await
                .map_err(|error| FetchError::Network(error.to_string()))?;
            let status = response.status();
            if status.is_success() {
                return Ok(Box::new(Received(response.into_body())));
            }
            if !matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
                return Err(FetchError::Status(status.as_u16()));
            }
            let location = response.headers().get(LOCATION);
            let location = location.and_then(|value| value.to_str().ok());
            url = location
                .and_then(|location| onward(&url, location))
                .ok_or(FetchError::Address)?;
        }
        Err(FetchError::Network("too many redirects".to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_http_is_for_this_computer_and_never_after_https() {
        let may = |url: &str| Url::parse(url).is_ok_and(|url| allowed(&url));
        assert!(may("https://example.com/a"));
        assert!(may("http://127.0.0.1:1234/a"));
        assert!(may("http://localhost/a"));
        assert!(may("http://[::1]:1234/a"));
        assert!(!may("http://example.com/a"));
        assert!(!may("http://127.0.0.1.example.com/a"));
        assert!(!may("https://user@example.com/a"));
        assert!(!may("file:///etc/passwd"));

        let https = Url::parse("https://example.com/a/b").unwrap();
        assert_eq!(
            onward(&https, "c").unwrap().as_str(),
            "https://example.com/a/c"
        );
        assert_eq!(
            onward(&https, "https://files.example.org/x")
                .unwrap()
                .as_str(),
            "https://files.example.org/x"
        );
        assert!(onward(&https, "http://127.0.0.1/x").is_none());
        assert!(onward(&https, "http://example.com/x").is_none());
        let local = Url::parse("http://127.0.0.1:1/a").unwrap();
        assert!(onward(&local, "/b").is_some());
        assert!(onward(&local, "http://example.com/b").is_none());
    }
}
