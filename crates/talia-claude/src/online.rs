//! The one address the model manifest is downloaded from, asked over HTTPS.

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use http_body_util::{BodyExt as _, Empty, Limited};
use hyper::Request;
use hyper::body::Bytes;
use hyper::header::{ACCEPT, USER_AGENT};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;

/// Upstream's manifest, as its servers download it.
pub const URL: &str = "https://raw.githubusercontent.com/pingdotgg/t3code/main/apps/server/src/provider/model-manifest.json";

/// Another address for [`URL`], for tests; empty asks nobody.
pub const OVERRIDE: &str = "TALIA_MODEL_MANIFEST_URL";

/// Far over the manifest's size (30 KiB at the pin); upstream sets no limit.
pub const MAX_BYTES: usize = 4 * 1024 * 1024;

/// Where a manifest comes from.
#[async_trait]
pub trait ManifestSource: Send + Sync {
    /// The body of a successful answer. The caller sets the deadline.
    async fn fetch(&self) -> Option<Vec<u8>>;
}

/// Nobody to ask.
pub struct Nobody;

#[async_trait]
impl ManifestSource for Nobody {
    async fn fetch(&self) -> Option<Vec<u8>> {
        None
    }
}

type Pool = Client<HttpsConnector<HttpConnector>, Empty<Bytes>>;

pub struct Online {
    url: String,
    pool: OnceLock<Option<Pool>>,
}

impl Online {
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            pool: OnceLock::new(),
        }
    }
}

#[allow(
    deprecated,
    reason = "ring: aws-lc-rs is a C library that takes minutes to build"
)]
fn connect() -> Option<Pool> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let connector = HttpsConnectorBuilder::new()
        .with_provider_and_native_roots(provider)
        .map_err(|error| tracing::warn!(%error, "no TLS for the model manifest"))
        .ok()?
        .https_or_http()
        .enable_http1()
        .build();
    Some(Client::builder(TokioExecutor::new()).build(connector))
}

#[async_trait]
impl ManifestSource for Online {
    async fn fetch(&self) -> Option<Vec<u8>> {
        let pool = self.pool.get_or_init(connect).as_ref()?;
        let request = Request::get(&self.url)
            .header(ACCEPT, "*/*")
            .header(USER_AGENT, "talia")
            .body(Empty::new())
            .ok()?;
        let response = pool.request(request).await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        let body = Limited::new(response.into_body(), MAX_BYTES);
        Some(body.collect().await.ok()?.to_bytes().to_vec())
    }
}
