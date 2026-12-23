//! A client that goes straight to the server asked, never through a proxy,
//! and takes the addresses of a name from its caller. For requests that may
//! only reach an address the caller has checked: what a proxy resolves, nobody
//! here sees.

use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use hyper::body::Body;
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::client::legacy::connect::dns::Name;
use hyper_util::rt::TokioExecutor;
use rustls::ClientConfig;
use tower_service::Service;

use crate::{Client, Proxies};

type Found = Pin<Box<dyn Future<Output = io::Result<Vec<IpAddr>>> + Send>>;

/// The addresses of a host name. An error stops the connection.
pub type Lookup = Arc<dyn Fn(String) -> Found + Send + Sync>;

#[derive(Clone)]
pub struct Resolver(Lookup);

impl Service<Name> for Resolver {
    type Response = std::vec::IntoIter<SocketAddr>;
    type Error = io::Error;
    type Future = Pin<Box<dyn Future<Output = io::Result<Self::Response>> + Send>>;

    fn poll_ready(&mut self, _context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, name: Name) -> Self::Future {
        let found = (self.0)(name.as_str().to_owned());
        Box::pin(async move {
            // The connector puts the port of the address asked.
            let found = found.await?.into_iter().map(|ip| SocketAddr::new(ip, 0));
            Ok(found.collect::<Vec<_>>().into_iter())
        })
    }
}

/// The connector of [`direct_client`].
pub type Direct = HttpsConnector<HttpConnector<Resolver>>;

/// An HTTP/1.1 client for `http://` and `https://` that keeps no connection
/// open, so that each request looks its host up again. A host that is an
/// address is connected to without `lookup`: the caller checks it.
#[must_use]
pub fn direct_client<B>(tls: ClientConfig, lookup: Lookup) -> Client<B, Direct>
where
    B: Body + Send,
    B::Data: Send,
{
    let mut tcp = HttpConnector::new_with_resolver(Resolver(lookup));
    // TLS is laid over the connection afterwards.
    tcp.enforce_http(false);
    let connector = HttpsConnectorBuilder::new()
        .with_tls_config(tls)
        .https_or_http()
        .enable_http1()
        .wrap_connector(tcp);
    let mut builder = legacy::Client::builder(TokioExecutor::new());
    builder.pool_max_idle_per_host(0);
    Arc::new(Proxies::default()).client(&builder, connector)
}
