//! A port of the server's machine on this one (`LoopbackTunnel.ts`): a listener on this machine's
//! loopback, each of whose connections rides one socket to the server's `/api/preview/tunnel`.
//!
//! This opens a way to another machine, so all of it is here. The listener is on `127.0.0.1` only
//! and, on Linux and macOS, serves only processes of this user; it takes at most
//! [`MOST_CONNECTIONS`] at once. The token goes to the server that gave it and to no other. It ends
//! when the caller drops its sender: when it is stopped, when the session is over, and with the
//! client. A dropped connection does not end it: it serves again once the server is back.

use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::error::Error as SocketError;

use crate::browser::stream::Seen;
use crate::store::Session;
use crate::transport::{self, Trust};

/// Set by the server when it reached the port and nothing listens.
const PORT_REFUSED: &str = "x-t3-tunnel-port-refused";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
#[cfg(target_os = "macos")]
const OWNER_TIMEOUT: Duration = Duration::from_secs(5);
const MOST_CONNECTIONS: usize = 64;
const EPHEMERAL_ATTEMPTS: usize = 8;
const CHUNK: usize = 64 * 1024;
const FIRST_WAIT: Duration = Duration::from_secs(1);
const LONGEST_WAIT: Duration = Duration::from_secs(30);

/// What is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Forward {
    /// Whether the server's loopback is this machine's, so that forwarding would only loop.
    /// Asked again until it is known.
    Probe,
    /// This port of the server's machine, until the sender is dropped.
    Port(u16),
    /// [`Forward::Port`] without asking whose machine it is: a test's server is this one.
    #[cfg(feature = "testing")]
    Unprobed(u16),
}

/// What it has to say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Told {
    /// The answer to [`Forward::Probe`].
    Shares(bool),
    /// The port of this machine that is listened on.
    Listening(u16),
    Failed(Why),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// The server runs on this computer.
    SameMachine,
    /// The server could not be asked.
    Unreachable,
    /// No port of this machine could be listened on.
    Listen(String),
}

impl Told {
    fn seen(&self) -> Seen {
        Seen::Said(match self {
            Self::Shares(shares) => json!({ "shares": shares }),
            Self::Listening(port) => json!({ "listening": port }),
            Self::Failed(Why::SameMachine) => json!({"failed": "same-machine"}),
            Self::Failed(Why::Unreachable) => json!({"failed": "unreachable"}),
            Self::Failed(Why::Listen(error)) => json!({"failed": "listen", "error": error}),
        })
    }

    #[must_use]
    pub fn read(value: &Value) -> Option<Self> {
        if let Some(shares) = value["shares"].as_bool() {
            return Some(Self::Shares(shares));
        }
        if let Some(port) = value["listening"].as_u64() {
            return u16::try_from(port).ok().map(Self::Listening);
        }
        Some(Self::Failed(match value["failed"].as_str()? {
            "same-machine" => Why::SameMachine,
            "unreachable" => Why::Unreachable,
            _ => Why::Listen(value["error"].as_str()?.to_owned()),
        }))
    }
}

/// The words of the web app for why `port` is not forwarded.
#[must_use]
pub fn why(why: &Why, port: u16) -> String {
    match why {
        Why::SameMachine => format!(
            "This environment runs on this computer, so localhost:{port} already reaches it."
        ),
        Why::Unreachable => {
            "This environment can't be reached right now. Try again once it reconnects.".to_owned()
        }
        Why::Listen(error) => error.clone(),
    }
}

type Socket = tokio_tungstenite::WebSocketStream<Box<dyn transport::Stream>>;

#[derive(Debug)]
enum Undialled {
    /// The server was reached and nothing listens on that port there.
    Refused,
    Unreachable,
}

struct Server {
    session: Session,
    trust: Trust,
}

impl Server {
    /// A socket to `port` of the server's machine.
    async fn dial(&self, port: u16) -> Result<Socket, Undialled> {
        let dialling = self.dialling(port);
        let dialled = tokio::time::timeout(CONNECT_TIMEOUT, dialling).await;
        dialled.unwrap_or(Err(Undialled::Unreachable))
    }

