//! The way of a browser's tabs on this computer to `localhost` of a server on another one.
//!
//! The web engine is given a proxy (SOCKS 5) on this machine's loopback for as long as one of its
//! tabs is on such a page. What it asks of `localhost` rides one socket each to the server's
//! `/api/preview/tunnel`, so a page keeps its own address, with its cookies and its sockets. An
//! engine has one proxy for all it asks: other hosts are reached from here, as without it.
//!
//! This is a way into the server's machine, so all of it is here. Every program of this computer
//! can connect to the port, and only who knows the [`Door`]'s key gets a word through: 128 random
//! bits, new for every door, which are given to the engine over its own socket and stand in no
//! command line, no environment, no file and no message. Of the server only loopback is reached, for
//! which the server asks for a right of its own, and of this computer's loopback nothing, whatever a
//! name says it is. The door is shut when the app gives it up, when the session is over, and with
//! the client.

use std::collections::VecDeque;
use std::fmt;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, mpsc, watch};
use tokio::task::JoinSet;
use url::Host;

use super::here::{is_own, is_own_address};
use super::stand_in::{StandIn, Talk, sent_room};
use super::stream::Seen;
use crate::details_card::forward::{carry, own_connection, stopped};
use crate::keys::{Keys, Socket, Unopened};

/// The name that goes with the key: SOCKS wants one.
const NAME: &str = "talia";
/// So long may one take to say the key and where it wants to go.
const GREETING: Duration = Duration::from_secs(5);
/// So long the port of a door that is shut goes to nobody else.
const HELD: Duration = Duration::from_secs(3);
const REACH: Duration = Duration::from_secs(20);
/// Between a host's address and the next one that is tried beside it.
const NEXT_ADDRESS: Duration = Duration::from_millis(250);
const MOST_ADDRESSES: usize = 8;
const MOST_CONNECTIONS: usize = 256;
/// Of those, who has not said the key yet.
const MOST_STRANGERS: usize = 32;
/// Ports whose last refusal is remembered.
const MOST_REFUSED: usize = 64;

const VERSION: u8 = 5;
const WITH_KEY: u8 = 2;
const NO_METHOD: u8 = 0xff;
const CONNECT: u8 = 1;

/// Why nothing of the server's `localhost` came through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// The server was reached, and nothing listens on the port there.
    Nothing,
    /// It is the port of the server itself.
    Own,
    /// The tunnel is switched off in the server's settings.
    Off,
    /// The session has no right to the server's ports.
    MayNot,
    /// The server was not reached.
    Unreachable,
    /// This computer goes to the internet through a proxy, which the door cannot do.
    Proxy,
    /// This computer has no port free for it, or its engine no way to keep other sites out.
    Shut,
}

impl Why {
    /// In words for the person.
    #[must_use]
    pub fn words(self, port: u16) -> String {
        match self {
            Self::Nothing => {
                return format!("Nothing listens on port {port} of the server's computer.");
            }
            Self::Own => "This is the port of the server itself, which no page is given.",
            Self::Off => {
                "The preview tunnel is switched off in the server's settings, under Sharing & \
                 access."
            }
            Self::MayNot => "This device may not reach the ports of the server's computer.",
            Self::Unreachable => {
                "The server can't be reached right now. Try again once it reconnects."
            }
            Self::Proxy => {
                "This computer uses a proxy. Pages on the server's localhost can't be opened here \
                 with one."
            }
            Self::Shut => "This computer can't open the way to the server's localhost.",
        }
        .to_owned()
    }
}

#[derive(Debug, Default)]
struct Told {
    port: Option<u16>,
    refused: VecDeque<(u16, Why)>,
}

/// One such way, for the tabs of one profile. Its clones are the same one.
#[derive(Clone)]
pub struct Door {
    key: Arc<str>,
    told: Arc<Mutex<Told>>,
    names: Option<StandIn>,
    room: Arc<Semaphore>,
}

impl fmt::Debug for Door {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Door")
            .field("told", &self.told)
            .finish_non_exhaustive()
    }
}

impl Default for Door {
    fn default() -> Self {
        Self {
            key: crate::client::random_word().into(),
            told: Arc::default(),
            names: None,
            room: sent_room(),
        }
    }
}

/// Whether both are the same, in a time that does not tell how much of them is.
fn is_same(given: &[u8], key: &[u8]) -> bool {
    let differs = |differs: u8, (one, other): (&u8, &u8)| differs | (one ^ other);
    given.len() == key.len() && std::hint::black_box(given.iter().zip(key).fold(0, differs)) == 0
}

