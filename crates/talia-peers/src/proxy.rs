//! The HTTP proxy of the environment, which upstream uses only when Node is
//! told to (`NODE_USE_ENV_PROXY`, `outboundHttp.ts`). A request then goes
//! through a `CONNECT` tunnel, so a proxy sees of an `https` peer only its name
//! and port.
//!
//! A proxy that is itself reached over TLS or SOCKS is not supported: a request
//! that would take one fails rather than go around it.

use std::error::Error as StdError;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use hyper::Uri;
use hyper::http::uri::Scheme;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::client::legacy::connect::proxy::Tunnel;
pub(crate) use hyper_util::client::proxy::matcher::Matcher;
use tower_service::Service;

/// Which proxy serves which address, or `None` to reach all of them directly.
pub(crate) fn of_environment(variable: impl Fn(&str) -> Option<String>) -> Option<Matcher> {
    if variable("NODE_USE_ENV_PROXY")?.trim() != "1" {
        return None;
    }
    // As undici reads them: the lower-case name first.
    let either = |name: &str| {
        variable(name)
            .or_else(|| variable(&name.to_ascii_uppercase()))
            .filter(|value| !value.is_empty())
    };
    let http = either("http_proxy");
    let https = either("https_proxy").or_else(|| http.clone());
    if http.is_none() && https.is_none() {
        return None;
    }
    let mut proxies = Matcher::builder();
    if let Some(http) = http {
        proxies = proxies.http(http);
    }
    if let Some(https) = https {
        proxies = proxies.https(https);
    }
    Some(proxies.no(either("no_proxy").unwrap_or_default()).build())
}

type Failure = Box<dyn StdError + Send + Sync>;
type Stream = <HttpConnector as Service<Uri>>::Response;

/// Connects to an address, through its proxy if it has one.
#[derive(Clone)]
pub(crate) struct Route {
    direct: HttpConnector,
    proxies: Option<Arc<Matcher>>,
}

impl Route {
    pub(crate) fn new(proxies: Option<Arc<Matcher>>) -> Self {
        let mut direct = HttpConnector::new();
        // TLS is laid over the connection afterwards.
        direct.enforce_http(false);
        Self { direct, proxies }
    }
}

impl Service<Uri> for Route {
    type Response = Stream;
    type Error = Failure;
    type Future = Pin<Box<dyn Future<Output = Result<Stream, Failure>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Failure>> {
        self.direct.poll_ready(cx).map_err(Into::into)
    }

    fn call(&mut self, destination: Uri) -> Self::Future {
        let proxy = { self.proxies.as_ref() }.and_then(|all| all.intercept(&destination));
        let Some(proxy) = proxy else {
            let connecting = self.direct.call(destination);
            return Box::pin(async move { connecting.await.map_err(Into::into) });
        };
        if proxy.uri().scheme() != Some(&Scheme::HTTP) {
            return Box::pin(async { Err("only an http:// proxy is supported".into()) });
        }
        let mut tunnel = Tunnel::new(proxy.uri().clone(), self.direct.clone());
        if let Some(login) = proxy.basic_auth() {
            tunnel = tunnel.with_auth(login.clone());
        }
        let connecting = tunnel.call(destination);
        Box::pin(async move { connecting.await.map_err(Into::into) })
    }
}

#[cfg(test)]
#[path = "proxy_tests.rs"]
mod tests;