    async fn dialling(&self, port: u16) -> Result<Socket, Undialled> {
        let unreachable = |_| Undialled::Unreachable;
        // Another server at the same address must not get the token.
        let environment =
            crate::http::environment_trusting(&self.session.origin, &self.trust).await;
        let environment = environment.map_err(|_| Undialled::Unreachable)?;
        if environment.environment_id != self.session.environment_id {
            return Err(Undialled::Unreachable);
        }
        let address = format!("{}/api/preview/tunnel?port={port}", self.session.origin);
        let url = url::Url::parse(&address).map_err(|_| Undialled::Unreachable)?;
        // `http` to `ws`, `https` to `wss`.
        let request = address.replacen("http", "ws", 1).into_client_request();
        let mut request = request.map_err(|_| Undialled::Unreachable)?;
        let bearer = format!("Bearer {}", self.session.token).parse();
        let bearer = bearer.map_err(|_| Undialled::Unreachable)?;
        request.headers_mut().insert("authorization", bearer);
        let stream = transport::open(&url, &self.trust)
            .await
            .map_err(unreachable)?;
        match tokio_tungstenite::client_async(request, stream).await {
            Ok((socket, _)) => Ok(socket),
            Err(SocketError::Http(answer)) if answer.headers().contains_key(PORT_REFUSED) => {
                Err(Undialled::Refused)
            }
            Err(_) => Err(Undialled::Unreachable),
        }
    }

    /// Whether the server's loopback is this one: a nonce is sent through the tunnel to a probe
    /// that listens here. `Err` while that cannot be told.
    async fn shares_loopback(&self) -> Result<bool, Why> {
        let probe = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await;
        let probe = probe.map_err(|error| Why::Listen(error.to_string()))?;
        let port = probe
            .local_addr()
            .map_err(|error| Why::Listen(error.to_string()))?
            .port();
        let mut socket = match self.dial(port).await {
            Ok(socket) => socket,
            // Proof that the server was reached and has nothing there.
            Err(Undialled::Refused) => return Ok(false),
            Err(Undialled::Unreachable) => return Err(Why::Unreachable),
        };
        let nonce = crate::new_id("probe").into_bytes();
        let sent = socket.send(Message::binary(nonce.clone())).await;
        sent.map_err(|_| Why::Unreachable)?;
        let arrived = async {
            loop {
                let Ok((mut connection, _)) = probe.accept().await else {
                    return;
                };
                let mut received = vec![0; nonce.len()];
                if connection.read_exact(&mut received).await.is_ok() && received == nonce {
                    return;
                }
            }
        };
        let answered = async {
            tokio::select! {
                () = arrived => true,
                // An answer or a close: a service of another machine took the connection.
                () = async { let _ = socket.next().await; } => false,
            }
        };
        let answered = tokio::time::timeout(PROBE_TIMEOUT, answered).await;
        answered.map_err(|_| Why::Unreachable)
    }
}

/// Runs until the sender of `inbox` is dropped, or there is nothing more to say.
pub(crate) async fn run(
    session: Session,
    trust: Trust,
    forward: Forward,
    mut inbox: mpsc::UnboundedReceiver<String>,
    tell: Arc<dyn Fn(Seen) + Send + Sync>,
) {
    let server = Arc::new(Server { session, trust });
    let port = match forward {
        Forward::Probe => {
            let mut wait = FIRST_WAIT;
            loop {
                let asked = tokio::select! {
                    asked = server.shares_loopback() => asked,
                    () = stopped(&mut inbox) => return,
                };
                if let Ok(shares) = asked {
                    tell(Told::Shares(shares).seen());
                    return;
                }
                tokio::select! {
                    () = tokio::time::sleep(wait) => {}
                    () = stopped(&mut inbox) => return,
                }
                wait = (wait * 2).min(LONGEST_WAIT);
            }
        }
        Forward::Port(port) => {
            let asked = tokio::select! {
                asked = server.shares_loopback() => asked,
                () = stopped(&mut inbox) => return,
            };
            let failed = match asked {
                Ok(false) => None,
                Ok(true) => Some(Why::SameMachine),
                Err(why) => Some(why),
            };
            if let Some(why) = failed {
                tell(Told::Failed(why).seen());
                return;
            }
            port
        }
        #[cfg(feature = "testing")]
        Forward::Unprobed(port) => port,
    };
    let listener = match listen(port).await {
        Ok(listener) => listener,
        Err(error) => {
            tell(Told::Failed(Why::Listen(error.to_string())).seen());
            return;
        }
    };
    let Ok(address) = listener.local_addr() else {
        tell(Told::Failed(Why::Listen("The port cannot be read.".to_owned())).seen());
        return;
    };
    tell(Told::Listening(address.port()).seen());
    // Dropped with this task, and the connections with it.
    let mut open = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((connection, client)) => {
                    while open.try_join_next().is_some() {}
                    // Closed at once, so that nobody can queue sockets to the server.
                    if open.len() < MOST_CONNECTIONS {
                        let server = Arc::clone(&server);
                        open.spawn(serve(server, connection, client, address, port));
                    }
                }
                // Out of files, for one: not in a busy circle.
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            },
            () = stopped(&mut inbox) => return,
        }
    }
}

