//! How a provider is reached: over HTTPS, following no redirect, with the key
//! in its header. A test sends every request to a server of its own instead.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll};
use std::time::Duration;

use http_body_util::Full;
use hyper::body::{Bytes, Incoming};
use hyper::header::{AUTHORIZATION, CONTENT_TYPE, HeaderName, HeaderValue};
use hyper::{Method, Request, Response, Uri};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::{TokioExecutor, TokioTimer};
use talia_app::Need;
use talia_kernel::Env;
use talia_prims::{Clock, clock};
use tower_service::Service;

use super::Provider;

/// The longest a connection, TLS and all, may take to open.
const CONNECT_WAIT: Duration = Duration::from_secs(10);
/// A connection left unused this long is not used again: the other end may
/// have closed it.
const IDLE: Duration = Duration::from_secs(5);

type Connector = HttpsConnector<HttpConnector>;
type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// A connector that gives up after [`CONNECT_WAIT`].
#[derive(Clone)]
pub(crate) struct Bounded {
    inner: Connector,
    clock: Arc<dyn Clock>,
}

impl Service<Uri> for Bounded {
    type Response = <Connector as Service<Uri>>::Response;
    type Error = BoxError;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, BoxError>> + Send>>;

    fn poll_ready(&mut self, context: &mut Context<'_>) -> Poll<Result<(), BoxError>> {
        self.inner.poll_ready(context)
    }

    fn call(&mut self, to: Uri) -> Self::Future {
        let connecting = self.inner.call(to);
        let time = Arc::clone(&self.clock);
        Box::pin(async move {
            let connected = clock::timeout(time.as_ref(), CONNECT_WAIT, connecting).await;
            connected.unwrap_or_else(|| Err("the connection took too long".into()))
        })
    }
}

pub(crate) type Pool = Client<Bounded, Full<Bytes>>;

/// The client, made at the first request.
pub(crate) struct Net {
    /// A test's server, which gets `<origin>/<host><path>` for each request.
    fake: Option<String>,
    env: Need<Env>,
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
pub(crate) fn client(clock: Arc<dyn Clock>) -> Option<Pool> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let connector = HttpsConnectorBuilder::new()
        .with_provider_and_native_roots(provider)
        .map_err(|error| tracing::warn!(%error, "no TLS for requests"))
        .ok()?
        .https_or_http()
        .enable_http1()
        .build();
    let connector = Bounded {
        inner: connector,
        clock,
    };
    let mut client = Client::builder(TokioExecutor::new());
    client.pool_idle_timeout(IDLE).pool_timer(TokioTimer::new());
    Some(client.build(connector))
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
    pub(crate) fn new(fake: Option<String>, env: Need<Env>) -> Self {
        Self {
            fake,
            env,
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
            .get_or_init(|| client(Arc::clone(&self.env.get().clock)))
            .as_ref()
            .ok_or(Unreachable)?;
        client.request(request).await.map_err(|error| {
            tracing::debug!(connect = error.is_connect(), "a provider was not reached");
            Unreachable
        })
    }
}
