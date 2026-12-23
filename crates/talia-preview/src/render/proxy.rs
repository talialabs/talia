//! The only way out a drawn page has: a SOCKS5 proxy on loopback that
//! connects to public addresses and nothing else (`publicProxy.ts`).
//! Security-relevant.
//!
//! Chrome is told to send everything here, loopback too. A name is resolved
//! here, every address it has is checked, and only checked addresses are
//! connected to, so a name cannot change between the check and the use. The
//! addresses this machine holds are refused even where they are public.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use nix::ifaddrs::getifaddrs;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{JoinHandle, JoinSet};

const fn v4(a: u8, b: u8, c: u8, d: u8, prefix: u32) -> (Ipv4Addr, u32) {
    (Ipv4Addr::new(a, b, c, d), prefix)
}

const fn v6(first: u16, second: u16, third: u16, prefix: u32) -> (Ipv6Addr, u32) {
    (Ipv6Addr::new(first, second, third, 0, 0, 0, 0, 0), prefix)
}

/// Clash and Mihomo answer fake-IP DNS from here.
const FAKE_IP: (Ipv4Addr, u32) = v4(198, 18, 0, 0, 15);

/// This host, private and shared networks, link-local, multicast and above.
const LOCAL_V4: &[(Ipv4Addr, u32)] = &[
    v4(0, 0, 0, 0, 8),
    v4(10, 0, 0, 0, 8),
    v4(100, 64, 0, 0, 10),
    v4(127, 0, 0, 0, 8),
    v4(169, 254, 0, 0, 16),
    v4(172, 16, 0, 0, 12),
    v4(192, 168, 0, 0, 16),
    FAKE_IP,
    v4(224, 0, 0, 0, 3),
];

/// The same in IPv6, and the ranges that carry an IPv4 address which a
/// translator may route without looking.
const LOCAL_V6: &[(Ipv6Addr, u32)] = &[
    v6(0, 0, 0, 96),
    v6(0x64, 0xff9b, 1, 48),
    v6(0x2001, 0, 0, 32),
    v6(0xfc00, 0, 0, 7),
    v6(0xfe80, 0, 0, 10),
    v6(0xff00, 0, 0, 8),
];

/// How many refused fake-IP names a render says something about.
const FAKE_IP_HOSTS: usize = 3;

/// How long one address of several may take before the next is tried.
const ATTEMPT: Duration = Duration::from_millis(250);
const AFTER_A_FAILED_ACCEPT: Duration = Duration::from_millis(50);

fn in_v4(address: Ipv4Addr, (network, prefix): (Ipv4Addr, u32)) -> bool {
    let mask = u32::MAX.checked_shl(32 - prefix).unwrap_or(0);
    address.to_bits() & mask == network.to_bits() & mask
}

fn in_v6(address: Ipv6Addr, (network, prefix): (Ipv6Addr, u32)) -> bool {
    let mask = u128::MAX.checked_shl(128 - prefix).unwrap_or(0);
    address.to_bits() & mask == network.to_bits() & mask
}

/// The IPv4 address a NAT64 or 6to4 address stands for.
fn embedded(address: Ipv6Addr) -> Option<Ipv4Addr> {
    let parts = address.segments();
    let joined = |high: u16, low: u16| {
        let ([a, b], [c, d]) = (high.to_be_bytes(), low.to_be_bytes());
        Ipv4Addr::new(a, b, c, d)
    };
    match parts {
        [0x64, 0xff9b, 0, 0, 0, 0, high, low] => Some(joined(high, low)),
        [0x2002, high, low, ..] => Some(joined(high, low)),
        _ => None,
    }
}

/// Whether a page may not reach `address`, on a machine that holds `own`.
fn is_local(address: IpAddr, own: &[IpAddr]) -> bool {
    // `::ffff:a.b.c.d` is that IPv4 address.
    let address = address.to_canonical();
    if own.iter().any(|held| held.to_canonical() == address) {
        return true;
    }
    match address {
        IpAddr::V4(address) => LOCAL_V4.iter().any(|net| in_v4(address, *net)),
        IpAddr::V6(address) => {
            LOCAL_V6.iter().any(|net| in_v6(address, *net))
                || embedded(address).is_some_and(|inner| is_local(inner.into(), own))
        }
    }
}

/// The addresses of this machine's interfaces.
fn own_addresses() -> io::Result<Vec<IpAddr>> {
    let interfaces = getifaddrs()?;
    Ok(interfaces
        .filter_map(|interface| {
            let address = interface.address?;
            if let Some(address) = address.as_sockaddr_in() {
                return Some(IpAddr::V4(address.ip()));
            }
            Some(IpAddr::V6(address.as_sockaddr_in6()?.ip()))
        })
        .collect())
}

