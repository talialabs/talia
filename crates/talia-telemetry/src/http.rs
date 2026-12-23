//! The HTTP client of this crate.

use http_body_util::Full;
use hyper::body::Bytes;

pub(crate) type Pool = talia_net::Client<Full<Bytes>>;

/// A client that follows no redirect. Nothing if this machine has no TLS roots.
pub(crate) fn client() -> Option<Pool> {
    let connector = talia_net::connector(
        talia_tls::client_config()
            .map_err(|error| tracing::warn!(%error, "no TLS for requests"))
            .ok()?,
    );
    Some(talia_net::client(connector))
}
