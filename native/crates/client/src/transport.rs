//! The connection under a plain request and under the socket: TCP, with TLS for `https`.
//!
//! A certificate is checked by the system's own rules against the system's certificates (on a Mac
//! the Security framework, elsewhere the distribution's certificate files). There is no way to
//! switch the check off.

use std::io;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{CertificateError, ClientConfig};
use rustls_platform_verifier::Verifier;
use socket2::{SockRef, TcpKeepalive};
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
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn also(certificate: Vec<u8>) -> Self {
        Self {
            also: vec![certificate.into()],
            made: Arc::default(),
        }
    }

    #[expect(deprecated, reason = "ring has no post-quantum algorithms")]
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

/// A connection with nothing on it is probed after this long, so that one that is dead (the network
/// changed, the other side is gone) ends in about a minute, not when the longest wait for an answer
/// does.
const IDLE: Duration = Duration::from_secs(30);
const PROBE_EVERY: Duration = Duration::from_secs(10);
const PROBES: u32 = 3;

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
    let alive = TcpKeepalive::new()
        .with_time(IDLE)
        .with_interval(PROBE_EVERY)
        .with_retries(PROBES);
    // Without it the connection works; only a dead one is noticed later.
    let _ = SockRef::from(&socket).set_tcp_keepalive(&alive);
    if !encrypted {
        return Ok(Box::new(socket));
    }
    let name = ServerName::try_from(host).map_err(io::Error::other)?;
    let connector = TlsConnector::from(trust.config()?);
    let secured = connector.connect(name, socket).await.map_err(in_words)?;
    Ok(Box::new(secured))
}

/// `errSecCertificateExpired`, at the end of the system's sentence.
const EXPIRED_ON_MACOS: &str = "-67818";

/// Why a handshake failed, as a sentence somebody can act on.
fn in_words(error: io::Error) -> io::Error {
    let Some(failure) = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>())
    else {
        return error;
    };
    let words = match failure {
        rustls::Error::InvalidCertificate(certificate) => match certificate {
            CertificateError::UnknownIssuer => {
                "Its certificate is signed by nobody this computer trusts."
            }
            CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. } => {
                "Its certificate is for another name than the one in the address."
            }
            CertificateError::Expired | CertificateError::ExpiredContext { .. } => {
                "Its certificate has expired, or this computer's clock is wrong."
            }
            CertificateError::NotValidYet | CertificateError::NotValidYetContext { .. } => {
                "Its certificate is not valid yet, or this computer's clock is wrong."
            }
            // The system's own words, which macOS uses for most reasons.
            CertificateError::Other(said) if said.to_string().contains(EXPIRED_ON_MACOS) => {
                "Its certificate has expired, or this computer's clock is wrong."
            }
            CertificateError::Other(said) => {
                let words = format!("Its certificate is not accepted: {said}.");
                return io::Error::new(error.kind(), words);
            }
            other => {
                return io::Error::new(
                    error.kind(),
                    format!("Its certificate is not accepted ({other:?})."),
                );
            }
        },
        rustls::Error::InvalidMessage(_) => {
            "It does not speak TLS there. The address may have to start with http://."
        }
        _ => return error,
    };
    io::Error::new(error.kind(), words)
}