/// Resolves when the caller wants no more.
async fn stopped(inbox: &mut mpsc::UnboundedReceiver<String>) {
    while inbox.recv().await.is_some() {}
}

/// A server of this machine on `::1` or `::` would keep answering `localhost:{port}` in place of a
/// listener on `127.0.0.1`.
async fn served_over_ipv6(port: u16) -> bool {
    for host in [Ipv6Addr::LOCALHOST, Ipv6Addr::UNSPECIFIED] {
        let bound = TcpListener::bind((host, port)).await;
        if bound.is_err_and(|error| error.kind() == io::ErrorKind::AddrInUse) {
            return true;
        }
    }
    false
}

/// The same port when it is free here, else any.
async fn listen(port: u16) -> io::Result<TcpListener> {
    if !served_over_ipv6(port).await
        && let Ok(listener) = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await
    {
        return Ok(listener);
    }
    // The rejected ones stay open until one is kept, so that they are not given again.
    let mut rejected = Vec::new();
    for _ in 0..EPHEMERAL_ATTEMPTS {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let taken = TcpListener::bind((Ipv6Addr::LOCALHOST, listener.local_addr()?.port())).await;
        if taken.is_err_and(|error| error.kind() == io::ErrorKind::AddrInUse) {
            rejected.push(listener);
        } else {
            return Ok(listener);
        }
    }
    Err(io::Error::other(
        "Every ephemeral port tried is already served over IPv6 here.",
    ))
}

/// One connection to the forwarded port.
async fn serve(
    server: Arc<Server>,
    connection: TcpStream,
    client: SocketAddr,
    listener: SocketAddr,
    port: u16,
) {
    // A forwarded port cannot ask who is there, so only this user's processes are served.
    if !own_connection(client, listener).await {
        return;
    }
    let Ok(socket) = server.dial(port).await else {
        return;
    };
    let (mut from_client, mut to_client) = connection.into_split();
    let (mut to_server, mut from_server) = socket.split();
    {
        let down = async {
            while let Some(Ok(message)) = from_server.next().await {
                let bytes = match message {
                    Message::Binary(bytes) => bytes,
                    Message::Text(text) => text.into(),
                    Message::Close(_) => break,
                    _ => continue,
                };
                if to_client.write_all(&bytes).await.is_err() {
                    break;
                }
            }
        };
        let up = async {
            let mut piece = vec![0; CHUNK];
            while let Ok(read @ 1..) = from_client.read(&mut piece).await {
                let message = Message::binary(piece[..read].to_vec());
                if to_server.send(message).await.is_err() {
                    break;
                }
            }
        };
        tokio::select! {
            () = down => {}
            () = up => {}
        }
    }
    let _ = to_server.close().await;
}

/// Whether the other end of a connection is a process of this user. A connection whose owner cannot
/// be read is refused; other systems than Linux and macOS have no such check.
async fn own_connection(client: SocketAddr, listener: SocketAddr) -> bool {
    #[cfg(target_os = "linux")]
    {
        let mut tables = String::new();
        for path in ["/proc/net/tcp", "/proc/net/tcp6"] {
            if let Ok(table) = tokio::fs::read_to_string(path).await {
                tables.push_str(&table);
            }
        }
        let owner = proc_owner(&tables, client, listener);
        owner.is_some() && owner == own_user().await
    }
    #[cfg(target_os = "macos")]
    {
        let at = format!("-iTCP@{}:{}", client.ip(), client.port());
        let sockets = printed("/usr/sbin/lsof", &["-nP", &at, "-F", "un"]).await;
        let owner = sockets.and_then(|sockets| lsof_owner(&sockets, client, listener));
        owner.is_some() && owner == own_user().await
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (client, listener);
        true
    }
}

#[cfg(target_os = "linux")]
async fn own_user() -> Option<u32> {
    use std::os::unix::fs::MetadataExt as _;
    let own = tokio::fs::metadata("/proc/self").await.ok()?;
    Some(own.uid())
}

