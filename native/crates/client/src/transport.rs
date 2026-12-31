//! The connection under a plain request and under the socket: TCP, with TLS for `https`.
//!
//! A certificate is checked by the system's own rules against the system's certificates (on a Mac
//! the Security framework, elsewhere the distribution's certificate files). There is no way to
//! switch the check off.

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll};
use std::time::Duration;

use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::ServerCertVerifier;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{CertificateError, ClientConfig, RootCertStore};
use rustls_platform_verifier::Verifier;
use socket2::{SockRef, TcpKeepalive};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpStream, lookup_host};
use tokio_rustls::TlsConnector;
use url::Url;

use crate::internet::Internet;

/// An open connection, encrypted or not.
pub(crate) trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}

impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

/// Has a connection thrown away with what the system still holds of it, once it is let go of. Closed
/// as usual, all that was written goes on to the other end, however much later that hears again.
#[derive(Clone, Debug, Default)]
pub(crate) struct Cut(Arc<AtomicBool>);

impl Cut {
    pub(crate) fn cut(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub(crate) fn is_cut(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// A connection that ends as its [`Cut`] says.
struct Line {
    socket: TcpStream,
    cut: Cut,
}

impl Drop for Line {
    fn drop(&mut self) {
        if self.cut.is_cut() {
            // Else it is closed as usual.
            let _ = SockRef::from(&self.socket).set_linger(Some(Duration::ZERO));
        }
    }
}

impl AsyncRead for Line {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        into: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_read(context, into)
    }
}

impl AsyncWrite for Line {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.socket).poll_write(context, bytes)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.socket).poll_write_vectored(context, bytes)
    }

    fn is_write_vectored(&self) -> bool {
        self.socket.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_flush(context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_shutdown(context)
    }
}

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
    /// It goes over this, or nowhere.
    over: Option<Over>,
    /// Made once: reading the system's certificates takes a moment.
    made: Arc<OnceLock<Arc<ClientConfig>>>,
    /// Where these names and numbers lead in a test.
    #[cfg(test)]
    leads: Arc<std::sync::Mutex<std::collections::HashMap<String, Vec<SocketAddr>>>>,
    /// What counts in a test as one of Tailscale's numbers as well.
    #[cfg(test)]
    counts: Vec<IpAddr>,
    /// Encrypted addresses are called as if they were not: the tests have no certificate.
    #[cfg(test)]
    pub(crate) bare: bool,
}

/// Over what a connection really goes, by the numbers of its ends and not by a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Over {
    /// It encrypts what goes over it.
    Tailscale,
    /// The network this computer is in.
    Home,
    /// Anything that has none of Tailscale's numbers.
    Other,
}

/// Whether a network at home gives this number to its devices, or they to themselves: it leads
/// nowhere outside.
pub(crate) fn is_at_home(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        // The tests have two numbers of this computer, and this one stands for a machine at home.
        #[cfg(any(test, feature = "testing"))]
        IpAddr::V4(ip) if ip.is_unspecified() => true,
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local(),
        IpAddr::V6(ip) => ip.is_unique_local() || ip.is_unicast_link_local(),
    }
}

/// Whether Tailscale gives this number to its devices (`100.64.0.0/10`, which others use as well, and
/// its own `fd7a:115c:a1e0::/48`). Not those that stand for a device behind a subnet router
/// (`fd7a:115c:a1e0:b1a::/64`, "4via6"): Tailscale ends at the router, and the network behind it is as
/// one at home.
pub(crate) fn is_tailscales(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            a == 100 && b & 0xc0 == 64
        }
        IpAddr::V6(ip) => {
            let all = ip.segments();
            all.starts_with(&[0xfd7a, 0x115c, 0xa1e0]) && all[3] != 0x0b1a
        }
    }
}

/// A number that this computer has.
struct Held {
    interface: String,
    /// There is one other end and no network around it.
    is_point_to_point: bool,
    ip: IpAddr,
}

/// All of them. None that cannot be read.
fn held() -> Vec<Held> {
    #[cfg(unix)]
    {
        use nix::net::if_::InterfaceFlags;
        let all = nix::ifaddrs::getifaddrs().into_iter().flatten();
        all.filter_map(|one| {
            let address = one.address?;
            let v4 = address.as_sockaddr_in().map(|at| IpAddr::from(at.ip()));
            let v6 = || address.as_sockaddr_in6().map(|at| IpAddr::from(at.ip()));
            Some(Held {
                ip: v4.or_else(v6)?,
                is_point_to_point: one.flags.contains(InterfaceFlags::IFF_POINTOPOINT),
                interface: one.interface_name,
            })
        })
        .collect()
    }
    #[cfg(not(unix))]
    Vec::new()
}

