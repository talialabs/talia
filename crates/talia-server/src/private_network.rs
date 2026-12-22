//! `--lan`: the server listens on every address and closes each connection that
//! does not stay on this machine, a local network or the tailnet
//! (`startupAccess.ts`, `closeNonPrivateNetworkConnections`). Both ends must be
//! private: a cloud machine or a forwarded port hands public clients to a
//! private local address. Here too is the address that other devices are told
//! (`resolveHeadlessConnectionHost`).

use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use axum::serve::Listener;
use sysinfo::InterfaceOperationalState;
use talia_prims::Clock;
use tokio::net::{TcpListener, TcpStream};

/// Closing says nothing to the client, so it is logged: the first at once,
/// then at most one line a minute with a count, so that a flood of connections
/// from outside cannot grow the log without bound.
const LOG_INTERVAL: Duration = Duration::from_secs(60);

/// Loopback or a private range of IPv4 (LAN, tailnet, CGNAT), also in its IPv6
/// form; not link-local, and nothing else of IPv6
/// (`isPrivateNetworkAddress`).
pub(crate) fn is_private(address: IpAddr) -> bool {
    let IpAddr::V4(address) = address.to_canonical() else {
        return false;
    };
    let [first, second, ..] = address.octets();
    !address.is_link_local()
        && match first {
            0 | 10 | 127 => true,
            100 => (64..=127).contains(&second),
            172 => (16..=31).contains(&second),
            192 => second == 168,
            198 => (18..=19).contains(&second),
            _ => false,
        }
}

/// Both ends of a connection (`acceptsPrivateNetworkConnection`).
pub(crate) fn accepts(local: Option<SocketAddr>, peer: SocketAddr) -> bool {
    local.is_some_and(|local| is_private(local.ip())) && is_private(peer.ip())
}

/// When a closed connection was last logged, and how many came since.
#[derive(Default)]
struct Closed {
    next: Option<Duration>,
    since: u64,
}

impl Closed {
    /// The count to log with this one, or `None` to only count it.
    fn note(&mut self, now: Duration) -> Option<u64> {
        if self.next.is_some_and(|next| now < next) {
            self.since += 1;
            return None;
        }
        self.next = Some(now + LOG_INTERVAL);
        Some(std::mem::take(&mut self.since))
    }
}

/// Which connections are served, by both of their ends.
pub(crate) type Rule = fn(Option<SocketAddr>, SocketAddr) -> bool;

/// A listener that hands on only connections within the private network.
pub(crate) struct PrivateOnly {
    inner: TcpListener,
    clock: Arc<dyn Clock>,
    closed: Closed,
    rule: Rule,
}

impl PrivateOnly {
    pub(crate) fn new(inner: TcpListener, clock: Arc<dyn Clock>, rule: Rule) -> Self {
        Self {
            inner,
            clock,
            closed: Closed::default(),
            rule,
        }
    }
}

impl Listener for PrivateOnly {
    type Io = TcpStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (TcpStream, SocketAddr) {
        loop {
            // The plain listener waits out the errors of `accept`.
            let (stream, peer) = Listener::accept(&mut self.inner).await;
            let local = stream.local_addr().ok();
            if (self.rule)(local, peer) {
                return (stream, peer);
            }
            drop(stream);
            if let Some(more) = self.closed.note(self.clock.monotonic()) {
                tracing::warn!(
                    local = local.map(tracing::field::display),
                    remote = %peer,
                    closed_since_last_log = more,
                    "closed a connection outside the private network"
                );
            }
        }
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }
}