impl Door {
    /// For an engine that asks for the server's `localhost` under these names, and goes to other sites
    /// by itself: nothing but these names is served.
    #[must_use]
    pub fn standing_in(names: StandIn) -> Self {
        Self {
            names: Some(names),
            ..Self::default()
        }
    }

    /// Where the engine finds it, the key with it; none while it does not listen. For the engine
    /// alone.
    #[must_use]
    pub fn address(&self) -> Option<String> {
        let port = self.told().port?;
        Some(format!("socks5://{NAME}:{}@127.0.0.1:{port}", self.key))
    }

    /// Why this port of the server's was not reached the last time; none when it was.
    #[must_use]
    pub fn why(&self, port: u16) -> Option<Why> {
        let told = self.told();
        { told.refused.iter() }
            .find(|(of, _)| *of == port)
            .map(|(_, why)| *why)
    }

    fn told(&self) -> MutexGuard<'_, Told> {
        self.told.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn note(&self, port: u16, why: Option<Why>) {
        let mut told = self.told();
        let refused = &mut told.refused;
        refused.retain(|(of, _)| *of != port);
        refused.extend(why.map(|why| (port, why)));
        if refused.len() > MOST_REFUSED {
            refused.pop_front();
        }
    }

    /// Serves until the sender of `inbox` is dropped or the session is over.
    pub(crate) async fn run(
        self,
        keys: Keys,
        mut inbox: mpsc::UnboundedReceiver<String>,
        tell: Arc<dyn Fn(Seen) + Send + Sync>,
    ) {
        let over = Seen::Over {
            code: 0,
            reason: String::new(),
        };
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await;
        let Some((listener, address)) = { listener.ok() }.and_then(|listener| {
            let address = listener.local_addr().ok()?;
            Some((listener, address))
        }) else {
            tell(over);
            return;
        };
        self.told().port = Some(address.port());
        tell(Seen::Open);
        let session = keys.clone();
        let ended = async {
            tokio::select! {
                () = stopped(&mut inbox) => true,
                () = session.over() => false,
            }
        };
        tokio::pin!(ended);
        let strangers = Arc::new(Semaphore::new(MOST_STRANGERS));
        let (is_open, shut) = watch::channel(());
        // Dropped with this, and the connections with it.
        let mut open = JoinSet::new();
        let is_given_up = loop {
            let came = tokio::select! {
                came = listener.accept() => came,
                is = &mut ended => break is,
            };
            let Ok((mut connection, client)) = came else {
                // Out of files, for one: not in a busy circle.
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            };
            while open.try_join_next().is_some() {}
            // Closed at once where there are too many, so that nobody can queue here.
            let Ok(stranger) = Arc::clone(&strangers).try_acquire_owned() else {
                continue;
            };
            if open.len() >= MOST_CONNECTIONS {
                continue;
            }
            let (door, keys, shut) = (self.clone(), keys.clone(), shut.clone());
            open.spawn(async move {
                // Other users of this computer do not even get to try a key.
                if !own_connection(client, address).await {
                    return;
                }
                let asked = tokio::time::timeout(GREETING, door.greet(&mut connection)).await;
                drop(stranger);
                if let Ok(Ok(Some((host, port)))) = asked {
                    // One that hangs up in the middle is no fault.
                    let _ = door.serve(&keys, connection, (&host, port), shut).await;
                }
            });
        };
        // What led to the server ends, and nobody comes in any more.
        self.told().port = None;
        drop(is_open);
        if !is_given_up {
            open.abort_all();
            tell(over);
        }
        // The port is still held until the engine must have heard of it: who had it next would be told
        // the key, and could answer in a site's place.
        let turns_away = async {
            while listener.accept().await.is_ok() {}
            std::future::pending::<()>().await;
        };
        let _ = tokio::time::timeout(HELD, turns_away).await;
        drop(listener);
        // Another site's socket is not broken off by it.
        while open.join_next().await.is_some() {}
    }

