//! The connections made to a user's MCP servers, and where they may go.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use http_body_util::Full;
use hyper::body::{Bytes, Incoming};
use hyper::{Method, Request, Response};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use talia_prims::{Clock, timeout};
use url::{Host, Url};

/// How long a server has to answer before it counts as gone.
const REACH_WAIT: Duration = Duration::from_secs(10);

/// `parseCredentialDestination`: HTTPS anywhere, plain HTTP only to this
/// machine, and never with a user in the URL.
pub(crate) fn destination(text: &str) -> Option<Url> {
    let url = Url::parse(text).ok()?;
    if !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let loopback = match url.host()? {
        Host::Domain(host) => host == "localhost" || host.ends_with(".localhost"),
        Host::Ipv4(address) => address.octets()[0] == 127,
        Host::Ipv6(address) => address.is_loopback(),
    };
    match url.scheme() {
        "https" => Some(url),
        "http" if loopback => Some(url),
        _ => None,
    }
}

/// Whether a server answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reach {
    Answered,
    Unreachable,
    /// Its certificate chain is not trusted here.
    UntrustedCertificate,
}

type Pool = Client<HttpsConnector<HttpConnector>, Full<Bytes>>;

/// The client, made when first needed. It follows no redirects.
#[derive(Default)]
pub(crate) struct Outbound(OnceLock<Option<Pool>>);

#[allow(
    deprecated,
    reason = "ring: aws-lc-rs is a C library that takes minutes to build"
)]
fn connect() -> Option<Pool> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let connector = HttpsConnectorBuilder::new()
        .with_provider_and_native_roots(provider)
        .map_err(|error| tracing::warn!(%error, "no TLS for MCP servers"))
        .ok()?
        .https_or_http()
        .enable_http1()
        .build();
    Some(Client::builder(TokioExecutor::new()).build(connector))
}

impl Outbound {
    /// A plain GET. The caller bounds how long it takes and how much it reads.
    pub(crate) async fn get(&self, url: &Url) -> Option<Response<Incoming>> {
        let pool = self.0.get_or_init(connect).as_ref()?;
        let request = Request::builder().uri(url.as_str()).body(Full::default());
        pool.request(request.ok()?).await.ok()
    }

    /// A request as the caller made it. No redirect is followed.
    pub(crate) async fn send(&self, request: Request<Full<Bytes>>) -> Option<Response<Incoming>> {
        let pool = self.0.get_or_init(connect).as_ref()?;
        pool.request(request).await.ok()
    }

    /// Asks `url` for its headers only, without any of the server's: a GET
    /// may open a stream of events. Any answer, a refusal too, counts.
    pub(crate) async fn reach(&self, url: &Url, clock: &dyn Clock) -> Reach {
        let Some(pool) = self.0.get_or_init(connect).as_ref() else {
            return Reach::Unreachable;
        };
        let request = Request::builder()
            .method(Method::HEAD)
            .uri(url.as_str())
            .body(Full::default());
        let Ok(request) = request else {
            return Reach::Unreachable;
        };
        match timeout(clock, REACH_WAIT, pool.request(request)).await {
            Some(Ok(_)) => Reach::Answered,
            Some(Err(error)) if untrusted(&error) => Reach::UntrustedCertificate,
            _ => Reach::Unreachable,
        }
    }
}

/// Whether the chain could not be followed to a root this machine trusts, or
/// is one certificate that signed itself.
fn untrusted(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut cause = Some(error);
    while let Some(error) = cause {
        // An I/O error keeps what it wraps out of its chain of sources.
        let wrapped = error
            .downcast_ref::<std::io::Error>()
            .and_then(std::io::Error::get_ref)
            .map_or(error, |inner| inner as &(dyn std::error::Error + 'static));
        if let Some(rustls::Error::InvalidCertificate(reason)) = wrapped.downcast_ref() {
            return match reason {
                rustls::CertificateError::UnknownIssuer => true,
                rustls::CertificateError::Other(other) => {
                    other.0.to_string().contains("CaUsedAsEndEntity")
                }
                _ => false,
            };
        }
        cause = error.source();
    }
    false
}

#[cfg(test)]
mod tests {
    use talia_prims::ManualClock;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    use super::*;

    #[tokio::test]
    async fn a_server_is_asked_for_its_headers_only() -> std::io::Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await?;
            let mut request = vec![0; 1024];
            let read = socket.read(&mut request).await?;
            request.truncate(read);
            // A refusal is an answer, and a redirect is not followed.
            let answer = "HTTP/1.1 302 Found\r\nlocation: http://127.0.0.1:1/\r\n\
                          content-length: 0\r\n\r\n";
            socket.write_all(answer.as_bytes()).await?;
            std::io::Result::Ok(String::from_utf8_lossy(&request).into_owned())
        });
        let clock = ManualClock::default();
        let outbound = Outbound::default();
        let url = destination(&format!("http://127.0.0.1:{port}/mcp")).expect("loopback");
        assert_eq!(outbound.reach(&url, &clock).await, Reach::Answered);
        let request = server.await.expect("the server ran")?;
        assert!(request.starts_with("HEAD /mcp HTTP/1.1\r\n"), "{request}");

        let gone = destination("http://127.0.0.1:1/mcp").expect("loopback");
        assert_eq!(outbound.reach(&gone, &clock).await, Reach::Unreachable);
        Ok(())
    }

    #[test]
    fn a_credential_goes_over_https_or_to_this_machine() {
        for url in [
            "https://mcp.example.com/mcp",
            "http://localhost:3000",
            "http://a.localhost/x",
            "http://127.0.0.1:1",
            "http://127.1/",
            "http://[::1]:8/",
        ] {
            assert!(destination(url).is_some(), "{url}");
        }
        for url in [
            "http://mcp.example.com",
            "http://10.0.0.1",
            "http://localhost.example.com",
            "https://user@mcp.example.com",
            "https://user:pass@mcp.example.com",
            "ftp://localhost",
            "not a url",
        ] {
            assert!(destination(url).is_none(), "{url}");
        }
    }
}
