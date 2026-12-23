//! `probeTailscaleHttpsEndpoint` and `pair`'s `probeEnvironmentDescriptor`:
//! who answers at an address.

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

/// Who answers at an address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answerer {
    /// Nobody, or a proxy with nothing behind it (502, 503, 504): what a route
    /// left by an earlier run looks like.
    Nobody,
    /// Something that is no server.
    Other,
    /// A server, by its environment id.
    Server(String),
}

#[allow(
    deprecated,
    reason = "ring: aws-lc-rs is a C library that takes minutes to build"
)]
async fn ask(url: &str) -> Answerer {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let connector = HttpsConnectorBuilder::new()
        .with_provider_and_native_roots(provider)
        .map_err(|error| tracing::warn!(%error, "no TLS for requests"));
    let Ok(connector) = connector else {
        return Answerer::Nobody;
    };
    let connector = connector.https_or_http().enable_http1().build();
    let client = Client::builder(TokioExecutor::new()).build::<_, Empty<Bytes>>(connector);
    let Ok(request) = Request::get(url).body(Empty::new()) else {
        return Answerer::Nobody;
    };
    let Ok(answer) = client.request(request).await else {
        return Answerer::Nobody;
    };
    if matches!(answer.status().as_u16(), 502..=504) {
        return Answerer::Nobody;
    }
    if !answer.status().is_success() {
        return Answerer::Other;
    }
    let body = Limited::new(answer.into_body(), LIMIT).collect().await;
    let descriptor = body
        .ok()
        .and_then(|body| serde_json::from_slice::<serde_json::Value>(&body.to_bytes()).ok());
    let id = descriptor
        .as_ref()
        .and_then(|body| body.get("environmentId")?.as_str());
    id.map_or(Answerer::Other, |id| Answerer::Server(id.to_owned()))
}

/// Who answers for `base_url`, within `probeTailscaleHttpsEndpoint`'s time.
pub async fn who_answers(clock: &dyn Clock, base_url: &str) -> Answerer {
    let url = url::Url::parse(base_url).and_then(|url| url.join("/.well-known/t3/environment"));
    let Ok(url) = url else {
        return Answerer::Nobody;
    };
    let asked = ask(url.as_str());
    let answered = talia_prims::timeout(clock, TIMEOUT, asked).await;
    answered.unwrap_or(Answerer::Nobody)
}

/// Whether the server at `base_url` is the one of `id`: another app or another
/// server can hold the Serve port.
pub async fn answers_as(clock: &dyn Clock, base_url: &str, id: &str) -> bool {
    who_answers(clock, base_url).await == Answerer::Server(id.to_owned())
}