    /// Hears the key and what is wanted. None for one who does not know it, or wants what is not
    /// done here.
    async fn greet(&self, connection: &mut TcpStream) -> io::Result<Option<(Host, u16)>> {
        let [version, count] = read(connection).await?;
        if version != VERSION {
            return Ok(None);
        }
        let mut methods = vec![0; count.into()];
        connection.read_exact(&mut methods).await?;
        if !methods.contains(&WITH_KEY) {
            connection.write_all(&[VERSION, NO_METHOD]).await?;
            return Ok(None);
        }
        connection.write_all(&[VERSION, WITH_KEY]).await?;
        let [_, length] = read(connection).await?;
        let mut name = vec![0; length.into()];
        connection.read_exact(&mut name).await?;
        let [length] = read(connection).await?;
        let mut key = vec![0; length.into()];
        connection.read_exact(&mut key).await?;
        if !(is_same(&key, self.key.as_bytes()) && name == NAME.as_bytes()) {
            connection.write_all(&[1, 1]).await?;
            return Ok(None);
        }
        connection.write_all(&[1, 0]).await?;

        let [_, does, _, kind] = read(connection).await?;
        let host = match kind {
            1 => Some(Host::Ipv4(read::<4>(connection).await?.into())),
            4 => Some(Host::Ipv6(read::<16>(connection).await?.into())),
            3 => {
                let [length] = read(connection).await?;
                let mut name = vec![0; length.into()];
                connection.read_exact(&mut name).await?;
                // As in an address, where a number is one however it is written.
                { String::from_utf8(name).ok() }.and_then(|name| Host::parse(&name).ok())
            }
            _ => None,
        };
        let Some(host) = host else {
            answer(connection, 8).await?;
            return Ok(None);
        };
        let port = u16::from_be_bytes(read(connection).await?);
        if does != CONNECT {
            answer(connection, 7).await?;
            return Ok(None);
        }
        Ok(Some((host, port)))
    }

    async fn serve(
        &self,
        keys: &Keys,
        mut connection: TcpStream,
        (host, port): (&Host, u16),
        mut shut: watch::Receiver<()>,
    ) -> io::Result<()> {
        if let Some(names) = &self.names
            && !matches!(host, Host::Domain(name) if names.host(name).is_some())
        {
            return answer(&mut connection, 2).await;
        }
        // No system knows such a name, and the engine's rules need not know it either.
        if matches!(host, Host::Domain(name) if name.ends_with("..")) {
            return answer(&mut connection, 4).await;
        }
        let is_the_servers = match host {
            Host::Domain(name) => is_own(&Host::Domain(name.as_str())),
            Host::Ipv4(ip) => is_own_address((*ip).into()),
            Host::Ipv6(ip) => is_own_address((*ip).into()),
        };
        if is_the_servers {
            match dial(keys, port).await {
                Ok((socket, over)) => {
                    self.note(port, None);
                    answer(&mut connection, 0).await?;
                    let talk = { self.names.clone() }
                        .map(|names| Talk::new(names, Arc::clone(&self.room)));
                    tokio::select! {
                        () = carry(connection, socket, talk.as_ref()) => {}
                        // Its sender is gone.
                        _ = shut.changed() => {}
                        // The person signed out, though the door may stay for a paired way.
                        () = over.over() => {}
                    }
                }
                Err(why) => {
                    // Before the engine hears of it, which has a word less for it.
                    self.note(port, Some(why));
                    answer(&mut connection, if why == Why::Nothing { 5 } else { 1 }).await?;
                }
            }
            return Ok(());
        }
        let reached = tokio::time::timeout(REACH, reach(host, port)).await;
        match reached.unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into())) {
            Ok(mut there) => {
                answer(&mut connection, 0).await?;
                tokio::io::copy_bidirectional(&mut connection, &mut there).await?;
                Ok(())
            }
            Err(error) => answer(&mut connection, code(&error)).await,
        }
    }
}

async fn read<const N: usize>(connection: &mut TcpStream) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    connection.read_exact(&mut bytes).await?;
    Ok(bytes)
}

/// 0 for a way that is open. The address it has is nobody's business.
async fn answer(connection: &mut TcpStream, code: u8) -> io::Result<()> {
    let told = [VERSION, code, 0, 1, 0, 0, 0, 0, 0, 0];
    connection.write_all(&told).await
}

/// What of SOCKS's few words is nearest.
fn code(error: &io::Error) -> u8 {
    match error.kind() {
        io::ErrorKind::PermissionDenied => 2,
        io::ErrorKind::NetworkUnreachable => 3,
        io::ErrorKind::HostUnreachable | io::ErrorKind::NotFound | io::ErrorKind::TimedOut => 4,
        io::ErrorKind::ConnectionRefused => 5,
        _ => 1,
    }
}