#[cfg(target_os = "macos")]
async fn own_user() -> Option<u32> {
    printed("/usr/bin/id", &["-u"]).await?.trim().parse().ok()
}

#[cfg(target_os = "macos")]
async fn printed(program: &str, arguments: &[&str]) -> Option<String> {
    let mut command = tokio::process::Command::new(program);
    command
        .args(arguments)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let ran = tokio::time::timeout(OWNER_TIMEOUT, command.output()).await;
    Some(String::from_utf8_lossy(&ran.ok()?.ok()?.stdout).into_owned())
}

/// The user of the row of `/proc/net/tcp{,6}` whose local end is the client and whose remote end is
/// the listener.
#[cfg(any(target_os = "linux", test))]
fn proc_owner(tables: &str, client: SocketAddr, listener: SocketAddr) -> Option<u32> {
    // The address's bytes in the order of the machine, and an IPv4 one also as `::ffff:a.b.c.d`.
    let written = |end: SocketAddr| {
        let SocketAddr::V4(end) = end else {
            return None;
        };
        let address = u32::from_ne_bytes(end.ip().octets());
        let v4 = format!("{address:08X}:{:04X}", end.port());
        let mapped = format!("0000000000000000FFFF0000{v4}");
        Some([v4, mapped])
    };
    let (client, listener) = (written(client)?, written(listener)?);
    tables.lines().find_map(|line| {
        let mut columns = line.split_whitespace().skip(1);
        let (local, remote) = (columns.next()?, columns.next()?);
        let ends =
            |wanted: &[String; 2], at: &str| wanted.iter().any(|one| one.eq_ignore_ascii_case(at));
        if !ends(&client, local) || !ends(&listener, remote) {
            return None;
        }
        // st, queues, timer, retransmits, then the user.
        columns.nth(4)?.parse().ok()
    })
}

/// The owner of the client's socket in `lsof -F un`, which prints a process as `p<pid>` and
/// `u<uid>`, then each of its sockets as `n<local>-><remote>`.
#[cfg(any(target_os = "macos", test))]
fn lsof_owner(output: &str, client: SocketAddr, listener: SocketAddr) -> Option<u32> {
    let socket = format!("n{client}->{listener}");
    let mut owner = None;
    for line in output.lines().map(str::trim) {
        if line.starts_with('p') {
            owner = None;
        } else if let Some(user) = line.strip_prefix('u') {
            owner = user.parse().ok();
        } else if line == socket {
            return owner;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn end(port: u16) -> SocketAddr {
        SocketAddr::from((Ipv4Addr::LOCALHOST, port))
    }

    #[test]
    fn the_owner_of_a_connection_is_read_from_the_table() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid\n\
             0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 1\n\
             1: 0100007F:C350 0100007F:1F90 01 00000000:00000000 00:00000000 00000000  1001        0 2\n";
        assert_eq!(proc_owner(table, end(50_000), end(8080)), Some(1001));
        assert_eq!(proc_owner(table, end(50_001), end(8080)), None);
        let mapped = "  sl  local_address  remote_address  st\n\
             0: 0000000000000000FFFF00000100007F:C350 0000000000000000FFFF00000100007F:1F90 01 \
             00000000:00000000 00:00000000 00000000  502        0 3\n";
        assert_eq!(proc_owner(mapped, end(50_000), end(8080)), Some(502));
    }

    #[test]
    fn the_owner_of_a_connection_is_read_from_lsof() {
        let printed = "p1\nu501\nn127.0.0.1:50000->127.0.0.1:8080\np2\nu502\n\
             n127.0.0.1:50001->127.0.0.1:8080\n";
        assert_eq!(lsof_owner(printed, end(50_000), end(8080)), Some(501));
        assert_eq!(lsof_owner(printed, end(50_001), end(8080)), Some(502));
        assert_eq!(lsof_owner(printed, end(50_002), end(8080)), None);
    }

    #[test]
    fn what_it_says_is_read_back() {
        for told in [
            Told::Shares(false),
            Told::Listening(3000),
            Told::Failed(Why::SameMachine),
            Told::Failed(Why::Unreachable),
            Told::Failed(Why::Listen("no".to_owned())),
        ] {
            let Seen::Said(value) = told.seen() else {
                panic!("said nothing");
            };
            assert_eq!(Told::read(&value), Some(told));
        }
        assert_eq!(
            why(&Why::SameMachine, 3000),
            "This environment runs on this computer, so localhost:3000 already reaches it."
        );
    }
}
