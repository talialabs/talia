//! The connection under a plain request and under the socket: TCP, with TLS for `https`.
//!
//! A certificate is checked by the system's own rules against the system's certificates (on a Mac
//! the Security framework, elsewhere the distribution's certificate files). There is no way to
//! switch the check off.

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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

use crate::internet::{Internet, Witness};
use crate::proxy::{self, Proxies, Proxy, Waits, Way};

/// An open connection, encrypted or not.
pub(crate) trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}

impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

/// Has a connection thrown away with what the system still holds of it, once it is let go of. Closed
/// as usual, all that was written goes on to the other end, however much later that hears again.
#[derive(Clone, Debug, Default)]
pub(crate) struct Cut {
    is_cut: Arc<AtomicBool>,
    /// How many bytes of the server's packed messages were unpacked so far. None are counted where
    /// it packs nothing.
    pub(crate) unpacked: Arc<AtomicU64>,
}

impl Cut {
    pub(crate) fn cut(&self) {
        self.is_cut.store(true, Ordering::Relaxed);
    }

    pub(crate) fn is_cut(&self) -> bool {
        self.is_cut.load(Ordering::Relaxed)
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
    /// Whose silence says something of the internet, where it is called with this.
    witness: Option<Witness>,
    /// Made once: reading the system's certificates takes a moment.
    made: Arc<OnceLock<Arc<ClientConfig>>>,
    /// Where these names and numbers lead in a test.
    #[cfg(test)]
    leads: Arc<std::sync::Mutex<std::collections::HashMap<String, Vec<SocketAddr>>>>,
    /// The names that were looked up in a test.
    #[cfg(test)]
    looked_up: Arc<std::sync::Mutex<Vec<String>>>,
    /// What counts in a test as one of Tailscale's numbers as well.
    #[cfg(test)]
    counts: Vec<IpAddr>,
    /// Encrypted addresses are called as if they were not: the tests have no certificate.
    #[cfg(test)]
    pub(crate) bare: bool,
    /// What hears of the connections instead of the program's own.
    #[cfg(test)]
    heard: Internet,
    proxies: Proxies,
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

/// Where Linux tells of its interfaces.
const INTERFACES: &str = "/sys/class/net";

/// Whether this computer has a number in some network. The system can say that there is none, which
/// goes by the way to the internet, while a network without one still leads to machines at home.
#[must_use]
pub fn is_in_a_network() -> bool {
    let interfaces = Path::new(INTERFACES);
    let held = held();
    held.iter().any(|one| leads_out(one, &held, interfaces))
}

/// Whether there is a network at the other end of this number. Not of one that machines inside this
/// computer have among themselves, nor of Tailscale's, which stays when all else is gone. Another
/// VPN, or a modem, counts: where that is the only number, nobody can say that there is no network.
fn leads_out(one: &Held, held: &[Held], interfaces: &Path) -> bool {
    let ip = one.ip.to_canonical();
    let is_own = match ip {
        IpAddr::V4(ip) => ip.is_link_local(),
        IpAddr::V6(ip) => ip.is_unicast_link_local(),
    };
    if ip.is_loopback() || is_own || tailscales_interface(ip, held).is_some() {
        return false;
    }
    let name = one.interface.as_str();
    if !interfaces.join(name).exists() {
        // A Mac makes these for its virtual machines; `bridge0` is a real one.
        let bridge = name.strip_prefix("bridge");
        return !bridge.is_some_and(|number| number.parse::<u32>().is_ok_and(|it| it >= 100));
    }
    one.is_point_to_point
        || interfaces.join(name).join("tun_flags").exists()
        || has_a_card(name, interfaces, 0)
}

/// Whether the interface is a card, or lies over one as a bond, a bridge and a VLAN do.
fn has_a_card(name: &str, interfaces: &Path, depth: u8) -> bool {
    let own = interfaces.join(name);
    if own.join("device").exists() {
        return true;
    }
    let mut below = std::fs::read_dir(own).into_iter().flatten().flatten();
    depth < 4
        && below.any(|entry| {
            let entry = entry.file_name();
            let lower = entry.to_str().and_then(|name| name.strip_prefix("lower_"));
            lower.is_some_and(|name| has_a_card(name, interfaces, depth + 1))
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

/// The numbers that Tailscale gave this computer. None while it is off.
pub(crate) fn tailscales_numbers() -> Vec<IpAddr> {
    let held = held();
    { held.iter().map(|one| one.ip) }
        .filter(|ip| tailscales_interface(*ip, &held).is_some())
        .collect()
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

    #[cfg(test)]
    fn is_asked_for(&self, name: &str) -> bool {
        let asked = self.looked_up.lock().expect("the names");
        asked.iter().any(|one| one == name)
    }

    /// The same for an address where all goes over this alone, encrypted or not.
    pub(crate) fn over(&self, over: Over) -> Self {
        Self {
            over: Some(over),
            ..self.clone()
        }
    }

    /// The same for what goes to this witness alone.
    pub(crate) fn asking(&self, witness: Option<Witness>) -> Self {
        Self {
            witness,
            ..self.clone()
        }
    }

    fn internet(&self) -> Internet {
        #[cfg(test)]
        {
            self.heard.clone()
        }
        #[cfg(not(test))]
        Internet::of_this_program()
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
            let asked = &self.looked_up;
            asked.lock().expect("the names").push(host.to_owned());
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

    /// How an encrypted address is reached. Never through a proxy where it goes over something
    /// ([`Over`]): that is told by the numbers of its ends, which a proxy hides. The name is looked up
    /// meanwhile, so that who has no proxy waits for nothing.
    async fn leads<'a>(&'a self, host: &'a str, port: u16) -> Leads<'a> {
        let mut looks: Looks<'a> = Box::pin(self.addresses(host, port));
        if self.over.is_some() || proxy::is_near(host) {
            return Leads::There(looks);
        }
        let network = self.internet().network();
        let asks = self.proxies.ways_to(host, port, network);
        // Behind a proxy names outside are often not known here at all.
        if self.proxies.is_outside(host, network) {
            let ways = asks.await;
            return match ways.is_empty() {
                true => Leads::There(looks),
                false => Leads::Through(ways),
            };
        }
        // A name can lead to a machine at home or in the tailnet, and to a number outside as well.
        let is_near = |found: &There| {
            let mut all = found.iter().flatten();
            all.any(|one| proxy::is_near_number(one.ip()))
        };
        let mut asks = pin!(asks);
        let mut outside = None;
        let ways = loop {
            tokio::select! {
                ways = &mut asks => break ways,
                found = &mut looks, if outside.is_none() => {
                    // Whatever the desktop is going to say, and however long that takes.
                    if is_near(&found) {
                        return Leads::There(Box::pin(std::future::ready(found)));
                    }
                    outside = Some(found);
                }
            }
        };
        if ways.is_empty() {
            return Leads::There(match outside {
                Some(found) => Box::pin(std::future::ready(found)),
                // Whoever waits for it now waits for the internet, and not for the desktop any more.
                None => looks,
            });
        }
        if outside.is_none()
            && let Ok(found) = tokio::time::timeout(LOOKING, looks).await
            && is_near(&found)
        {
            return Leads::There(Box::pin(std::future::ready(found)));
        }
        self.proxies.leads_outside(host, network);
        Leads::Through(ways)
    }

    /// Why a connection to `url` was not there in the time that its caller had, where that is this
    /// computer's proxy. Who gives up asks this at once.
    pub(crate) fn gave_up(&self, url: &Url) -> Option<io::Error> {
        self.proxies.gave_up(&host_of(url), port_of(url))
    }

    #[cfg(test)]
    pub(crate) fn with(proxies: Proxies) -> Self {
        Self {
            proxies,
            ..Self::default()
        }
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
/// How long a name is still looked up here once it is known that there is a proxy, which is told it.
const LOOKING: Duration = Duration::from_secs(1);
/// A connection to a proxy is there after this, or it is away.
pub(crate) const REACHES: Duration = Duration::from_secs(4);
/// And it leads on after this. It may have to reach the other end first. Together with the next proxy
/// that is longer than most wait for a server: who gives up before hears of it by [`Trust::gave_up`].
const LEADS: Duration = Duration::from_secs(8);

/// Where a name leads.
type There = io::Result<Vec<SocketAddr>>;

type Looks<'a> = Pin<Box<dyn Future<Output = There> + Send + 'a>>;

/// How an address is reached.
enum Leads<'a> {
    /// At its own numbers, once they are known.
    There(Looks<'a>),
    /// By the first of these that leads there. Never empty.
    Through(Vec<Way>),
}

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
    open_there(url, trust, encrypted).await.map_err(in_words)
}

/// Whether anything answered a call. Who takes it has answered, whatever becomes of the certificate
/// after that, and so has who refuses it. None: this computer did not let it out.
fn answered(dialed: &io::Result<TcpStream>) -> Option<bool> {
    match dialed.as_ref().map_err(io::Error::kind) {
        Err(io::ErrorKind::PermissionDenied) => None,
        Ok(_) | Err(io::ErrorKind::ConnectionRefused | io::ErrorKind::ConnectionReset) => {
            Some(true)
        }
        Err(_) => Some(false),
    }
}

async fn open_there(
    url: &Url,
    trust: &Trust,
    encrypted: bool,
) -> io::Result<(Box<dyn Stream>, Cut)> {
    let host = host_of(url);
    let cut = Cut::default();
    let port = port_of(url);
    let mut waits = trust.proxies.waits(&host, port);
    let leads = if encrypted {
        trust.leads(&host, port).await
    } else {
        Leads::There(Box::pin(trust.addresses(&host, port)))
    };
    let is_led = matches!(leads, Leads::Through(_));
    let socket: Box<dyn Stream> = match leads {
        // A proxy that is silent says nothing of the internet.
        Leads::Through(ways) => {
            let led = lead(&host, port, ways, trust, &cut, &mut waits).await;
            waits.ends();
            let led = led?;
            trust.internet().answered(url);
            led
        }
        Leads::There(looks) => {
            waits.ends();
            // The wait for the desktop's word is over and says nothing of it either; a name that is
            // not found does.
            let tried = trust.internet().tries(url, trust.witness);
            let dialed = async { dial_to(looks.await?, trust.over, trust).await }.await;
            tried.ends(answered(&dialed));
            Box::new(Line {
                socket: dialed?,
                cut: cut.clone(),
            })
        }
    };
    #[cfg(test)]
    let encrypted = encrypted && !trust.bare;
    if !encrypted {
        return Ok((socket, cut));
    }
    let name = ServerName::try_from(host.as_str()).map_err(io::Error::other)?;
    let name = name.to_owned();
    let connector = TlsConnector::from(trust.config()?);
    let secured = connector.connect(name, socket).await;
    let secured = secured.map_err(|error| if is_led { behind_a_proxy(error) } else { error });
    Ok((Box::new(secured?), cut))
}

/// Another beginning of the address would not help there.
fn behind_a_proxy(error: io::Error) -> io::Error {
    let failure = error.get_ref().and_then(|inner| inner.downcast_ref());
    if !matches!(failure, Some(rustls::Error::InvalidMessage(_))) {
        return error;
    }
    let words = "What answered through the proxy that is set on this computer does not speak TLS.";
    io::Error::new(error.kind(), words)
}

/// A connection by the first of these ways that leads there. The proxy was told the name and the port.
async fn lead(
    host: &str,
    port: u16,
    ways: Vec<Way>,
    trust: &Trust,
    cut: &Cut,
    waits: &mut Waits,
) -> io::Result<Box<dyn Stream>> {
    let is_alone = ways.len() == 1;
    // Of the first one that failed: what comes after it only stands in for it.
    let mut failed = None;
    for way in trust.proxies.in_turn(ways) {
        let led: io::Result<Box<dyn Stream>> = match &way {
            Way::Barred(why) => Err(proxy::barred(why)),
            Way::Through(proxy) => {
                waits.on(proxy, is_alone);
                through(proxy, host, port, trust, cut).await
            }
            Way::Direct => dial(host, port, None, trust).await.map(|socket| {
                let cut = cut.clone();
                Box::new(Line { socket, cut }) as Box<dyn Stream>
            }),
        };
        let error = match led {
            Ok(led) => return Ok(led),
            Err(error) => error,
        };
        if proxy::Fault::of(&error).is_some_and(proxy::Fault::says_no) {
            return Err(error);
        }
        if let Way::Through(proxy) = &way
            && !is_alone
        {
            trust.proxies.is_bad(proxy);
        }
        failed = failed.or(Some(error));
    }
    Err(failed.unwrap_or_else(|| io::ErrorKind::NotFound.into()))
}

async fn through(
    proxy: &Proxy,
    host: &str,
    port: u16,
    trust: &Trust,
    cut: &Cut,
) -> io::Result<Box<dyn Stream>> {
    let reaching = async {
        let line = Line {
            socket: dial(&proxy.host, proxy.port, None, trust).await?,
            cut: cut.clone(),
        };
        if !proxy.is_encrypted() {
            return Ok::<Box<dyn Stream>, io::Error>(Box::new(line));
        }
        let name = ServerName::try_from(proxy.host.clone()).map_err(io::Error::other)?;
        let connector = TlsConnector::from(trust.config()?);
        let secured: Box<dyn Stream> = Box::new(connector.connect(name, line).await?);
        Ok(secured)
    };
    let reached = tokio::time::timeout(REACHES, reaching).await;
    let reached = reached.map_err(|_| proxy::silent())?;
    let mut socket = reached.map_err(|error| proxy::away(&in_words(error)))?;
    let led = tokio::time::timeout(LEADS, proxy.leads_to(&mut socket, host, port)).await;
    led.map_err(|_| proxy::silent())??;
    Ok(socket)
}

/// A connection that goes `over` this alone. Nothing was sent on it.
async fn dial(host: &str, port: u16, over: Option<Over>, trust: &Trust) -> io::Result<TcpStream> {
    dial_to(trust.addresses(host, port).await?, over, trust).await
}

/// The same to the first of these that answers.
async fn dial_to(
    mut addresses: Vec<SocketAddr>,
    over: Option<Over>,
    trust: &Trust,
) -> io::Result<TcpStream> {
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

    /// Which of these interfaces lead out, each with this number and as a card or not.
    #[cfg(unix)]
    #[test]
    fn a_network_inside_this_computer_is_none() {
        let folder = tempfile::tempdir().expect("a folder");
        let make = |path: &str| std::fs::create_dir_all(folder.path().join(path)).expect("made");
        for path in [
            "eth0/device",
            "docker0/bridge",
            "docker0/lower_veth1",
            "veth1",
            "virbr0/bridge",
            "virbr0/lower_vnet0",
            "vnet0/tun_flags",
            "br0/bridge",
            "br0/lower_bond0",
            "bond0/bonding",
            "bond0/lower_eth0",
            "eth0.10/lower_eth0",
            "tap0/tun_flags",
            "wg0",
            "tailscale0/tun_flags",
            "lo",
        ] {
            make(path);
        }
        let leads = |interface: &str, ip: &str, is_point_to_point| {
            let one = Held {
                interface: interface.to_owned(),
                is_point_to_point,
                ip: ip.parse().expect("a number"),
            };
            leads_out(&one, std::slice::from_ref(&one), folder.path())
        };
        for card in ["eth0", "br0", "bond0", "eth0.10", "tap0"] {
            assert!(leads(card, "192.168.1.5", false), "{card}");
        }
        assert!(leads("wg0", "10.8.0.2", true), "a VPN alone");
        assert!(leads("ppp0", "100.72.3.4", true), "a modem");
        for inside in ["docker0", "virbr0", "veth1"] {
            assert!(!leads(inside, "172.17.0.1", false), "{inside}");
        }
        assert!(!leads("tailscale0", "100.101.1.2", true));
        assert!(!leads("lo", "127.0.0.1", false));
        assert!(!leads("eth0", "169.254.3.4", false), "nobody gave it one");
        // A Mac has no such folder.
        assert!(leads("en0", "192.168.1.5", false) && leads("bridge0", "10.0.0.1", false));
        assert!(!leads("bridge100", "192.168.64.1", false));
    }

    /// Whether the internet still counts as gone after a call to a name that leads to `there`, by one
    /// of the machines, and whether it was opened.
    async fn after_a_call(trust: &Trust, there: SocketAddr) -> (bool, bool) {
        trust.lead("workshop.example.net", &[there]);
        trust.heard.new_network();
        trust.heard.lose();
        assert!(trust.heard.gone_for().is_some());
        let url = Url::parse("https://workshop.example.net").expect("an address");
        let opened = open_to_cut(&url, trust).await.is_ok();
        (trust.heard.gone_for().is_some(), opened)
    }

    /// Answers one call with a certificate that is good until then, for the name of [`after_a_call`].
    #[expect(deprecated, reason = "ring has no post-quantum algorithms")]
    async fn answers_with(until: (i32, u8, u8)) -> (SocketAddr, Vec<u8>) {
        let mut params =
            rcgen::CertificateParams::new(["workshop.example.net".to_owned()]).expect("a name");
        params.not_before = rcgen::date_time_ymd(2020, 1, 1);
        params.not_after = rcgen::date_time_ymd(until.0, until.1, until.2);
        let key = rcgen::KeyPair::generate().expect("a key");
        let made = params
            .self_signed(&key)
            .expect("a certificate")
            .der()
            .clone();
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("versions")
            .with_no_client_auth()
            .with_single_cert(
                vec![made.clone()],
                rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into()),
            )
            .expect("a server");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port");
        let there = listener.local_addr().expect("an address");
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let _ = acceptor.accept(socket).await;
            }
        });
        (there, made.to_vec())
    }

    #[tokio::test]
    async fn a_refusal_and_a_certificate_that_is_not_taken_are_answers() {
        let trust = Trust::default();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let closed = listener.local_addr().expect("an address");
        drop(listener);
        assert_eq!(after_a_call(&trust, closed).await, (false, false));
        // Signed by nobody who is trusted.
        let (there, _) = answers_with((2100, 1, 1)).await;
        assert_eq!(after_a_call(&trust, there).await, (false, false));
        let (there, made) = answers_with((2021, 1, 1)).await;
        let trust = Trust {
            also: vec![made.into()],
            ..Trust::default()
        };
        assert_eq!(after_a_call(&trust, there).await, (false, false));
    }

    #[tokio::test(start_paused = true)]
    async fn only_the_silence_of_a_witness_says_something() {
        let machine = Trust::default();
        let heard = machine.heard.clone();
        let call = async |trust: &Trust, name: &str| {
            // The system goes on looking for it.
            trust.lead(name, &[]);
            let url = Url::parse(&format!("https://{name}")).expect("an address");
            let called = timeout(Duration::from_secs(20), open_to_cut(&url, trust)).await;
            assert!(called.is_err());
        };
        let service = machine.asking(Some(Witness::Connect));
        let releases = machine.asking(Some(Witness::Releases));
        call(&machine, "workshop.example.net").await;
        call(&machine, "tower.example.de").await;
        call(&machine, "pictures.example.info").await;
        assert!(
            heard.gone_for().is_none(),
            "two are off, the internet is fine"
        );
        call(&service, "service.example.com").await;
        assert!(heard.gone_for().is_none(), "and Talia Connect is out");
        call(&releases, "list.example.org").await;
        assert!(heard.gone_for().is_some());
    }

    #[test]
    fn what_this_computer_does_not_let_out_says_nothing() {
        let of = |kind: io::ErrorKind| answered(&Err(kind.into()));
        assert_eq!(of(io::ErrorKind::PermissionDenied), None);
        for silent in [
            io::ErrorKind::TimedOut,
            io::ErrorKind::HostUnreachable,
            io::ErrorKind::NetworkUnreachable,
            io::ErrorKind::NotFound,
        ] {
            assert_eq!(of(silent), Some(false), "{silent:?}");
        }
    }

    /// A proxy that leads each to this address, and tells what it was asked.
    async fn a_proxy(there: SocketAddr) -> (String, tokio::sync::mpsc::UnboundedReceiver<String>) {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await;
        let listener = listener.expect("a port");
        let at = listener.local_addr().expect("an address");
        let (tell, told) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((mut from, _)) = listener.accept().await {
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    head.push(from.read_u8().await.expect("a request"));
                }
                let head = String::from_utf8(head).expect("words");
                let _ = tell.send(head.lines().next().unwrap_or_default().to_owned());
                let mut to = TcpStream::connect(there).await.expect("the machine");
                let opened = from.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await;
                opened.expect("said");
                tokio::spawn(async move {
                    let _ = tokio::io::copy_bidirectional(&mut from, &mut to).await;
                });
            }
        });
        (at.to_string(), told)
    }

