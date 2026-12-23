//! `probeTailscaleHttpsEndpoint`: whether an address answers as this server.

use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt as _, Empty, Limited};
use hyper::Request;
use hyper::body::Bytes;
use hyper_rustls::HttpsConnectorBuilder;
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use talia_prims::Clock;

/// `TAILSCALE_PROBE_TIMEOUT`.
const TIMEOUT: Duration = Duration::from_millis(2_500);
/// The descriptor is a few hundred bytes.
const LIMIT: usize = 64 * 1024;

#[allow(
    deprecated,
    reason = "ring: aws-lc-rs is a C library that takes minutes to build"
)]
async fn environment_id(url: &str) -> Option<String> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let connector = HttpsConnectorBuilder::new()
        .with_provider_and_native_roots(provider)
        .map_err(|error| tracing::warn!(%error, "no TLS for requests"))
        .ok()?
        .https_or_http()
        .enable_http1()
        .build();
    let client = Client::builder(TokioExecutor::new()).build::<_, Empty<Bytes>>(connector);
    let request = Request::get(url).body(Empty::new()).ok()?;
    let answer = client.request(request).await.ok()?;
    if !answer.status().is_success() {
        return None;
    }
    let body = Limited::new(answer.into_body(), LIMIT)
        .collect()
        .await
        .ok()?
        .to_bytes();
    let descriptor: serde_json::Value = serde_json::from_slice(&body).ok()?;
    Some(descriptor.get("environmentId")?.as_str()?.to_owned())
}

/// Whether the server at `base_url` is the one of `id`: another app or another
/// server can hold the Serve port.
pub async fn answers_as(clock: &dyn Clock, base_url: &str, id: &str) -> bool {
    let Ok(url) = url::Url::parse(base_url).and_then(|url| url.join("/.well-known/t3/environment"))
    else {
        return false;
    };
    let asked = environment_id(url.as_str());
    let answered = talia_prims::timeout(clock, TIMEOUT, asked).await.flatten();
    answered.as_deref() == Some(id)
}
