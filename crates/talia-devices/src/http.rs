//! Requests to a device hub or a gateway: whole bodies, bounded, and the
//! proxy's streamed ones.

use std::sync::{Arc, OnceLock};

use axum::body::Body;
use http_body_util::{BodyExt as _, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::{Method, Request, Response};
use hyper_rustls::{ConfigBuilderExt as _, HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use rustls::ClientConfig;

type Plain = Client<HttpConnector, Body>;
type Tls = Client<HttpsConnector<HttpConnector>, Body>;

const MAX_BODY: usize = 64 * 1024 * 1024;

/// The two clients: a hub and a daemon on this machine are spoken to in the
/// clear, so a machine without root certificates still has its devices.
#[derive(Clone, Default)]
pub struct Http(Arc<Pools>);

#[derive(Default)]
struct Pools {
    plain: OnceLock<Plain>,
    trusted: OnceLock<Option<Arc<ClientConfig>>>,
    tls: OnceLock<Option<Tls>>,
}

#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    pub body: Bytes,
}

impl Reply {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// Why a request got no usable answer, named as upstream's defects are.
#[derive(Debug, Clone, thiserror::Error)]
#[error("{0}")]
pub struct HttpError(pub String);

/// What a device host's certificate is checked against, for requests and for
/// the sockets of the panel alike. ring: aws-lc-rs is a C library that takes
/// minutes to build.
#[allow(deprecated, reason = "ring has no post-quantum algorithms")]
fn trusted() -> Option<Arc<ClientConfig>> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| error.to_string())
        .and_then(|builder| {
            builder
                .with_native_roots()
                .map_err(|error| error.to_string())
        })
        .map_err(|error| tracing::warn!(%error, "no TLS for device hosts"))
        .ok()?;
    Some(Arc::new(config.with_no_client_auth()))
}

fn secure(config: &ClientConfig) -> Tls {
    let connector = HttpsConnectorBuilder::new()
        .with_tls_config(config.clone())
        .https_only()
        .enable_http1()
        .build();
    Client::builder(TokioExecutor::new()).build(connector)
}

impl Http {
    /// `None` on a machine without root certificates.
    pub(crate) fn tls(&self) -> Option<Arc<ClientConfig>> {
        self.0.trusted.get_or_init(trusted).clone()
    }

    async fn request(&self, request: Request<Body>) -> Result<Response<Incoming>, HttpError> {
        let answer = if request.uri().scheme_str() == Some("https") {
            let tls = self
                .0
                .tls
                .get_or_init(|| self.tls().map(|config| secure(&config)));
            let tls = tls.as_ref();
            let tls = tls.ok_or_else(|| HttpError("no TLS for device hosts".to_owned()))?;
            tls.request(request)
        } else {
            let plain = || Client::builder(TokioExecutor::new()).build_http();
            self.0.plain.get_or_init(plain).request(request)
        };
        answer.await.map_err(|error| HttpError(error.to_string()))
    }

    /// Sends a request as it is and streams the answer.
    pub(crate) async fn forward(
        &self,
        request: Request<Body>,
    ) -> Result<Response<Incoming>, HttpError> {
        self.request(request).await
    }

    pub async fn send(
        &self,
        method: Method,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<Vec<u8>>,
    ) -> Result<Reply, HttpError> {
        let mut request = Request::builder().method(method).uri(url);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let request = request
            .body(Body::from(body.unwrap_or_default()))
            .map_err(|error| HttpError(error.to_string()))?;
        let response = self.request(request).await?;
        let status = response.status().as_u16();
        let body = Limited::new(response.into_body(), MAX_BODY)
            .collect()
            .await
            .map_err(|error| HttpError(error.to_string()))?
            .to_bytes();
        Ok(Reply { status, body })
    }
}
