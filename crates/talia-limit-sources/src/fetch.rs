//! One request to an address a person typed into the settings. The key that
//! goes with a source is sent to that source's address only, no redirect is
//! followed, and neither is ever logged.

use std::error::Error;
use std::io;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use http_body_util::{BodyExt as _, Full, Limited};
use hyper::body::Bytes;
use hyper::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use hyper::{Method, Request};
use hyper_rustls::builderstates::WantsSchemes;
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use rustls::crypto::CryptoProvider;
use talia_prims::{Clock, timeout};
use url::Url;

type Pool = Client<HttpsConnector<HttpConnector>, Full<Bytes>>;

/// Why there is no answer. Nothing of what was answered is kept: a hub's
/// answers can hold credentials.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    Timeout,
    /// The status of an answer that is not a success.
    Status(u16),
    /// Node's name for why the connection failed.
    Code(&'static str),
    Other,
}

pub(crate) struct Ask<'a> {
    pub url: &'a Url,
    /// Sent as a bearer token, unless empty.
    pub key: &'a str,
    /// What is posted; without one it is a `GET`.
    pub body: Option<String>,
    pub limit: Duration,
    pub most_bytes: usize,
}

#[derive(Default)]
pub(crate) struct Http(OnceLock<Option<Pool>>);

#[allow(
    deprecated,
    reason = "ring: aws-lc-rs is a C library that takes minutes to build"
)]
fn connect() -> Option<Pool> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let native = HttpsConnectorBuilder::new().with_provider_and_native_roots(Arc::clone(&provider));
    pool(native, provider)
}

/// On a machine with no certificates of its own `http://` still works, and
/// `https://` finds nothing to trust.
fn pool(
    native: io::Result<HttpsConnectorBuilder<WantsSchemes>>,
    provider: Arc<CryptoProvider>,
) -> Option<Pool> {
    let builder = match native {
        Ok(builder) => builder,
        Err(error) => {
            tracing::warn!(%error, "no certificates to trust for the usage limit sources");
            let config = rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .ok()?
                .with_root_certificates(rustls::RootCertStore::empty())
                .with_no_client_auth();
            HttpsConnectorBuilder::new().with_tls_config(config)
        }
    };
    let connector = builder.https_or_http().enable_http1().build();
    Some(Client::builder(TokioExecutor::new()).build(connector))
}

/// The code Node gives the same failure.
fn code_of(error: &(dyn Error + 'static)) -> Option<&'static str> {
    let mut cause = Some(error);
    while let Some(error) = cause {
        if error.to_string() == "dns error" {
            return Some("ENOTFOUND");
        }
        if let Some(error) = error.downcast_ref::<io::Error>() {
            // The connector wraps the handshake's `io::Error` in one of its own,
            // which `source` does not give.
            let mut inner = error.get_ref();
            while let Some(wrapped) = inner.and_then(|it| it.downcast_ref::<io::Error>()) {
                inner = wrapped.get_ref();
            }
            let tls = inner.and_then(|inner| inner.downcast_ref());
            if let Some(rustls::Error::InvalidCertificate(why)) = tls {
                use rustls::CertificateError as Why;
                return Some(match why {
                    Why::UnknownIssuer => "UNABLE_TO_VERIFY_LEAF_SIGNATURE",
                    Why::Expired | Why::ExpiredContext { .. } => "CERT_HAS_EXPIRED",
                    Why::NotValidForName | Why::NotValidForNameContext { .. } => {
                        "ERR_TLS_CERT_ALTNAME_INVALID"
                    }
                    _ => return None,
                });
            }
            let code = match error.kind() {
                io::ErrorKind::ConnectionRefused => Some("ECONNREFUSED"),
                io::ErrorKind::ConnectionReset => Some("ECONNRESET"),
                io::ErrorKind::TimedOut => Some("ETIMEDOUT"),
                io::ErrorKind::HostUnreachable => Some("EHOSTUNREACH"),
                io::ErrorKind::NetworkUnreachable => Some("ENETUNREACH"),
                _ => None,
            };
            if code.is_some() {
                return code;
            }
        }
        cause = error.source();
    }
    None
}

impl Http {
    /// The body of a successful answer.
    pub(crate) async fn send(&self, clock: &dyn Clock, ask: Ask<'_>) -> Result<Bytes, Failure> {
        // `fetch` refuses an address with a password in it.
        if !ask.url.username().is_empty() || ask.url.password().is_some() {
            return Err(Failure::Other);
        }
        let pool = self.0.get_or_init(connect).as_ref().ok_or(Failure::Other)?;
        let method = match ask.body {
            Some(_) => Method::POST,
            None => Method::GET,
        };
        let mut request = Request::builder()
            .method(method)
            .uri(ask.url.as_str())
            .header(ACCEPT, "application/json");
        if !ask.key.is_empty() {
            request = request.header(AUTHORIZATION, format!("Bearer {}", ask.key));
        }
        if ask.body.is_some() {
            request = request.header(CONTENT_TYPE, "application/json");
        }
        let body = Full::new(Bytes::from(ask.body.unwrap_or_default()));
        let request = request.body(body).map_err(|_| Failure::Other)?;
        let answer = async {
            let response = pool
                .request(request)
                .await
                .map_err(|error| code_of(&error).map_or(Failure::Other, Failure::Code))?;
            let status = response.status();
            // Following a redirect could take the key elsewhere.
            if status.is_redirection() {
                return Err(Failure::Other);
            }
            if !status.is_success() {
                return Err(Failure::Status(status.as_u16()));
            }
            let body = Limited::new(response.into_body(), ask.most_bytes);
            let body = body.collect().await.map_err(|_| Failure::Other)?;
            Ok(body.to_bytes())
        };
        timeout(clock, ask.limit, answer)
            .await
            .unwrap_or(Err(Failure::Timeout))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[tokio::test]
    #[allow(deprecated, reason = "as `connect` does")]
    async fn without_the_system_s_certificates_plain_addresses_are_still_asked() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = socket.read(&mut [0; 1024]).await.unwrap();
            let answer = b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok";
            socket.write_all(answer).await.unwrap();
        });
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let none = io::Error::other("no native root CA certificates found");
        let pool = pool(Err(none), provider).unwrap();
        let request = Request::get(format!("http://{address}/"));
        let request = request.body(Full::new(Bytes::new())).unwrap();
        let response = pool.request(request).await.unwrap();
        assert!(response.status().is_success());
    }
}