/// The check as it is made: nothing passes while the machine's own addresses
/// cannot be read.
pub(super) fn refused(address: IpAddr) -> bool {
    own_addresses().map_or(true, |own| is_local(address, &own))
}

/// A host that is an address already.
fn literal(host: &str) -> Option<IpAddr> {
    if let Ok(address) = host.parse::<Ipv4Addr>() {
        return Some(address.into());
    }
    let bare = host.split_once('%').map_or(host, |(bare, _zone)| bare);
    bare.parse::<Ipv6Addr>().ok().map(IpAddr::from)
}

/// What a client asks for.
#[derive(Debug, PartialEq, Eq)]
struct Asked {
    command: u8,
    host: String,
    port: u16,
    /// Bytes of the request; what follows is for the other end.
    used: usize,
}

#[derive(Debug, PartialEq, Eq)]
enum Request {
    Short,
    Bad,
    Asked(Asked),
}

fn read_request(data: &[u8]) -> Request {
    let [version, command, reserved, kind, first, ..] = *data else {
        return Request::Short;
    };
    if version != 5 || reserved != 0 {
        return Request::Bad;
    }
    let used = match kind {
        1 => 10,
        3 => 7 + usize::from(first),
        4 => 22,
        _ => return Request::Bad,
    };
    let Some(request) = data.get(..used) else {
        return Request::Short;
    };
    let (address, port) = request[4..].split_at(used - 6);
    let host = match kind {
        1 => address
            .iter()
            .map(u8::to_string)
            .collect::<Vec<_>>()
            .join("."),
        // Without its length; a name's bytes are taken one for one.
        3 => address[1..].iter().map(|&byte| char::from(byte)).collect(),
        _ => address
            .chunks(2)
            .map(|pair| format!("{:x}", u16::from_be_bytes([pair[0], pair[1]])))
            .collect::<Vec<_>>()
            .join(":"),
    };
    Request::Asked(Asked {
        command,
        host,
        port: u16::from_be_bytes([port[0], port[1]]),
        used,
    })
}

pub(super) type Refuses = Arc<dyn Fn(IpAddr) -> bool + Send + Sync>;
type FakeIps = Arc<Mutex<Vec<(String, IpAddr)>>>;

/// Success, refused by rule, command unsupported (RFC 1928).
const SUCCEEDED: u8 = 0;
const REFUSED: u8 = 2;
const UNSUPPORTED: u8 = 7;

fn reply(code: u8) -> [u8; 10] {
    [5, code, 0, 1, 0, 0, 0, 0, 0, 0]
}

/// Every address of `host`, if each of them may be reached.
async fn public_addresses(
    host: &str,
    port: u16,
    refuses: &Refuses,
    fake_ips: &FakeIps,
) -> Option<Vec<IpAddr>> {
    let addresses: Vec<IpAddr> = match literal(host) {
        Some(address) => vec![address],
        None => tokio::net::lookup_host((host, port))
            .await
            .map(|found| found.map(|at| at.ip()).collect())
            .unwrap_or_default(),
    };
    judged(host, addresses, refuses, fake_ips)
}

/// `addresses`, which `host` resolved to, unless one of them is refused.
fn judged(
    host: &str,
    addresses: Vec<IpAddr>,
    refuses: &Refuses,
    fake_ips: &FakeIps,
) -> Option<Vec<IpAddr>> {
    let first = *addresses.first()?;
    if !addresses.iter().any(|&address| refuses(address)) {
        return Some(addresses);
    }
    let fake = literal(host).is_none()
        && addresses
            .iter()
            .all(|address| matches!(address, IpAddr::V4(v4) if in_v4(*v4, FAKE_IP)));
    if fake {
        let mut hosts = fake_ips.lock().unwrap_or_else(PoisonError::into_inner);
        if hosts.len() < FAKE_IP_HOSTS && !hosts.iter().any(|(name, _)| name == host) {
            hosts.push((host.to_owned(), first));
        }
    }
    None
}

/// Each address in turn, so that a broken IPv6 route does not hide IPv4.
async fn connect(addresses: &[IpAddr], port: u16) -> Option<TcpStream> {
    let (last, earlier) = addresses.split_last()?;
    for &address in earlier {
        let attempt = TcpStream::connect((address, port));
        if let Ok(Ok(stream)) = tokio::time::timeout(ATTEMPT, attempt).await {
            return Some(stream);
        }
    }
    TcpStream::connect((*last, port)).await.ok()
}

async fn more(client: &mut TcpStream, data: &mut Vec<u8>) -> io::Result<()> {
    let mut chunk = [0; 512];
    let read = client.read(&mut chunk).await?;
    if read == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    data.extend_from_slice(&chunk[..read]);
    Ok(())
}