/// A socket to this port of the server's machine, and what it goes over: it ends with that, whatever
/// other way there is by then.
async fn dial(keys: &Keys, port: u16) -> Result<(Socket, Keys), Why> {
    let path = format!("/api/preview/tunnel?port={port}");
    // A page loads on when the connection comes back soon, as after sleep.
    let opening = async {
        let _ = keys.connected().await;
        let keys = keys.pinned();
        let socket = keys.socket(&path, true).await?;
        Ok::<_, Unopened>((socket, keys))
    };
    match tokio::time::timeout(REACH, opening).await {
        Ok(Ok(opened)) => Ok(opened),
        Ok(Err(why)) => Err(match why {
            Unopened::NothingThere => Why::Nothing,
            Unopened::OwnPort => Why::Own,
            Unopened::TunnelOff => Why::Off,
            Unopened::SignIn(_) => Why::MayNot,
            _ => Why::Unreachable,
        }),
        Err(_) => Err(Why::Unreachable),
    }
}

/// Those of a host's addresses that are not this computer's own, which is what a name may say it is
/// to get at what runs here.
fn others(all: impl IntoIterator<Item = IpAddr>) -> Vec<IpAddr> {
    let others = all.into_iter().filter(|ip| !is_own_address(*ip));
    others.take(MOST_ADDRESSES).collect()
}

/// A connection to another host, to one of the very addresses that were looked at.
async fn reach(host: &Host, port: u16) -> io::Result<TcpStream> {
    let found = match host {
        Host::Ipv4(ip) => vec![IpAddr::from(*ip)],
        Host::Ipv6(ip) => vec![IpAddr::from(*ip)],
        Host::Domain(name) => {
            let found = tokio::net::lookup_host((name.as_str(), port)).await;
            // Whatever a system says of a name it does not know.
            let found = found.map_err(|_| io::Error::from(io::ErrorKind::NotFound))?;
            found.map(|at| at.ip()).collect()
        }
    };
    let others = others(found);
    if others.is_empty() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    // One that does not answer holds up the next only so long.
    let mut tried = JoinSet::new();
    for (ip, after) in others.into_iter().zip(0..) {
        tried.spawn(async move {
            tokio::time::sleep(NEXT_ADDRESS * after).await;
            TcpStream::connect(SocketAddr::new(ip, port)).await
        });
    }
    let mut last = io::Error::from(io::ErrorKind::HostUnreachable);
    while let Some(one) = tried.join_next().await {
        match one {
            Ok(Ok(there)) => return Ok(there),
            Ok(Err(error)) => last = error,
            Err(_) => {}
        }
    }
    Err(last)
}

#[cfg(test)]
mod tests {
    use std::net::Ipv6Addr;

    use super::*;

    #[test]
    fn a_name_that_leads_to_this_computer_leads_nowhere() {
        let own: [IpAddr; 5] = [
            Ipv4Addr::LOCALHOST.into(),
            Ipv4Addr::new(127, 8, 9, 10).into(),
            Ipv4Addr::UNSPECIFIED.into(),
            Ipv6Addr::LOCALHOST.into(),
            Ipv4Addr::LOCALHOST.to_ipv6_mapped().into(),
        ];
        let other = IpAddr::from([192, 0, 2, 7]);
        assert_eq!(others(own.into_iter().chain([other])), [other]);
    }

    #[test]
    fn the_key_is_in_nothing_that_is_printed() {
        let door = Door::default();
        door.told().port = Some(4000);
        let address = door.address().expect("an address");
        assert!(address.contains(&*door.key) && door.key.len() == 32);
        assert!(!format!("{door:?}").contains(&*door.key));
        assert_ne!(Door::default().key, door.key);
        assert!(is_same(b"abc", b"abc"));
        assert!(!is_same(b"abd", b"abc") && !is_same(b"ab", b"abc") && !is_same(b"", b"abc"));
    }

    #[test]
    fn the_last_word_on_a_port_is_kept_and_not_too_many() {
        let door = Door::default();
        door.note(3000, Some(Why::Nothing));
        door.note(3000, Some(Why::Off));
        assert_eq!(door.why(3000), Some(Why::Off));
        door.note(3000, None);
        assert_eq!(door.why(3000), None);
        for port in 1..=1000 {
            door.note(port, Some(Why::Nothing));
        }
        assert_eq!(door.told().refused.len(), MOST_REFUSED);
        assert_eq!(door.why(1000), Some(Why::Nothing));
    }
}
