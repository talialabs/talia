//! The connection under a plain request and under the socket: TCP, with TLS for `https`.
//!
//! A certificate is checked by the system's own rules against the system's certificates (on a Mac
//! the Security framework, elsewhere the distribution's certificate files). There is no way to
//! switch the check off.

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::pin;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::ServerCertVerifier;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{CertificateError, ClientConfig, RootCertStore};
use rustls_platform_verifier::Verifier;
use socket2::{SockRef, TcpKeepalive};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpStream, lookup_host};
use tokio_rustls::TlsConnector;
use url::Url;

/// An open connection, encrypted or not.
pub(crate) trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}

impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

/// Where distributions keep the certificates they trust: Debian, Fedora, openSUSE, Arch and Alpine.
const BUNDLES: [&str; 4] = [
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/pki/tls/certs/ca-bundle.crt",
    "/etc/ssl/ca-bundle.pem",
    "/etc/ssl/cert.pem",
];

/// The certificates a server's certificate may lead back to: the system's, and in a test its own.
#[derive(Clone, Default)]
pub struct Trust {
    also: Vec<CertificateDer<'static>>,
    /// Only the files of [`BUNDLES`], whatever the environment says.
    fixed: bool,
    /// What is not encrypted goes over Tailscale, which encrypts it, or nowhere.
    over_tailscale: bool,
    /// Made once: reading the system's certificates takes a moment.
    made: Arc<OnceLock<Arc<ClientConfig>>>,
    /// Where these names and numbers lead in a test.
    #[cfg(test)]
    leads: Vec<(String, SocketAddr)>,
    /// What counts in a test as one of Tailscale's numbers as well.
    #[cfg(test)]
    counts: Vec<IpAddr>,
}

/// Whether Tailscale gives this number to its devices (`100.64.0.0/10`, which others use as well, and
/// its own `fd7a:115c:a1e0::/48`).
pub(crate) fn is_tailscales(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            a == 100 && b & 0xc0 == 64
        }
        IpAddr::V6(ip) => matches!(ip.segments(), [0xfd7a, 0x115c, 0xa1e0, ..]),
    }
}

impl Trust {
    /// `names` lead there, and Tailscale is on when `tailscale` has the numbers of both ends.
    #[cfg(test)]
    pub(crate) fn leading(names: &[&str], there: SocketAddr, tailscale: &[IpAddr]) -> Self {
        Self {
            leads: { names.iter() }
                .map(|name| ((*name).to_owned(), there))
                .collect(),
            counts: tailscale.to_vec(),
            ..Self::default()
        }
    }

    /// The same for an address that is encrypted by Tailscale alone.
    pub(crate) fn over_tailscale(&self) -> Self {
        Self {
            over_tailscale: true,
            ..self.clone()
        }
    }

    fn is_tailscales(&self, ip: IpAddr) -> bool {
        #[cfg(test)]
        if self.counts.contains(&ip) {
            return true;
        }
        is_tailscales(ip)
    }

    async fn addresses(&self, host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
        #[cfg(test)]
        if let Some((_, there)) = self.leads.iter().find(|(name, _)| name == host) {
            return Ok(vec![*there]);
        }
        Ok(lookup_host((host, port)).await?.collect())
    }

    /// The system's certificates and this one (DER), which a test has made.
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn also(certificate: Vec<u8>) -> Self {
        Self {
            also: vec![certificate.into()],
            ..Self::default()
        }
    }