    #[tokio::test]
    async fn an_encrypted_address_outside_goes_through_the_proxy_and_no_other() {
        let (there, made) = answers_with((2100, 1, 1)).await;
        let (proxy, mut told) = a_proxy(there).await;
        let trust = Trust {
            also: vec![made.into()],
            proxies: Proxies::of_a_shell(&proxy),
            ..Trust::default()
        };
        let outside = SocketAddr::from(([192, 0, 2, 7], 443));
        trust.lead("workshop.example.net", &[outside]);
        let url = Url::parse("https://workshop.example.net").expect("an address");
        // The certificate is looked at behind the proxy as without one.
        assert!(open(&url, &trust).await.is_ok());
        let asked = told.recv().await;
        assert_eq!(
            asked.as_deref(),
            Some("CONNECT workshop.example.net:443 HTTP/1.1")
        );

        // This one is at home, whatever its name, also when it has a number outside as well.
        let at_home = SocketAddr::from(([127, 0, 0, 1], there.port()));
        for leads in [&[at_home][..], &[at_home, outside]] {
            trust.internet().new_network();
            trust.lead("workshop.example.net", leads);
            let _ = open(&url, &trust).await;
        }
        trust.internet().new_network();
        trust.lead("workshop.example.net", &[outside]);
        for (trust, host) in [
            (trust.over(Over::Other), "workshop.example.net"),
            (trust.clone(), "192.168.1.20"),
        ] {
            assert!(matches!(trust.leads(host, 443).await, Leads::There(_)));
        }
        assert!(told.try_recv().is_err(), "the proxy heard of none of these");

        // Nothing goes around a proxy that is not there, nor around one that cannot be used.
        let gone = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let at = gone.local_addr().expect("an address").to_string();
        drop(gone);
        for (said, words) in [
            (at.as_str(), "is not reached"),
            ("socks4://127.0.0.1:1080", "cannot be used"),
            ("http://somebody:12#ss@127.0.0.1:3128", "cannot be used"),
        ] {
            let trust = Trust {
                proxies: Proxies::of_a_shell(said),
                ..trust.clone()
            };
            // Where it would go otherwise somebody listens.
            trust.lead("workshop.example.net", &[outside]);
            trust.lead("somebody", &[]);
            let why = open(&url, &trust).await.err().expect("no way");
            assert!(proxy::Fault::of(&why).is_some(), "{why}");
            assert!(why.to_string().contains(words), "{said}: {why}");
        }
    }

