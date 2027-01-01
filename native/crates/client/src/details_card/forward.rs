//! A port of the server's machine on this one (`LoopbackTunnel.ts`): a listener on this machine's
//! loopback, each of whose connections rides one socket to the server's `/api/preview/tunnel`.
//!
//! This opens a way to another machine, so all of it is here. The listener is on `127.0.0.1` only
//! and, on Linux and macOS, serves only processes of this user; it takes at most
//! [`MOST_CONNECTIONS`] at once. The token goes to the server that gave it and to no other. It ends
//! when the caller drops its sender: when it is stopped, when the session is over, and with the
//! client. Over Talia Connect it also ends by itself when the person signs out. A dropped connection
//! does not end it: what comes meanwhile waits for the server as long as it may take to reach it
//! ([`CONNECT_TIMEOUT`]), unless the program gives up before
//! it has said anything.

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

use crate::browser::stand_in::Talk;
use crate::browser::stream::Seen;
use crate::store::keys::{Keys, Socket, Unopened};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(10);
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

#[derive(Debug)]
enum Undialled {
    /// The server was reached and nothing listens on that port there.
    Refused,
    Unreachable,
}

struct Server {
    /// The token stays in them: it goes to the server that gave it and to no other.
    keys: Keys,
}

impl Server {
    /// A socket to `port` of the server's machine, and what it goes over
    /// ([`Keys::socket_when_connected`]).
    async fn dial(&self, port: u16) -> Result<(Socket, Keys), Undialled> {
        let path = format!("/api/preview/tunnel?port={port}");
        let opening = self.keys.socket_when_connected(&path, true);
        match tokio::time::timeout(CONNECT_TIMEOUT, opening).await {
            Ok(Ok(opened)) => Ok(opened),
            Ok(Err(Unopened::NothingThere)) => Err(Undialled::Refused),
            Ok(Err(_)) | Err(_) => Err(Undialled::Unreachable),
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
            Ok((socket, _)) => socket,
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
    keys: Keys,
    forward: Forward,
    inbox: mpsc::UnboundedReceiver<String>,
    tell: Arc<dyn Fn(Seen) + Send + Sync>,
) {
    let session = keys.clone();
    tokio::select! {
        () = serve_port(keys, forward, inbox, tell) => {}
        // Its listener and every connection go with it.
        () = session.over() => {}
    }
}

async fn serve_port(
    keys: Keys,
    forward: Forward,
    mut inbox: mpsc::UnboundedReceiver<String>,
    tell: Arc<dyn Fn(Seen) + Send + Sync>,
) {
    let server = Arc::new(Server { keys });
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
pub(crate) async fn stopped(inbox: &mut mpsc::UnboundedReceiver<String>) {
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
    let dialled = tokio::select! {
        dialled = server.dial(port) => dialled,
        // It holds no place then, and is not served later.
        () = gave_up(&connection) => return,
    };
    let Ok((socket, over)) = dialled else {
        return;
    };
    tokio::select! {
        () = carry(connection, socket, None) => {}
        () = over.over() => {}
    }
}

/// Waits until the program at the other end has closed its side with nothing left to be passed on.
/// One that said something and hung up is not told from one that only has no more to say, so what it
/// said still goes there. Reads nothing of it.
pub(crate) async fn gave_up(connection: &TcpStream) {
    // The end, or an error, comes only once all before it is read.
    if let Ok(1..) = connection.peek(&mut [0]).await {
        std::future::pending::<()>().await;
    }
}

/// Passes on what both ends say until one has said all.
pub(crate) async fn carry(connection: TcpStream, socket: Socket, talk: Option<&Talk>) {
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
                let bytes = talk.map_or(bytes.clone(), |talk| talk.down(&bytes).into());
                if to_client.write_all(&bytes).await.is_err() {
                    return;
                }
            }
            if let Some(talk) = talk {
                let _ = to_client.write_all(&talk.ends()).await;
            }
        };
        let up = async {
            let mut piece = vec![0; CHUNK];
            while let Ok(read @ 1..) = from_client.read(&mut piece).await {
                let sent = &piece[..read];
                let sent = talk.map_or_else(|| sent.to_vec(), |talk| talk.up(sent));
                if sent.is_empty() {
                    continue;
                }
                for part in sent.chunks(CHUNK) {
                    let message = Message::binary(part.to_vec());
                    if to_server.send(message).await.is_err() {
                        return;
                    }
                }
                if let Some(talk) = talk {
                    talk.sent();
                }
            }
        };
        tokio::select! {
            () = down => {}
            () = up => {}
        }
    }
    if let Some(talk) = talk {
        talk.sent();
    }
    // A server that reads no more is not waited for.
    let _ = tokio::time::timeout(CLOSE_TIMEOUT, to_server.close()).await;
}