/// Whether this computer has a number in some network. The system can say that there is none, which
/// goes by the way to the internet, while a network without one still leads to machines at home.
#[must_use]
pub fn is_in_a_network() -> bool {
    held().iter().any(|one| {
        let ip = one.ip.to_canonical();
        let is_own = match ip {
            IpAddr::V4(ip) => ip.is_link_local(),
            IpAddr::V6(ip) => ip.is_unicast_link_local(),
        };
        !(ip.is_loopback() || is_own || one.is_point_to_point)
    })
}

/// Tailscale's interface, when this number of this computer is the one that Tailscale gave it. Any
/// network can give out numbers of these ranges, and other VPNs do; none can make an interface that
/// leads to one other end alone and has Tailscale's name, or its IPv6 number beside (on a Mac the
/// name says nothing). Upstream tells them apart so too (`isTailscaleInterface` in
/// `DirectEndpoints.ts`). None when another interface has the number as well.
fn tailscales_interface(ip: IpAddr, held: &[Held]) -> Option<&str> {
    let ip = ip.to_canonical();
    let is_its = |interface: &str| {
        let name = interface.to_ascii_lowercase();
        let mut beside = held.iter().filter(|one| one.interface == interface);
        name.starts_with("tailscale") || beside.any(|one| one.ip.is_ipv6() && is_tailscales(one.ip))
    };
    let mut having = held.iter().filter(|one| one.ip == ip);
    let first = having.clone().next()?;
    let are_its = having.all(|one| one.is_point_to_point && is_its(&one.interface));
    (is_tailscales(ip) && are_its).then_some(first.interface.as_str())
}

/// From now on the connection sends over this interface or not at all. The system picks the way anew
/// for each packet and may change it: over IPv6 a connection with Tailscale's number at our end can
/// leave by an ordinary interface, from its beginning or once Tailscale goes off.
#[cfg(target_os = "linux")]
fn hold_to(interface: &str, socket: &TcpStream) -> io::Result<()> {
    SockRef::from(socket).bind_device(Some(interface.as_bytes()))
}

impl Trust {
    /// `names` lead there, and Tailscale is on when `tailscale` has the numbers of both ends.
    #[cfg(test)]
    pub(crate) fn leading(names: &[&str], there: SocketAddr, tailscale: &[IpAddr]) -> Self {
        let trust = Self {
            counts: tailscale.to_vec(),
            ..Self::default()
        };
        for name in names {
            trust.lead(name, &[there]);
        }
        trust
    }

    /// The name leads there from now on; to nothing: looking it up does not end.
    #[cfg(test)]
    pub(crate) fn lead(&self, name: &str, there: &[SocketAddr]) {
        let mut leads = self.leads.lock().expect("the names");
        leads.insert(name.to_owned(), there.to_vec());
    }

