//! The connection under a plain request and under the socket: TCP, with TLS for `https`.
//!
//! A certificate is checked by the system's own rules against the system's certificates (on a Mac
//! the Security framework, elsewhere the distribution's certificate files). There is no way to
//! switch the check off.

use std::io;
use std::sync::{Arc, OnceLock};

use rustls::ClientConfig;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls_platform_verifier::Verifier;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use url::Url;

/// An open connection, encrypted or not.
pub(crate) trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}

impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

/// The certificates a server's certificate may lead back to: the system's, and in a test its own.
#[derive(Clone, Default)]
pub struct Trust {
    also: Vec<CertificateDer<'static>>,
    /// Made once: reading the system's certificates takes a moment.
    made: Arc<OnceLock<Arc<ClientConfig>>>,
}

impl Trust {
    /// The system's certificates and this one (DER), which a test has made.
    #[must_use]
    pub fn also(certificate: Vec<u8>) -> Self {
        Self {
            also: vec![certificate.into()],
            made: Arc::default(),
        }
    }

    fn config(&self) -> io::Result<Arc<ClientConfig>> {
        if let Some(made) = self.made.get() {
            return Ok(Arc::clone(made));
        }
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let verifier = if self.also.is_empty() {
            Verifier::new(Arc::clone(&provider))
        } else {
            Verifier::new_with_extra_roots(self.also.clone(), Arc::clone(&provider))
        };
        let builder = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(io::Error::other)?;
        let mut config = builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(verifier.map_err(io::Error::other)?))
            .with_no_client_auth();
        // The socket is opened by an upgrade, which only this version has.
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Arc::clone(self.made.get_or_init(|| Arc::new(config))))
    }
}

/// Connects to the host and port of an `http`, `https`, `ws` or `wss` address.
pub(crate) async fn open(url: &Url, trust: &Trust) -> io::Result<Box<dyn Stream>> {
    let encrypted = match url.scheme() {
        "https" | "wss" => true,
        "http" | "ws" => false,
        _ => return Err(io::ErrorKind::Unsupported.into()),
    };
    let host = url.host_str().unwrap_or_default();
    // An IPv6 address has brackets in a URL and none anywhere else.
    let host = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_owned();
    let port = url.port_or_known_default().unwrap_or(80);
    let socket = TcpStream::connect((host.as_str(), port)).await?;
    if !encrypted {
        return Ok(Box::new(socket));
    }
    let name = ServerName::try_from(host).map_err(io::Error::other)?;
    let connector = TlsConnector::from(trust.config()?);
    Ok(Box::new(connector.connect(name, socket).await?))
}