/// Container, virtual machine and Kubernetes networks have private addresses
/// that only this machine reaches. Docker's bridges are `br-` and twelve hex
/// digits; a host bridge such as `br0` or `vmbr0` carries the LAN address.
fn is_virtual(name: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "docker",
        "veth",
        "virbr",
        "vmnet",
        "vboxnet",
        "vEthernet",
        "podman",
        "cni",
        "flannel",
        "cali",
        "tunl",
        "kube-ipvs",
        "lxcbr",
        "lxdbr",
    ];
    // Host sides of systemd-nspawn's and NixOS's containers.
    const LINUX_PREFIXES: &[&str] = &["ve-", "vb-", "vz-"];
    let docker_bridge = name.strip_prefix("br-").is_some_and(|id| {
        id.len() == 12 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    });
    // macOS names a virtual machine's bridge `bridge100` and up.
    let vm_bridge = name.strip_prefix("bridge").is_some_and(|rest| {
        let mut digits = rest.bytes();
        matches!(digits.next(), Some(b'1'..=b'9'))
            && digits.next().is_some_and(|b| b.is_ascii_digit())
            && digits.next().is_some_and(|b| b.is_ascii_digit())
    });
    docker_bridge
        || vm_bridge
        || PREFIXES.iter().any(|prefix| name.starts_with(prefix))
        || cfg!(target_os = "linux") && LINUX_PREFIXES.iter().any(|prefix| name.starts_with(prefix))
}

/// Of the addresses of the interfaces, in their order, the one another device
/// on the network uses; loopback when there is none.
fn choose(interfaces: &[(String, Ipv4Addr)]) -> Ipv4Addr {
    // A `br-` bridge that is not Docker's may be cut off from everything.
    let mut listed: Vec<_> = interfaces.iter().collect();
    listed.sort_by_key(|(name, _)| name.starts_with("br-"));
    let reachable: Vec<Ipv4Addr> = listed
        .into_iter()
        .filter(|(name, address)| {
            !is_virtual(name) && !address.is_loopback() && is_private((*address).into())
        })
        .map(|(_, address)| *address)
        .collect();
    // 198.18.0.0/15 is what proxies make up addresses in.
    let made_up = |address: &Ipv4Addr| matches!(address.octets(), [198, 18 | 19, ..]);
    let mut real: Vec<Ipv4Addr> = reachable.iter().copied().filter(|a| !made_up(a)).collect();
    if real.is_empty() {
        real = reachable;
    }
    // A tailnet address reaches fewer devices than the LAN's.
    let shared = |address: &&Ipv4Addr| matches!(address.octets(), [100, 64..=127, ..]);
    real.iter()
        .find(|address| !shared(address))
        .or_else(|| real.first())
        .copied()
        .unwrap_or(Ipv4Addr::LOCALHOST)
}

/// Node lists only interfaces that are up and have a link; an unplugged one with
/// a fixed address is of no use to anybody.
fn can_pass(state: InterfaceOperationalState) -> bool {
    use InterfaceOperationalState::{Down, LowerLayerDown, NotPresent};
    !matches!(state, Down | LowerLayerDown | NotPresent)
}