    const WORKSHOP: &str = "https://workshop.example.net";

    /// A computer whose desktop names these for each address outside.
    fn with_proxies(said: &[String]) -> Trust {
        let trust = Trust {
            proxies: Proxies::of_a_desktop(said),
            witness: Some(Witness::Connect),
            ..Trust::default()
        };
        let outside = SocketAddr::from(([192, 0, 2, 7], 443));
        trust.lead("workshop.example.net", &[outside]);
        trust
    }

    #[tokio::test(start_paused = true)]
    async fn a_proxy_that_is_silent_is_told_from_the_server_and_from_the_internet() {
        let trust = with_proxies(&["http://silent.example.org:3128".to_owned()]);
        // Nobody says where it is.
        trust.lead("silent.example.org", &[]);
        let url = Url::parse(WORKSHOP).expect("an address");
        let began = Instant::now();
        let why = open(&url, &trust).await.err().expect("no way");
        assert!(proxy::Fault::of(&why).is_some(), "{why}");
        assert!(why.to_string().contains("did not answer in time"), "{why}");
        let took = began.elapsed();
        assert!(took >= REACHES && took < REACHES + LOOKING, "{took:?}");
        // With the other witness silent as well it would be gone.
        trust.internet().silent_releases();
        assert!(trust.internet().gone_for().is_none());
    }