/// Whether the other end of a connection is a process of this user. A connection whose owner cannot
/// be read is refused; other systems than Linux and macOS have no such check.
pub(crate) async fn own_connection(client: SocketAddr, listener: SocketAddr) -> bool {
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
    use crate::Route;
    use crate::store::Session;
    use crate::store::keys::Gate;
    use crate::transport::Trust;

    fn way_to(listener: &TcpListener) -> Route {
        let origin = format!("http://{}", listener.local_addr().expect("an address"));
        let session = Session {
            origin: origin.clone(),
            environment_id: "mine".to_owned(),
            label: "A box".to_owned(),
            token: "made-up".into(),
        };
        Route::paired(&origin, session)
    }

    async fn listens() -> TcpListener {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await;
        listener.expect("a port")
    }

    /// Reads a request to its end.
    async fn asked(connection: &mut TcpStream) {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(connection.read_u8().await.expect("a request"));
        }
    }

    /// Says who it is, and then opens the socket on the same connection.
    async fn serves_one(listener: TcpListener) {
        let (mut connection, _) = listener.accept().await.expect("a connection");
        asked(&mut connection).await;
        let body = r#"{"environmentId":"mine","label":"A box"}"#;
        let length = body.len();
        let answer = format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n{body}");
        let said = connection.write_all(answer.as_bytes()).await;
        said.expect("said");
        let socket = tokio_tungstenite::accept_async(connection).await;
        socket.expect("a socket");
    }

    /// Asks for a socket as a program's connection does.
    fn dials(gate: &Gate) -> tokio::task::JoinHandle<bool> {
        let server = Server { keys: gate.keys() };
        tokio::spawn(async move { server.dial(3000).await.is_ok() })
    }

    /// As after sleep: the app holds a connection that is dead, and hears of it a moment later.
    #[tokio::test]
    async fn what_was_begun_over_a_way_that_is_dead_goes_on_over_the_next_one() {
        for hangs_up in [false, true] {
            let (dead, there) = (listens().await, listens().await);
            let (first, next) = (way_to(&dead), way_to(&there));
            let mut gate = Gate::by(first.clone(), vec![next.clone()], Trust::default());
            gate.open(first);
            let dialled = dials(&gate);
            let (mut held, _) = dead.accept().await.expect("it tries the first");
            if hangs_up {
                drop(held);
                // That it comes again says that it has seen the failure, before the app has.
                let again = tokio::time::timeout(CONNECT_TIMEOUT, dead.accept()).await;
                (held, _) = again.expect("in time").expect("it tries once more");
            }
            let serves = tokio::spawn(serves_one(there));
            gate.close();
            gate.open(next);
            assert!(dialled.await.expect("an end"), "hangs up: {hangs_up}");
            serves.await.expect("it was asked");
            drop(held);
        }
    }

    /// It was only that one connection, or the machine behind a proxy or a tunnel was away.
    #[tokio::test]
    async fn a_way_that_fails_once_is_tried_again() {
        for says in ["", "502 Bad Gateway", "530 <none>"] {
            let there = listens().await;
            let route = way_to(&there);
            let mut gate = Gate::by(route.clone(), Vec::new(), Trust::default());
            gate.open(route);
            let dialled = dials(&gate);
            let (mut connection, _) = there.accept().await.expect("a connection");
            asked(&mut connection).await;
            if !says.is_empty() {
                let answer = format!("HTTP/1.1 {says}\r\nContent-Length: 0\r\n\r\n");
                let said = connection.write_all(answer.as_bytes()).await;
                said.expect("said");
            }
            drop(connection);
            let serves = tokio::spawn(serves_one(there));
            assert!(dialled.await.expect("an end"), "{says}");
            serves.await.expect("it was asked");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_program_that_gave_up_is_not_waited_for() {
        let listener = listens().await;
        let address = listener.local_addr().expect("an address");
        let mut program = TcpStream::connect(address).await.expect("a connection");
        let (connection, client) = listener.accept().await.expect("the same");
        // There is no connection to the server, and none comes.
        let gate = Gate::by(way_to(&listener), Vec::new(), Trust::default());
        let server = Arc::new(Server { keys: gate.keys() });
        let began = tokio::time::Instant::now();
        let serves = tokio::spawn(serve(server, connection, client, address, 3000));
        // Whose it is has been looked up by then.
        tokio::time::sleep(FIRST_WAIT).await;
        assert!(!serves.is_finished(), "it is there, and waits");
        // Dropped it would stay open while a process that another test starts holds a copy of it.
        program.shutdown().await.expect("closed");
        serves.await.expect("an end");
        assert!(began.elapsed() < CONNECT_TIMEOUT);
    }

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