/// The address other devices are to use, from the machine's interfaces.
///
/// Several addresses of one interface are taken lowest first; Node takes them
/// in the kernel's order, which `sysinfo` does not keep.
pub(crate) fn address() -> Ipv4Addr {
    let networks = sysinfo::Networks::new_with_refreshed_list();
    let mut interfaces: Vec<(u32, String, Ipv4Addr)> = networks
        .iter()
        .filter(|(_, data)| can_pass(data.operational_state()))
        .flat_map(|(name, data)| {
            // The kernel's order, which upstream takes.
            let index = std::fs::read_to_string(format!("/sys/class/net/{name}/ifindex"))
                .ok()
                .and_then(|index| index.trim().parse().ok())
                .unwrap_or(0);
            data.ip_networks()
                .iter()
                .filter_map(move |network| match network.addr {
                    IpAddr::V4(address) => Some((index, name.clone(), address)),
                    IpAddr::V6(_) => None,
                })
        })
        .collect();
    interfaces.sort();
    let interfaces: Vec<_> = interfaces
        .into_iter()
        .map(|(_, name, address)| (name, address))
        .collect();
    choose(&interfaces)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use talia_prims::ManualClock;
    use tokio::io::AsyncReadExt as _;

    use super::*;

    #[tokio::test]
    async fn a_refused_connection_is_closed_and_the_next_one_served() {
        fn all_but_the_first(_: Option<SocketAddr>, _: SocketAddr) -> bool {
            static SEEN: AtomicBool = AtomicBool::new(false);
            SEEN.swap(true, Ordering::SeqCst)
        }
        let inner = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = inner.local_addr().unwrap();
        let clock = Arc::new(ManualClock::at(0));
        let mut listener = PrivateOnly::new(inner, clock, all_but_the_first);
        let accepting = tokio::spawn(async move { listener.accept().await.1 });
        let mut refused = TcpStream::connect(at).await.unwrap();
        // It is closed without a byte.
        assert_eq!(refused.read(&mut [0; 1]).await.unwrap_or(0), 0);
        let served = TcpStream::connect(at).await.unwrap();
        assert_eq!(accepting.await.unwrap(), served.local_addr().unwrap());
    }

    #[test]
    fn only_private_addresses_of_ipv4_are_served() {
        let private = |text: &str| is_private(text.parse().unwrap());
        for address in [
            "127.0.0.1",
            "127.9.9.9",
            "10.1.2.3",
            "100.64.0.1",
            "100.127.255.255",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.2",
            "198.18.0.1",
            "::ffff:192.168.1.2",
        ] {
            assert!(private(address), "{address}");
        }
        for address in [
            "8.8.8.8",
            "100.63.255.255",
            "100.128.0.1",
            "172.15.0.1",
            "172.32.0.1",
            "192.169.0.1",
            "198.20.0.1",
            "169.254.1.1",
            "224.0.0.1",
            "::1",
            "fd7a:115c:a1e0::1",
            "::ffff:8.8.8.8",
            "2001:db8::1",
        ] {
            assert!(!private(address), "{address}");
        }
    }

    #[test]
    fn both_ends_must_be_private() {
        let at = |text: &str| -> SocketAddr { text.parse().unwrap() };
        let (near, far) = (at("10.0.0.2:4773"), at("192.168.1.9:5000"));
        assert!(accepts(Some(near), far));
        assert!(!accepts(Some(near), at("203.0.113.5:5000")));
        assert!(!accepts(Some(at("203.0.113.5:4773")), far));
        assert!(!accepts(None, far));
    }

    #[test]
    fn an_interface_without_a_link_is_left_out() {
        use InterfaceOperationalState as State;
        for state in [State::Up, State::Unknown, State::Dormant] {
            assert!(can_pass(state), "{state}");
        }
        for state in [State::Down, State::LowerLayerDown, State::NotPresent] {
            assert!(!can_pass(state), "{state}");
        }
    }

    #[test]
    fn closed_connections_are_logged_once_a_minute() {
        let mut closed = Closed::default();
        let at = Duration::from_secs;
        assert_eq!(closed.note(at(5)), Some(0));
        assert_eq!(closed.note(at(6)), None);
        assert_eq!(closed.note(at(64)), None);
        assert_eq!(closed.note(at(65)), Some(2));
        assert_eq!(closed.note(at(200)), Some(0));
    }

    #[test]
    fn the_told_address_is_the_lan_s() {
        let choose = |interfaces: &[(&str, &str)]| {
            let interfaces: Vec<_> = interfaces
                .iter()
                .map(|(name, address)| ((*name).to_owned(), address.parse().unwrap()))
                .collect();
            choose(&interfaces).to_string()
        };
        assert_eq!(choose(&[("lo", "127.0.0.1")]), "127.0.0.1");
        assert_eq!(
            choose(&[
                ("docker0", "172.17.0.1"),
                ("br-0123456789ab", "172.18.0.1"),
                ("veth12", "10.9.0.1"),
                ("tailscale0", "100.101.102.103"),
                ("eth0", "192.168.1.5"),
            ]),
            "192.168.1.5"
        );
        // A public address is not offered; the tailnet's then is.
        assert_eq!(
            choose(&[("eth0", "203.0.113.7"), ("tailscale0", "100.101.102.103")]),
            "100.101.102.103"
        );
        assert_eq!(
            choose(&[("tun0", "198.18.0.1"), ("wlan0", "10.0.0.7")]),
            "10.0.0.7"
        );
        assert_eq!(
            choose(&[("br-lan", "10.0.0.1"), ("eth0", "10.0.0.2")]),
            "10.0.0.2"
        );
        assert_eq!(choose(&[("br0", "10.0.0.1")]), "10.0.0.1");
        assert_eq!(choose(&[("eth0", "203.0.113.7")]), "127.0.0.1");
        assert_eq!(
            choose(&[("eth0", "192.168.1.5"), ("eth0", "10.0.0.1")]),
            "192.168.1.5"
        );
    }
}
