//! A connection to an address: direct, forwarded by a proxy, or through one.

use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use hyper::Uri;
use hyper::http::uri::Scheme;
use hyper::rt::{Read, ReadBufCursor, Write};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::connect::proxy::{SocksV5, Tunnel};
use hyper_util::client::legacy::connect::{Connected, Connection, HttpConnector};
use rustls::ClientConfig;
use tower_service::Service;

use crate::BoxError;
use crate::proxies::{Kind, Proxies, Way};

trait Io: Read + Write + Unpin + Send {}

impl<T: Read + Write + Unpin + Send> Io for T {}

/// The connection of a [`Route`].
pub struct Stream {
    io: Box<dyn Io>,
    /// A proxy reads each request and sends it on, so a request names the
    /// whole address.
    forwarded: bool,
}

impl Stream {
    fn new(io: impl Read + Write + Unpin + Send + 'static, forwarded: bool) -> Self {
        Self {
            io: Box::new(io),
            forwarded,
        }
    }
}

impl Connection for Stream {
    fn connected(&self) -> Connected {
        Connected::new().proxy(self.forwarded)
    }
}

impl Read for Stream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: ReadBufCursor<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}

impl Write for Stream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.io).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }

    fn is_write_vectored(&self) -> bool {
        self.io.is_write_vectored()
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.io).poll_write_vectored(cx, bufs)
    }
}

/// The connector under the TLS of a [`crate::Connector`].
#[derive(Clone)]
pub struct Route {
    direct: HttpConnector,
    proxies: Arc<Proxies>,
    /// For a proxy that is itself reached over TLS.
    tls: ClientConfig,
}

impl Route {
    pub(crate) fn new(proxies: Arc<Proxies>, tls: ClientConfig, limit: Option<Duration>) -> Self {
        let mut direct = HttpConnector::new();
        // TLS is laid over the connection afterwards.
        direct.enforce_http(false);
        direct.set_connect_timeout(limit);
        Self {
            direct,
            proxies,
            tls,
        }
    }

    /// To the proxy itself, over TLS when its address says `https`.
    fn to_proxy(&self) -> HttpsConnector<HttpConnector> {
        HttpsConnectorBuilder::new()
            .with_tls_config(self.tls.clone())
            .https_or_http()
            .enable_http1()
            .wrap_connector(self.direct.clone())
    }

    /// With `forward`, a proxy is given plain requests to send on, as Node
    /// does; otherwise it is asked for a tunnel.
    pub(crate) async fn open(
        mut self,
        destination: Uri,
        forward: bool,
    ) -> Result<Stream, BoxError> {
        let proxy = match self.proxies.way(&destination) {
            Way::Direct => {
                let stream = self.direct.call(destination).await?;
                return Ok(Stream::new(stream, false));
            }
            Way::Barred => return Err("the proxy setting for this address cannot be used".into()),
            Way::Through(proxy) => proxy.clone(),
        };
        if proxy.kind == Kind::Socks {
            let mut socks = SocksV5::new(proxy.address, self.direct.clone());
            if let Some((user, password)) = proxy.login {
                socks = socks.with_auth(user, password);
            }
            let stream = socks.call(destination).await?;
            return Ok(Stream::new(stream, false));
        }
        if forward && destination.scheme() == Some(&Scheme::HTTP) {
            let stream = self.to_proxy().call(proxy.address).await?;
            return Ok(Stream::new(stream, true));
        }
        let mut tunnel = Tunnel::new(proxy.address, self.to_proxy());
        if let Some(authorization) = proxy.authorization {
            tunnel = tunnel.with_auth(authorization);
        }
        let stream = tunnel.call(destination).await?;
        Ok(Stream::new(stream, false))
    }
}

impl Service<Uri> for Route {
    type Response = Stream;
    type Error = BoxError;
    type Future = Pin<Box<dyn Future<Output = Result<Stream, BoxError>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), BoxError>> {
        self.direct.poll_ready(cx).map_err(Into::into)
    }

    fn call(&mut self, destination: Uri) -> Self::Future {
        Box::pin(self.clone().open(destination, true))
    }
}
