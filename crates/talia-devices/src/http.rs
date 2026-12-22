//! Requests to a device hub or a gateway: whole bodies, bounded, and the
//! proxy's streamed ones.

use std::sync::{Arc, OnceLock};

use axum::body::Body;
use http_body_util::{BodyExt as _, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::{Method, Request, Response};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;

type Pool = Client<HttpsConnector<HttpConnector>, Body>;

const MAX_BODY: usize = 64 * 1024 * 1024;

#[derive(Clone, Default)]
pub struct Http(Arc<OnceLock<Option<Pool>>>);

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

#[allow(
    deprecated,
    reason = "ring: aws-lc-rs is a C library that takes minutes to build"
)]
fn connect() -> Option<Pool> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let connector = HttpsConnectorBuilder::new()
        .with_provider_and_native_roots(provider)
        .map_err(|error| tracing::warn!(%error, "no TLS for device hosts"))
        .ok()?
        .https_or_http()
        .enable_http1()
        .build();
    Some(Client::builder(TokioExecutor::new()).build(connector))
}

impl Http {
    fn pool(&self) -> Result<&Pool, HttpError> {
        self.0
            .get_or_init(connect)
            .as_ref()
            .ok_or_else(|| HttpError("no HTTP client".to_owned()))
    }

    /// Sends a request as it is and streams the answer.
    pub(crate) async fn forward(
        &self,
        request: Request<Body>,
    ) -> Result<Response<Incoming>, HttpError> {
        self.pool()?
            .request(request)
            .await
            .map_err(|error| HttpError(error.to_string()))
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
        let response = self
            .pool()?
            .request(request)
            .await
            .map_err(|error| HttpError(error.to_string()))?;
        let status = response.status().as_u16();
        let body = Limited::new(response.into_body(), MAX_BODY)
            .collect()
            .await
            .map_err(|error| HttpError(error.to_string()))?
            .to_bytes();
        Ok(Reply { status, body })
    }
}