    /// The system's certificates from where the system has them. Else `SSL_CERT_FILE` and
    /// `SSL_CERT_DIR` name others on Linux; a Mac asks no variable.
    #[must_use]
    pub fn of_the_system() -> Self {
        Self {
            fixed: true,
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub(crate) fn is_of_the_system(&self) -> bool {
        self.fixed && self.also.is_empty()
    }

    fn verifier(&self, provider: Arc<CryptoProvider>) -> io::Result<Arc<dyn ServerCertVerifier>> {
        if self.fixed && cfg!(target_os = "linux") {
            let mut roots = RootCertStore::empty();
            let bundle =
                { BUNDLES.iter() }.find_map(|file| CertificateDer::pem_file_iter(file).ok());
            roots.add_parsable_certificates(bundle.into_iter().flatten().flatten());
            let verifier = WebPkiServerVerifier::builder_with_provider(roots.into(), provider);
            return Ok(verifier.build().map_err(io::Error::other)?);
        }
        let verifier = if self.also.is_empty() {
            Verifier::new(provider)
        } else {
            Verifier::new_with_extra_roots(self.also.clone(), provider)
        };
        Ok(Arc::new(verifier.map_err(io::Error::other)?))
    }

    #[expect(deprecated, reason = "ring has no post-quantum algorithms")]
    fn config(&self) -> io::Result<Arc<ClientConfig>> {
        if let Some(made) = self.made.get() {
            return Ok(Arc::clone(made));
        }
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let verifier = self.verifier(Arc::clone(&provider))?;
        let builder = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(io::Error::other)?;
        let mut config = builder
            .dangerous()
            .with_custom_certificate_verifier(verifier)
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
    let mut addresses = trust.addresses(&host, port).await?;
    let over_tailscale = trust.over_tailscale && !encrypted;
    let not_over_it = || {
        let words = "It is not reached over Tailscale now.";
        io::Error::new(io::ErrorKind::PermissionDenied, words)
    };
    if over_tailscale {
        addresses.retain(|one| trust.is_tailscales(one.ip()));
        if addresses.is_empty() {
            return Err(not_over_it());
        }
    }
    let socket = connect(&addresses, TcpStream::connect).await?;
    // While Tailscale is off, somebody else in the network may have the machine's number. What goes
    // over Tailscale comes from a number of its own.
    if over_tailscale && !trust.is_tailscales(socket.local_addr()?.ip()) {
        return Err(not_over_it());
    }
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

/// How long the first address is alone with its family before the other family is tried beside
/// it, as a browser does.
const HEAD_START: Duration = Duration::from_millis(250);

/// The first connection made to any of `addresses`. Those of the first one's family are tried in
/// turn; those of the other begin after [`HEAD_START`], or as soon as the first family has failed,
/// so that an address which answers nothing does not use up the caller's time.
async fn connect<T, F>(addresses: &[SocketAddr], dial: impl Fn(SocketAddr) -> F) -> io::Result<T>
where
    F: Future<Output = io::Result<T>>,
{
    let v4 = addresses.first().is_some_and(SocketAddr::is_ipv4);
    let (ours, others): (Vec<SocketAddr>, Vec<SocketAddr>) =
        addresses.iter().partition(|one| one.is_ipv4() == v4);
    let mut ours = pin!(in_turn(&ours, &dial));
    if others.is_empty() {
        return ours.await;
    }
    match tokio::time::timeout(HEAD_START, &mut ours).await {
        Ok(Ok(made)) => return Ok(made),
        Ok(Err(error)) => return in_turn(&others, &dial).await.map_err(|_| error),
        Err(_) => {}
    }
    let mut others = pin!(in_turn(&others, &dial));
    tokio::select! {
        made = &mut ours => match made {
            Ok(made) => Ok(made),
            Err(error) => others.await.map_err(|_| error),
        },
        made = &mut others => match made {
            Ok(made) => Ok(made),
            Err(_) => ours.await,
        },
    }
}

/// One address after the other; the last failure when none answers.
async fn in_turn<T, F>(addresses: &[SocketAddr], dial: &impl Fn(SocketAddr) -> F) -> io::Result<T>
where
    F: Future<Output = io::Result<T>>,
{
    let mut failed = io::Error::new(io::ErrorKind::NotFound, "The name has no address.");
    for address in addresses {
        match dial(*address).await {
            Ok(made) => return Ok(made),
            Err(error) => failed = error,
        }
    }
    Err(failed)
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

#[cfg(test)]
mod tests {
    use std::future::pending;

    use tokio::time::{Instant, timeout};

    use super::*;

    fn addresses() -> [SocketAddr; 2] {
        [
            (std::net::Ipv6Addr::LOCALHOST, 1).into(),
            (std::net::Ipv4Addr::LOCALHOST, 1).into(),
        ]
    }

    /// Without a certificate in them there is an error.
    #[test]
    fn the_systems_certificates_are_found_where_they_are() {
        assert!(Trust::of_the_system().config().is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn an_address_that_answers_nothing_does_not_hold_up_the_other_family() {
        let started = Instant::now();
        let dial = async |address: SocketAddr| {
            if address.is_ipv6() {
                pending::<()>().await;
            }
            Ok(address)
        };
        let made = timeout(Duration::from_secs(15), connect(&addresses(), dial)).await;
        let made = made.expect("in time").expect("a connection");
        assert!(made.is_ipv4());
        assert_eq!(started.elapsed(), HEAD_START);
    }

    #[test]
    fn tailscales_numbers_are_known() {
        for one in ["100.64.0.1", "100.127.255.254", "fd7a:115c:a1e0::1"] {
            assert!(is_tailscales(one.parse().expect("a number")), "{one}");
        }
        for one in ["100.63.0.1", "100.128.0.1", "192.168.1.1", "fd7a:115c::1"] {
            assert!(!is_tailscales(one.parse().expect("a number")), "{one}");
        }
    }

    /// The name is one of Tailscale's, and what the network says it is lies at home.
    #[tokio::test]
    async fn a_name_that_leads_elsewhere_is_not_even_called() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await;
        let listener = listener.expect("a port");
        let there = listener.local_addr().expect("an address");
        let name = "desk.tail1234.ts.net";
        let url = Url::parse(&format!("http://{name}:3773")).expect("an address");
        let trust = Trust::leading(&[name], there, &[]);
        let refused = open(&url, &trust.over_tailscale()).await.err();
        let refused = refused.expect("nothing there is encrypted");
        assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
        // Whoever would have been called first is this one.
        assert!(open(&url, &trust).await.is_ok());
        let (_, first) = listener.accept().await.expect("a call");
        let trust = Trust::leading(&[name], there, &[there.ip()]);
        assert!(open(&url, &trust.over_tailscale()).await.is_ok());
        let (_, second) = listener.accept().await.expect("a call");
        assert_ne!(first, second);
        let more = timeout(Duration::from_millis(1), listener.accept()).await;
        assert!(more.is_err(), "nobody else called");
    }

    /// The number is one of Tailscale's, and this computer has none: Tailscale is off, and somebody
    /// in this network took it.
    #[tokio::test]
    async fn without_a_number_of_its_own_it_is_not_over_tailscale() {
        let listener = tokio::net::TcpListener::bind("0.0.0.0:0").await;
        let listener = listener.expect("a port");
        let port = listener.local_addr().expect("an address").port();
        let other: IpAddr = [127, 0, 0, 2].into();
        let there = SocketAddr::new(other, port);
        let url = Url::parse("http://100.80.1.2:3773").expect("an address");
        let trust = Trust::leading(&["100.80.1.2"], there, &[other]).over_tailscale();
        assert!(open(&url, &trust).await.is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn a_family_that_fails_gives_way_at_once() {
        let started = Instant::now();
        let dial = async |address: SocketAddr| {
            if address.is_ipv6() {
                return Err(io::ErrorKind::NetworkUnreachable.into());
            }
            Ok(address)
        };
        let made = connect(&addresses(), dial).await.expect("a connection");
        assert!(made.is_ipv4());
        assert_eq!(started.elapsed(), Duration::ZERO);
    }
}