async fn refuse(mut client: TcpStream, code: u8) -> io::Result<()> {
    client.write_all(&reply(code)).await?;
    client.shutdown().await
}

/// One connection, from the greeting to the last byte either side sends.
async fn serve(mut client: TcpStream, refuses: Refuses, fake_ips: FakeIps) -> io::Result<()> {
    let mut data = Vec::new();
    let methods = loop {
        if let [_, count, rest @ ..] = data.as_slice()
            && rest.len() >= usize::from(*count)
        {
            break usize::from(*count);
        }
        more(&mut client, &mut data).await?;
    };
    // Only "no authentication".
    if data[0] != 5 || !data[2..2 + methods].contains(&0) {
        client.write_all(&[5, 0xff]).await?;
        return client.shutdown().await;
    }
    data.drain(..2 + methods);
    client.write_all(&[5, 0]).await?;
    let asked = loop {
        match read_request(&data) {
            Request::Short => more(&mut client, &mut data).await?,
            Request::Bad => return refuse(client, UNSUPPORTED).await,
            Request::Asked(asked) => break asked,
        }
    };
    // CONNECT alone: no listening, no UDP.
    if asked.command != 1 || asked.port == 0 {
        return refuse(client, UNSUPPORTED).await;
    }
    let found = public_addresses(&asked.host, asked.port, &refuses, &fake_ips).await;
    let Some(addresses) = found else {
        return refuse(client, REFUSED).await;
    };
    // What the client sends meanwhile waits in its socket.
    let Some(mut server) = connect(&addresses, asked.port).await else {
        return Ok(());
    };
    client.write_all(&reply(SUCCEEDED)).await?;
    server.write_all(&data[asked.used..]).await?;
    tokio::io::copy_bidirectional(&mut client, &mut server).await?;
    Ok(())
}

/// A proxy that runs until it is dropped, taking its connections along.
pub(super) struct Proxy {
    pub port: u16,
    fake_ips: FakeIps,
    serving: JoinHandle<()>,
}

impl Proxy {
    pub async fn start() -> io::Result<Self> {
        Self::checking(Arc::new(refused)).await
    }