    /// The same for an address where all goes over this alone, encrypted or not.
    pub(crate) fn over(&self, over: Over) -> Self {
        Self {
            over: Some(over),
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

    /// Tailscale's interface, when a connection with this number at our end is one over Tailscale.
    fn tailscales_interface(&self, ours: IpAddr) -> Option<String> {
        let held = held();
        #[cfg(test)]
        if self.counts.contains(&ours) {
            let its = held.iter().find(|one| one.ip == ours);
            return its.map(|one| one.interface.clone());
        }
        tailscales_interface(ours, &held).map(str::to_owned)
    }

    /// Whether an address leads to a number of Tailscale's, whoever has it now. Nothing is sent there.
    pub(crate) async fn leads_to_tailscale(&self, url: &Url) -> bool {
        let there = self.addresses(&host_of(url), port_of(url)).await;
        there.is_ok_and(|all| all.iter().any(|one| self.is_tailscales(one.ip())))
    }

    async fn addresses(&self, host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
        #[cfg(test)]
        {
            let there = self.leads.lock().expect("the names").get(host).cloned();
            match there {
                // The system goes on looking for it.
                Some(there) if there.is_empty() => std::future::pending::<()>().await,
                Some(there) => return Ok(there),
                None => (),
            }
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

/// An IPv6 address has brackets in a URL and none anywhere else.
fn host_of(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default();
    { host.trim_start_matches('[') }
        .trim_end_matches(']')
        .to_owned()
}

fn port_of(url: &Url) -> u16 {
    url.port_or_known_default().unwrap_or(80)
}

/// Connects to the host and port of an `http`, `https`, `ws` or `wss` address.
pub(crate) async fn open(url: &Url, trust: &Trust) -> io::Result<Box<dyn Stream>> {
    let (stream, _) = open_to_cut(url, trust).await?;
    Ok(stream)
}

/// [`open`], with what has the connection thrown away in the end.
pub(crate) async fn open_to_cut(url: &Url, trust: &Trust) -> io::Result<(Box<dyn Stream>, Cut)> {
    let encrypted = match url.scheme() {
        "https" | "wss" => true,
        "http" | "ws" => false,
        _ => return Err(io::ErrorKind::Unsupported.into()),
    };
    let tried = Internet::of_this_program().tries(url);
    let opened = open_there(url, trust, encrypted).await;
    tried.ends(match &opened {
        Ok(_) => Some(true),
        Err(error) if is_of_this_computer(error) => None,
        Err(_) => Some(false),
    });
    opened.map_err(in_words)
}

/// Whether a connection failed for a reason of this computer's own: it may not go there, or the time of a
/// certificate is not right, as with a clock that is wrong.
fn is_of_this_computer(error: &io::Error) -> bool {
    let inner = { error.get_ref() }.and_then(|inner| inner.downcast_ref::<rustls::Error>());
    match inner {
        Some(rustls::Error::InvalidCertificate(certificate)) => match certificate {
            CertificateError::Expired
            | CertificateError::ExpiredContext { .. }
            | CertificateError::NotValidYet
            | CertificateError::NotValidYetContext { .. } => true,
            CertificateError::Other(said) => said.to_string().contains(EXPIRED_ON_MACOS),
            _ => false,
        },
        _ => error.kind() == io::ErrorKind::PermissionDenied,
    }
}

async fn open_there(
    url: &Url,
    trust: &Trust,
    encrypted: bool,
) -> io::Result<(Box<dyn Stream>, Cut)> {
    let host = host_of(url);
    let cut = Cut::default();
    let socket = Line {
        socket: dial(&host, port_of(url), trust.over, trust).await?,
        cut: cut.clone(),
    };
    #[cfg(test)]
    let encrypted = encrypted && !trust.bare;
    if !encrypted {
        return Ok((Box::new(socket), cut));
    }
    let name = ServerName::try_from(host).map_err(io::Error::other)?;
    let connector = TlsConnector::from(trust.config()?);
    let secured = connector.connect(name, socket).await?;
    Ok((Box::new(secured), cut))
}

/// A connection that goes `over` this alone. Nothing was sent on it.
async fn dial(host: &str, port: u16, over: Option<Over>, trust: &Trust) -> io::Result<TcpStream> {
    let mut addresses = trust.addresses(host, port).await?;
    let refused = |words: &str| io::Error::new(io::ErrorKind::PermissionDenied, words);
    let not_over_it = || refused("It is not reached over Tailscale now.");
    // The numbers that are looked at here are the ones that are called.
    match over {
        Some(Over::Tailscale) => {
            addresses.retain(|one| trust.is_tailscales(one.ip()));
            if addresses.is_empty() {
                return Err(not_over_it());
            }
        }
        // A name with a number outside as well is not one of the home network.
        Some(Over::Home) if !addresses.iter().all(|one| is_at_home(one.ip())) => {
            return Err(refused("It is not in the home network."));
        }
        Some(Over::Other) if addresses.iter().any(|one| trust.is_tailscales(one.ip())) => {
            return Err(not_over_it());
        }
        Some(Over::Home | Over::Other) | None => {}
    }
    let socket = connect(&addresses, TcpStream::connect).await?;
    // While Tailscale is off, somebody else in the network may have the machine's number.
    if over == Some(Over::Tailscale) {
        let interface = trust.tailscales_interface(socket.local_addr()?.ip());
        let interface = interface.ok_or_else(not_over_it)?;
        #[cfg(target_os = "linux")]
        hold_to(&interface, &socket).map_err(|_| not_over_it())?;
        // A Mac sends only by the interface that has the connection's own number, also when its route
        // goes. The one exception is in `docs/design/as-built/native.md`.
        #[cfg(not(target_os = "linux"))]
        drop(interface);
    }
    let alive = TcpKeepalive::new()
        .with_time(IDLE)
        .with_interval(PROBE_EVERY)
        .with_retries(PROBES);
    // Without it the connection works; only a dead one is noticed later.
    let _ = SockRef::from(&socket).set_tcp_keepalive(&alive);
    // A browser sends small writes at once too. Held back, each waits until the server has got the
    // one before: a key, or the `Ack` that lets a terminal's output go on. A socket that refuses
    // is used as it is.
    let _ = socket.set_nodelay(true);
    Ok(socket)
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
        // One behind a subnet router is as one at home.
        let behind = "fd7a:115c:a1e0:b1a:0:7:a01:101".parse().expect("a number");
        assert!(!is_tailscales(behind) && is_at_home(behind));
    }

    /// A network at home, or another VPN, may give this computer any number.
    #[test]
    fn a_number_of_tailscales_on_another_interface_says_nothing() {
        const OURS: &str = "100.101.102.103";
        const OURS_V6: &str = "fd7a:115c:a1e0::5";
        let says = |ours: &str, all: &[(&str, bool, &str)]| {
            let number = |ip: &str| ip.parse::<IpAddr>().expect("a number");
            let held: Vec<Held> = { all.iter() }
                .map(|(interface, is_point_to_point, ip)| Held {
                    interface: (*interface).to_owned(),
                    is_point_to_point: *is_point_to_point,
                    ip: number(ip),
                })
                .collect();
            tailscales_interface(number(ours), &held).map(str::to_owned)
        };
        let linux = ("tailscale0", true, OURS);
        let mac = [("utun4", true, OURS), ("utun4", true, OURS_V6)];
        assert_eq!(says(OURS, &[linux]).as_deref(), Some("tailscale0"));
        for ours in [OURS, OURS_V6] {
            let beside = [("en0", false, "192.168.1.10"), mac[0], mac[1]];
            assert_eq!(says(ours, &beside).as_deref(), Some("utun4"));
        }
        for (all, why) in [
            (&[][..], "nobody has it"),
            (&[("wlan0", false, OURS)], "an ordinary network"),
            (
                &[("wlan0", false, OURS), ("wlan0", false, OURS_V6)],
                "one that gives out both",
            ),
            (&[("tailscale0", false, OURS)], "a name alone"),
            (&[("utun7", true, OURS)], "another VPN"),
            (&[("utun7", true, OURS), mac[1]], "another VPN beside it"),
            (&[linux, ("wlan0", false, OURS)], "a network that copies it"),
        ] {
            assert_eq!(says(OURS, all), None, "{why}");
        }
        let home = "192.168.1.10";
        assert_eq!(says(home, &[("tailscale0", true, home)]), None);
    }

    /// Of all systems only Linux would send by another interface.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn what_goes_over_tailscale_is_held_to_its_interface() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await;
        let listener = listener.expect("a port");
        let there = listener.local_addr().expect("an address");
        let trust = Trust::leading(&["desk"], there, &[there.ip()]);
        let held_to = |socket: &TcpStream| SockRef::from(socket).device().expect("its interface");
        for (over, interface) in [(Some(Over::Tailscale), Some(&b"lo"[..])), (None, None)] {
            let socket = dial("desk", there.port(), over, &trust).await;
            let socket = socket.expect("a connection");
            assert_eq!(held_to(&socket).as_deref(), interface, "{over:?}");
        }
        let socket = dial("desk", there.port(), None, &trust).await;
        assert!(hold_to("no-such-one", &socket.expect("a connection")).is_err());
    }

    /// Else a terminal on a distant machine gets one piece of its output for each round trip.
    #[tokio::test]
    async fn small_writes_are_not_held_back() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await;
        let listener = listener.expect("a port");
        let there = listener.local_addr().expect("an address");
        let trust = Trust::leading(&["desk"], there, &[there.ip()]);
        for over in [None, Some(Over::Tailscale)] {
            let socket = dial("desk", there.port(), over, &trust).await;
            let socket = socket.expect("a connection");
            assert!(socket.nodelay().expect("its options"), "{over:?}");
        }
    }

    /// The other end does not read, so that most of what is written waits in the system.
    #[tokio::test]
    async fn what_a_cut_connection_had_not_sent_is_never_sent() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await;
        let listener = listener.expect("a port");
        let there = listener.local_addr().expect("an address");
        let url = Url::parse(&format!("http://{there}")).expect("an address");
        for is_cut in [false, true] {
            let opened = open_to_cut(&url, &Trust::default()).await;
            let (mut socket, cut) = opened.expect("a connection");
            let (mut server, _) = listener.accept().await.expect("the other end");
            let piece = vec![7; 64 * 1024];
            let mut sent = 0;
            let full = Duration::from_millis(200);
            while let Ok(wrote) = tokio::time::timeout(full, socket.write(&piece)).await {
                sent += wrote.expect("it is open");
            }
            if is_cut {
                cut.cut();
            }
            drop(socket);
            let mut came = Vec::new();
            let ended = server.read_to_end(&mut came).await;
            assert_eq!(ended.is_err(), is_cut);
            assert_eq!(came.len() < sent, is_cut, "{} of {sent}", came.len());
        }
    }

    #[cfg(unix)]
    #[test]
    fn this_computers_numbers_are_read() {
        let here = IpAddr::from([127, 0, 0, 1]);
        let held = held();
        let one = held.iter().find(|one| one.ip == here).expect("its own");
        assert!(!one.is_point_to_point && !one.interface.is_empty());
    }

    #[test]
    fn numbers_at_home_are_known() {
        for one in [
            "10.0.0.0",
            "10.255.255.255",
            "172.16.0.0",
            "172.31.255.255",
            "192.168.0.0",
            "192.168.255.255",
            "169.254.0.0",
            "169.254.255.255",
            "fc00::",
            "fdff:ffff::1",
            "fe80::",
            "febf:ffff::1",
            "::ffff:192.168.1.1",
        ] {
            assert!(is_at_home(one.parse().expect("a number")), "{one}");
        }
        for one in [
            "9.255.255.255",
            "11.0.0.0",
            "172.15.255.255",
            "172.32.0.0",
            "192.167.255.255",
            "192.169.0.0",
            "169.253.255.255",
            "169.255.0.0",
            "100.64.0.1",
            "127.0.0.1",
            "198.18.0.1",
            "203.0.113.7",
            "::1",
            "fbff:ffff::1",
            "fe00::1",
            "fe7f:ffff::1",
            "fec0::1",
            "2001:db8::1",
            "::ffff:203.0.113.7",
            "::ffff:172.32.0.0",
        ] {
            assert!(!is_at_home(one.parse().expect("a number")), "{one}");
        }
    }

    /// A name is what its numbers are now, all of them, and nobody is called before that is known.
    #[tokio::test]
    async fn a_name_is_called_only_while_it_leads_home_alone() {
        let listener = tokio::net::TcpListener::bind("0.0.0.0:0").await;
        let listener = listener.expect("a port");
        let port = listener.local_addr().expect("an address").port();
        let home = SocketAddr::new([0, 0, 0, 0].into(), port);
        let outside = SocketAddr::new([127, 0, 0, 1].into(), port);
        let url = Url::parse("http://desk.example.com:3773").expect("an address");
        let anywhere = Trust::leading(&["desk.example.com"], home, &[]);
        let trust = anywhere.over(Over::Home);
        assert!(open(&url, &trust).await.is_ok());
        listener.accept().await.expect("a call");
        for numbers in [&[outside][..], &[home, outside], &[outside, home]] {
            trust.lead("desk.example.com", numbers);
            let refused = open(&url, &trust).await.err().expect("it leads outside");
            assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
        }
        let more = timeout(Duration::from_millis(1), listener.accept()).await;
        assert!(more.is_err(), "nobody was called");
        // What was paired by hand goes there.
        assert!(open(&url, &anywhere).await.is_ok());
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
        let refused = open(&url, &trust.over(Over::Tailscale)).await.err();
        let refused = refused.expect("nothing there is encrypted");
        assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
        // Nor when it is encrypted: such a name can be open to all.
        let encrypted = Url::parse(&format!("https://{name}")).expect("an address");
        let held = trust.over(Over::Tailscale);
        let opened = timeout(Duration::from_secs(10), open(&encrypted, &held)).await;
        let refused = opened.expect("nobody is called").err();
        let refused = refused.expect("it is not over Tailscale");
        assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
        // Whoever would have been called first is this one.
        assert!(open(&url, &trust).await.is_ok());
        let (_, first) = listener.accept().await.expect("a call");
        let trust = Trust::leading(&[name], there, &[there.ip()]);
        assert!(open(&url, &trust.over(Over::Tailscale)).await.is_ok());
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
        let trust = Trust::leading(&["100.80.1.2"], there, &[other]).over(Over::Tailscale);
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
