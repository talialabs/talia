//! The way out. Every request of talia that can leave this machine is made
//! with a connector of this crate, so that `NODE_USE_ENV_PROXY` holds for all
//! of them as it holds for all of upstream's server.
//!
//! What is trusted is not decided here: the caller gives the TLS
//! configuration (`talia-tls`), which also checks a proxy reached over TLS.
//!
//! The program says once, at its start, what the environment holds
//! ([`install`]). Without that, everything goes direct.

mod proxies;
mod route;

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use hyper::body::Body;
use hyper::{Request, Uri};
use hyper_rustls::HttpsConnector;
use hyper_util::client::legacy;
use hyper_util::client::legacy::connect::Connect;
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls::ClientConfig;

pub use proxies::Proxies;
pub use route::{Route, Stream};

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// TLS to the server asked, over the way its address takes.
pub type Connector = HttpsConnector<Route>;

static INSTALLED: OnceLock<Arc<Proxies>> = OnceLock::new();

/// The proxies of this process. Only the first call counts.
pub fn install(proxies: Proxies) {
    let _ = INSTALLED.set(Arc::new(proxies));
}

fn installed() -> Arc<Proxies> {
    INSTALLED.get().cloned().unwrap_or_default()
}

/// A connector for `http://` and `https://`, HTTP/1.1.
#[must_use]
pub fn connector(tls: ClientConfig) -> Connector {
    installed().connector(tls, None)
}

/// As [`connector`], giving up a TCP connection that takes longer than
/// `limit`.
#[must_use]
pub fn connector_within(tls: ClientConfig, limit: Duration) -> Connector {
    installed().connector(tls, Some(limit))
}

/// A pool of connections of `connector`.
#[must_use]
pub fn client<B, C>(connector: C) -> Client<B, C>
where
    C: Connect + Clone,
    B: Body + Send,
    B::Data: Send,
{
    client_with(&legacy::Client::builder(TokioExecutor::new()), connector)
}

/// As [`client`], with the settings of `builder`.
#[must_use]
pub fn client_with<B, C>(builder: &legacy::Builder, connector: C) -> Client<B, C>
where
    C: Connect + Clone,
    B: Body + Send,
    B::Data: Send,
{
    installed().client(builder, connector)
}

/// A connection to `destination` that carries whatever is written to it: for
/// a WebSocket, whose TLS the caller lays over it. A proxy gives it by
/// `CONNECT` or SOCKS, also for `http`, where Node forwards instead.
///
/// # Errors
///
/// When no connection opens, or the proxy for the address cannot be used.
pub async fn dial(tls: ClientConfig, destination: Uri) -> Result<TokioIo<Stream>, BoxError> {
    installed().dial(tls, destination).await
}

/// A `hyper_util` client that gives a proxy its login.
pub struct Client<B, C = Connector> {
    pool: legacy::Client<C, B>,
    proxies: Arc<Proxies>,
}

/// Says nothing of the proxies, which hold passwords.
impl<B, C> std::fmt::Debug for Client<B, C> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client").finish_non_exhaustive()
    }
}

impl<B, C: Clone> Clone for Client<B, C> {
    fn clone(&self) -> Self {
        Self {
            pool: self.pool.clone(),
            proxies: Arc::clone(&self.proxies),
        }
    }
}

impl<B, C> Client<B, C>
where
    C: Connect + Clone + Send + Sync + 'static,
    B: Body + Send + 'static + Unpin,
    B::Data: Send,
    B::Error: Into<BoxError>,
{
    pub fn request(&self, mut request: Request<B>) -> legacy::ResponseFuture {
        self.proxies.authorize(&mut request);
        self.pool.request(request)
    }
}

impl Proxies {
    /// [`connector_within`] with these proxies.
    #[must_use]
    pub fn connector(self: &Arc<Self>, tls: ClientConfig, limit: Option<Duration>) -> Connector {
        let route = Route::new(Arc::clone(self), tls.clone(), limit);
        hyper_rustls::HttpsConnectorBuilder::new()
            .with_tls_config(tls)
            .https_or_http()
            .enable_http1()
            .wrap_connector(route)
    }

    /// [`client_with`] with these proxies.
    #[must_use]
    pub fn client<B, C>(self: &Arc<Self>, builder: &legacy::Builder, connector: C) -> Client<B, C>
    where
        C: Connect + Clone,
        B: Body + Send,
        B::Data: Send,
    {
        Client {
            pool: builder.build(connector),
            proxies: Arc::clone(self),
        }
    }

    /// [`dial`] with these proxies.
    ///
    /// # Errors
    ///
    /// As [`dial`].
    pub async fn dial(
        self: &Arc<Self>,
        tls: ClientConfig,
        destination: Uri,
    ) -> Result<TokioIo<Stream>, BoxError> {
        let route = Route::new(Arc::clone(self), tls, None);
        route.open(destination, false).await.map(TokioIo::new)
    }
}