    pub(super) async fn checking(refuses: Refuses) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let port = listener.local_addr()?.port();
        let fake_ips = FakeIps::default();
        let seen = Arc::clone(&fake_ips);
        let serving = tokio::spawn(async move {
            let mut connections = JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => match accepted {
                        Ok((client, _)) => {
                            let (refuses, seen) = (Arc::clone(&refuses), Arc::clone(&seen));
                            connections.spawn(serve(client, refuses, seen));
                        }
                        // Out of file descriptors, say: not at once again.
                        Err(_) => tokio::time::sleep(AFTER_A_FAILED_ACCEPT).await,
                    },
                    Some(_) = connections.join_next() => {}
                }
            }
        });
        Ok(Self {
            port,
            fake_ips,
            serving,
        })
    }

    /// The names refused because fake-IP DNS answered for them.
    pub fn fake_ip_hosts(&self) -> Vec<(String, IpAddr)> {
        self.fake_ips
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.serving.abort();
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    /// What upstream's `publicProxy.ts` decides (`tests/upstream/proxy.record.ts`).
    const RECORDED: &str = include_str!("../../tests/fixtures/proxy.json");

    #[test]
    fn the_same_addresses_are_local_as_upstream_has_it() {
        let recorded: Value = serde_json::from_str(RECORDED).unwrap();
        let own: Vec<IpAddr> = recorded["own"]
            .as_array()
            .unwrap()
            .iter()
            .map(|address| address.as_str().unwrap().parse().unwrap())
            .collect();
        let cases = recorded["addresses"].as_array().unwrap();
        assert!(cases.len() > 60);
        for case in cases {
            let address = case["address"].as_str().unwrap();
            let local = case["local"].as_bool().unwrap();
            let parsed = literal(address).unwrap();
            assert_eq!(is_local(parsed, &own), local, "{address}");
        }
    }

    #[test]
    fn requests_are_read_as_upstream_reads_them() {
        let recorded: Value = serde_json::from_str(RECORDED).unwrap();
        for case in recorded["requests"].as_array().unwrap() {
            let bytes: Vec<u8> = serde_json::from_value(case["bytes"].clone()).unwrap();
            let expected = match &case["read"] {
                Value::String(word) if word == "short" => Request::Short,
                Value::Null => Request::Bad,
                asked => Request::Asked(Asked {
                    command: u8::try_from(asked["command"].as_u64().unwrap()).unwrap(),
                    host: asked["host"].as_str().unwrap().to_owned(),
                    port: u16::try_from(asked["port"].as_u64().unwrap()).unwrap(),
                    used: bytes.len() - usize::try_from(asked["rest"].as_u64().unwrap()).unwrap(),
                }),
            };
            assert_eq!(read_request(&bytes), expected, "{bytes:?}");
        }
    }

    fn request(command: u8, host: &str, port: u16) -> Vec<u8> {
        let mut bytes = vec![5, command, 0];
        match literal(host) {
            Some(IpAddr::V4(address)) => {
                bytes.push(1);
                bytes.extend(address.octets());
            }
            Some(IpAddr::V6(address)) => {
                bytes.push(4);
                bytes.extend(address.octets());
            }
            None => {
                bytes.push(3);
                bytes.push(u8::try_from(host.len()).unwrap());
                bytes.extend(host.bytes());
            }
        }
        bytes.extend(port.to_be_bytes());
        bytes
    }

    /// The reply code for a request, sent along with `early` bytes.
    async fn ask(proxy: &Proxy, request: &[u8], early: &[u8]) -> (u8, TcpStream) {
        let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, proxy.port))
            .await
            .unwrap();
        client.write_all(&[5, 1, 0]).await.unwrap();
        let mut greeting = [0; 2];
        client.read_exact(&mut greeting).await.unwrap();
        assert_eq!(greeting, [5, 0]);
        client.write_all(&[request, early].concat()).await.unwrap();
        let mut reply = [0; 10];
        client.read_exact(&mut reply).await.unwrap();
        (reply[1], client)
    }

    #[tokio::test]
    async fn nothing_on_this_machine_or_its_networks_is_reached() {
        let listener = TcpListener::bind("0.0.0.0:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let proxy = Proxy::start().await.unwrap();
        let mut hosts: Vec<String> = [
            "127.0.0.1",
            "0.0.0.0",
            "localhost",
            "127.1",
            "0x7f000001",
            "::1",
            "::ffff:127.0.0.1",
            "64:ff9b::7f00:1",
            "10.1.2.3",
            "100.100.100.100",
            "169.254.169.254",
            "192.168.1.1",
            "fd00::1",
        ]
        .map(str::to_owned)
        .to_vec();
        // Whatever this machine holds, a public address of its own included.
        hosts.extend(own_addresses().unwrap().iter().map(IpAddr::to_string));
        for host in &hosts {
            let (code, _) = ask(&proxy, &request(1, host, port), b"").await;
            assert_eq!(code, REFUSED, "{host}");
        }
        for (command, port) in [(1, 0), (2, port), (3, port)] {
            let (code, _) = ask(&proxy, &request(command, "1.1.1.1", port), b"").await;
            assert_eq!(code, UNSUPPORTED, "{command} {port}");
        }
        let reached = tokio::time::timeout(Duration::ZERO, listener.accept()).await;
        assert!(reached.is_err(), "{reached:?}");
    }

    #[tokio::test]
    async fn a_client_that_wants_authentication_is_turned_away() {
        let proxy = Proxy::start().await.unwrap();
        let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, proxy.port))
            .await
            .unwrap();
        client.write_all(&[5, 1, 2]).await.unwrap();
        let mut said = Vec::new();
        client.read_to_end(&mut said).await.unwrap();
        assert_eq!(said, [5, 0xff]);
    }

    #[tokio::test]
    async fn an_allowed_address_is_relayed_from_the_first_byte() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let proxy = Proxy::checking(Arc::new(|_| false)).await.unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut said = [0; 4];
            socket.read_exact(&mut said).await.unwrap();
            socket.write_all(&said).await.unwrap();
        });
        let (code, mut client) = ask(&proxy, &request(1, "127.0.0.1", port), b"ping").await;
        assert_eq!(code, SUCCEEDED);
        let mut answer = Vec::new();
        client.read_to_end(&mut answer).await.unwrap();
        assert_eq!(answer, b"ping");
        server.await.unwrap();
        // It ends with its owner.
        let at = (Ipv4Addr::LOCALHOST, proxy.port);
        drop(proxy);
        tokio::task::yield_now().await;
        assert!(TcpStream::connect(at).await.is_err());
    }

    #[test]
    fn one_refused_address_refuses_the_name() {
        let refuses: Refuses = Arc::new(refused);
        let fake_ips = FakeIps::default();
        let public: IpAddr = Ipv4Addr::new(93, 184, 215, 14).into();
        let private: IpAddr = Ipv4Addr::new(192, 168, 0, 7).into();
        let judge =
            |addresses: &[IpAddr]| judged("two.example", addresses.to_vec(), &refuses, &fake_ips);
        assert_eq!(judge(&[public]), Some(vec![public]));
        for addresses in [[public, private], [private, public]] {
            assert_eq!(judge(&addresses), None);
        }
        assert!(fake_ips.lock().unwrap().is_empty());
    }
}