    #[tokio::test]
    async fn the_next_proxy_is_tried_after_one_that_is_away() {
        let (there, made) = answers_with((2100, 1, 1)).await;
        let (second, mut told) = a_proxy(there).await;
        let gone = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let first = gone.local_addr().expect("an address");
        drop(gone);
        let mut trust = with_proxies(&[format!("http://{first}"), format!("http://{second}")]);
        trust.also = vec![made.into()];
        let url = Url::parse(WORKSHOP).expect("an address");
        for _ in 0..2 {
            assert!(open(&url, &trust).await.is_ok());
            assert!(told.recv().await.is_some());
        }
        // The setting itself says that it may go direct then.
        let trust = with_proxies(&[format!("http://{first}"), "direct://".to_owned()]);
        trust.lead("workshop.example.net", &[there]);
        let leads = trust.leads("workshop.example.net", 443).await;
        assert!(matches!(leads, Leads::There(_)), "that is this computer");
        let ways = vec![Way::read(&first.to_string()), Way::Direct];
        let (cut, mut waits) = (Cut::default(), trust.proxies.waits("workshop", 443));
        let led = lead("workshop.example.net", 443, ways, &trust, &cut, &mut waits).await;
        assert!(led.is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn the_next_proxy_is_tried_after_one_that_is_silent() {
        let (there, made) = answers_with((2100, 1, 1)).await;
        let (second, mut told) = a_proxy(there).await;
        let silent = "silent.example.org";
        let mut trust = with_proxies(&[format!("http://{silent}:1"), format!("http://{second}")]);
        trust.also = vec![made.into()];
        trust.lead(silent, &[]);
        let asks = {
            let trust = trust.clone();
            let url = Url::parse(WORKSHOP).expect("an address");
            tokio::spawn(async move { open(&url, &trust).await.map(drop) })
        };
        // The clock is moved by hand, so that nothing runs out while the second one is asked.
        while !trust.is_asked_for(silent) {
            tokio::task::yield_now().await;
        }
        tokio::time::advance(REACHES).await;
        tokio::time::resume();
        asks.await.expect("a try").expect("the second way");
        assert!(told.recv().await.is_some());
    }

    /// Neither the proxy nor the desktop has come to an end when the caller does.
    #[tokio::test(start_paused = true)]
    async fn who_gives_up_while_a_proxy_is_asked_hears_that_it_is_the_proxy() {
        const PATIENCE: Duration = Duration::from_millis(2_500);
        let url = Url::parse(WORKSHOP).expect("an address");
        let trust = with_proxies(&["http://silent.example.org:3128".to_owned()]);
        trust.lead("silent.example.org", &[]);
        assert!(timeout(PATIENCE, open(&url, &trust)).await.is_err());
        let why = trust.gave_up(&url).expect("a reason");
        assert!(proxy::Fault::of(&why).is_some(), "{why}");
        assert!(why.to_string().contains("did not answer in time"), "{why}");
        tokio::time::advance(Duration::from_secs(5)).await;
        assert!(trust.gave_up(&url).is_none(), "that was another time");

        // Without a proxy it is not, however long the name is looked up.
        let trust = Trust::default();
        trust.lead("workshop.example.net", &[]);
        assert!(timeout(PATIENCE, open(&url, &trust)).await.is_err());
        assert!(trust.gave_up(&url).is_none());

        let (proxies, silent) = Proxies::of_a_silent_desktop();
        let trust = Trust::with(proxies);
        trust.lead("workshop.example.net", &[([192, 0, 2, 7], 443).into()]);
        let asks = {
            let (trust, url) = (trust.clone(), url.clone());
            tokio::spawn(async move { timeout(PATIENCE, open(&url, &trust)).await.is_err() })
        };
        while !asks.is_finished() {
            tokio::time::advance(PATIENCE / 10).await;
            tokio::task::yield_now().await;
        }
        assert!(asks.await.expect("a try"));
        let why = trust.gave_up(&url).expect("a reason").to_string();
        assert!(why.contains("did not say which proxy"), "{why}");
        drop(silent);
    }

    /// The desktop's word may take seconds, and a check does not have them.
    #[tokio::test(start_paused = true)]
    async fn a_machine_at_home_does_not_wait_for_the_desktop() {
        let (proxies, silent) = Proxies::of_a_silent_desktop();
        let trust = Trust::with(proxies);
        let at_home = SocketAddr::from(([192, 168, 1, 20], 443));
        trust.lead("workshop.example.net", &[at_home]);
        let began = Instant::now();
        let leads = trust.leads("workshop.example.net", 443).await;
        let Leads::There(there) = leads else {
            panic!("it is at home");
        };
        assert_eq!(there.await.expect("a number"), [at_home]);
        assert_eq!(began.elapsed(), Duration::ZERO);
        drop(silent);
    }

    #[tokio::test]
    async fn what_a_proxy_says_no_to_goes_no_other_way() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port");
        let at = listener.local_addr().expect("an address");
        tokio::spawn(async move {
            while let Ok((mut from, _)) = listener.accept().await {
                let _ = from.write_all(b"HTTP/1.1 403 No\r\n\r\n").await;
                let _ = from.read_u8().await;
            }
        });
        let (there, _) = answers_with((2100, 1, 1)).await;
        let (second, mut told) = a_proxy(there).await;
        let trust = with_proxies(&[format!("http://{at}"), format!("http://{second}")]);
        let url = Url::parse(WORKSHOP).expect("an address");
        let why = open(&url, &trust).await.err().expect("a no");
        assert!(why.to_string().contains("(403)"), "{why}");
        assert!(told.try_recv().is_err());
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
