//! How a provider is reached: over HTTPS, following no redirect, with the key
//! in its header. A test sends every request to a server of its own instead.

use std::sync::{Arc, OnceLock};

use http_body_util::Full;
use hyper::body::{Bytes, Incoming};
use hyper::header::{AUTHORIZATION, CONTENT_TYPE, HeaderName, HeaderValue};
use hyper::{Method, Request, Response};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;

use super::Provider;

type Pool = Client<HttpsConnector<HttpConnector>, Full<Bytes>>;

/// The client, made at the first request.
#[derive(Default)]
pub(crate) struct Net {
    /// A test's server, which gets `<origin>/<host><path>` for each request.
    fake: Option<String>,
    client: OnceLock<Option<Pool>>,
}

/// The request could not be made or answered. It says no more: a cause could
/// name what was sent.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Unreachable;

#[allow(
    deprecated,
    reason = "ring: aws-lc-rs is a C library that takes minutes to build"
)]
fn client() -> Option<Pool> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let connector = HttpsConnectorBuilder::new()
        .with_provider_and_native_roots(provider)
        .map_err(|error| tracing::warn!(%error, "no TLS for requests"))
        .ok()?
        .https_or_http()
        .enable_http1()
        .build();
    Some(Client::builder(TokioExecutor::new()).build(connector))
}

/// The header that carries `key`, kept out of what is logged of a request.
fn key_header(provider: Provider, key: &str) -> Option<(HeaderName, HeaderValue)> {
    let (name, value) = if provider == Provider::Elevenlabs {
        (HeaderName::from_static("xi-api-key"), key.to_owned())
    } else {
        (AUTHORIZATION, format!("Bearer {key}"))
    };
    let mut value = HeaderValue::from_str(&value).ok()?;
    value.set_sensitive(true);
    Some((name, value))
}

impl Net {
    pub(crate) fn faked(origin: Option<String>) -> Self {
        Self {
            fake: origin,
            client: OnceLock::new(),
        }
    }

    /// Sends a request to `url`, an `https` address of a provider. A body is
    /// given with its content type.
    pub(crate) async fn send(
        &self,
        url: &str,
        key: Option<(Provider, &str)>,
        body: Option<(&str, Vec<u8>)>,
    ) -> Result<Response<Incoming>, Unreachable> {
        let url = match (&self.fake, url.strip_prefix("https://")) {
            (Some(origin), Some(rest)) => format!("{origin}/{rest}"),
            _ => url.to_owned(),
        };
        let method = if body.is_some() {
            Method::POST
        } else {
            Method::GET
        };
        let mut request = Request::builder().method(method).uri(url);
        if let Some((provider, key)) = key {
            let (name, value) = key_header(provider, key).ok_or(Unreachable)?;
            request = request.header(name, value);
        }
        let body = match body {
            Some((kind, bytes)) => {
                request = request.header(CONTENT_TYPE, kind);
                Bytes::from(bytes)
            }
            None => Bytes::new(),
        };
        let request = request.body(Full::new(body)).map_err(|_| Unreachable)?;
        let client = self
            .client
            .get_or_init(client)
            .as_ref()
            .ok_or(Unreachable)?;
        client.request(request).await.map_err(|error| {
            tracing::debug!(connect = error.is_connect(), "a provider was not reached");
            Unreachable
        })
    }
}
