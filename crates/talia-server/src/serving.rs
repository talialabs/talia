//! The connections of the HTTP server: which are served (`--lan`'s filter,
//! [`crate::private_network`]) and what one may cost. `axum::serve` closes none
//! and limits nothing, so anybody who reaches the port could hold connections
//! until the process has no file descriptor or memory left.
//!
//! A connection goes by its last request: it is a stranger's until somebody
//! vouched for that ([`BodyDeadline`]). Strangers have so many connections at
//! once ([`Capacity`]). When they hold all of them, a few more are still taken
//! in, to hear who it is, and only stay if it is somebody who is known. Known
//! ones are not counted, and neither is a socket. A stranger's is closed when it
//! has taken nothing of an answer for [`STALLED`]; a known one may stop reading,
//! as a player does that was paused, and so may one that is sent what a signed
//! address opens, though it counts. A guest's ([`GuestPass`]) is counted by who
//! let the guest in: it takes no stranger's place, may not stop reading, and is
//! closed at once when its pass ends.

use std::convert::Infallible;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{ConnectInfo, Request};
use axum::response::Response;
use axum::serve::Listener;
use hyper::server::conn::http1;
use hyper::service::{Service as _, service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use talia_app::{BodyDeadline, GuestPass, Refusals, Sender};
use talia_prims::Clock;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::deadline;
use crate::private_network::{self, PrivateOnly, Rule};

/// Node's `headersTimeout`: a connection that has not sent a whole request head
/// by then is closed.
const FIRST_HEAD: Duration = Duration::from_secs(60);

/// From an answer to the whole head of the next request. Idle connections stay
/// longer than the 95 seconds that `front` promises.
const NEXT_HEAD: Duration = Duration::from_secs(100);

/// The same when strangers hold all their connections: whoever wants in then has
/// to say soon who it is.
const HURRIED_HEAD: Duration = Duration::from_secs(3);

/// How long a stranger or a guest may take nothing of the answer it is sent.
const STALLED: Duration = Duration::from_secs(60);

/// What hyper keeps of one connection, each way; a head that is longer is
/// refused with 431, as Node does with one over 16 KiB.
const BUFFER: usize = 64 * 1024;

/// What the system keeps of an answer that it cannot send yet. With it a socket
/// takes more as soon as half of this has left, so that a slow reader's
/// progress shows; without it that takes megabytes on a fast network.
#[cfg(target_os = "linux")]
const UNSENT: u32 = 128 * 1024;

/// How many files the server asks to have open: enough for any use, and far
/// below what would trouble a program that inherits it.
pub const DESCRIPTORS: u64 = 65_536;

/// The most connections that are not known to be somebody's. Each can cost some
/// 200 KB; a browser takes six.
const CONNECTIONS: usize = 1_024;

/// How much of what the process may have open goes to strangers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Capacity {
    /// Their connections at once.
    pub strangers: usize,
    /// More of them, kept for whoever turns out to be known.
    pub kept: usize,
    /// Bodies of theirs that are waited for at once ([`crate::deadline`]).
    pub bodies: usize,
}

impl Capacity {
    /// For a process that may have `descriptors` open. A connection takes one,
    /// and a second for the file it is sent, so a third of them leaves as much
    /// for sockets, the database, git and agents.
    pub(crate) fn of(descriptors: Option<u64>) -> Self {
        let third = descriptors.map_or(CONNECTIONS, |descriptors| {
            usize::try_from(descriptors / 3).unwrap_or(CONNECTIONS)
        });
        let connections = third.clamp(16, CONNECTIONS);
        let kept = connections / 8;
        let strangers = connections - kept;
        Self {
            strangers,
            kept,
            bodies: (strangers / 4).min(128),
        }
    }
}

/// The places [`Capacity`] gives.
#[derive(Clone)]
struct Places {
    strangers: Arc<Semaphore>,
    kept: Arc<Semaphore>,
    refusals: Refusals,
}

impl Places {
    fn new(capacity: Capacity) -> Self {
        Self {
            strangers: Arc::new(Semaphore::new(capacity.strangers)),
            kept: Arc::new(Semaphore::new(capacity.kept)),
            refusals: Refusals::new("There are too many connections of unknown senders."),
        }
    }

    /// Waits for a place of either kind. The connection after that one waits
    /// with the system meanwhile, which costs no descriptor.
    async fn take(&self, clock: &Arc<dyn Clock>, from: Sender) -> Option<Place> {
        let strangers = || Arc::clone(&self.strangers);
        if let Ok(place) = strangers().try_acquire_owned() {
            return Some(Place::Stranger(place));
        }
        if self.kept.available_permits() == 0 {
            self.refusals.note(clock, "the next one waits", from);
        }
        tokio::select! {
            biased;
            place = strangers().acquire_owned() => place.ok().map(Place::Stranger),
            place = Arc::clone(&self.kept).acquire_owned() => place.ok().map(Place::Kept),
        }
    }
}

/// Held, not looked into: dropping it gives the place back.
enum Place {
    Stranger(#[allow(dead_code)] OwnedSemaphorePermit),
    Kept(#[allow(dead_code)] OwnedSemaphorePermit),
    Guest(GuestPass),
}

/// Whose a connection is.
struct Standing {
    places: Places,
    /// `None` while it is somebody's who is known.
    place: Mutex<Option<Place>>,
    /// It may stop reading.
    pauses: AtomicBool,
}

impl Standing {
    fn place(&self) -> MutexGuard<'_, Option<Place>> {
        self.place.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Before a request, whose sender is a stranger so far. False when there is
    /// no place for one.
    fn enter(&self) -> bool {
        let mut place = self.place();
        // The guest's answer is over, whoever asks now.
        if matches!(*place, Some(Place::Guest(_))) {
            *place = None;
        }
        Self::has_strangers(&mut place, &self.places)
    }

    /// What ends a guest's connection.
    fn guest_ended(&self) -> Option<CancellationToken> {
        match &*self.place() {
            Some(Place::Guest(pass)) => Some(pass.ended.clone()),
            _ => None,
        }
    }

    fn has_strangers(place: &mut Option<Place>, places: &Places) -> bool {
        if matches!(place, Some(Place::Stranger(_))) {
            return true;
        }
        let Ok(free) = Arc::clone(&places.strangers).try_acquire_owned() else {
            return false;
        };
        *place = Some(Place::Stranger(free));
        true
    }

    /// After a request was answered. False when the connection has to go: it is
    /// a stranger's, and there are too many. One that was somebody's can be a
    /// stranger's next, since a tunnel uses its connections for everybody.
    fn settle(&self, asked: &BodyDeadline) -> bool {
        let mut place = self.place();
        self.pauses.store(asked.pauses_allowed(), Ordering::Release);
        if asked.vouched() {
            *place = asked.take_pass().map(Place::Guest);
            return true;
        }
        Self::has_strangers(&mut place, &self.places)
    }
}

type Alarm = Pin<Box<dyn Future<Output = ()> + Send>>;

/// A connection that fails when its client may not pause and takes nothing for
/// [`STALLED`], or is a guest's and their pass has ended. One with nothing to send may be silent as long as it likes.
struct Watched {
    stream: TcpStream,
    standing: Arc<Standing>,
    clock: Arc<dyn Clock>,
    stalled: Option<Alarm>,
    /// A guest's pass has ended while nothing comes and nothing goes.
    ended: Option<Alarm>,
    /// The port it came to is shut, for one that can be: also a socket ends then, which the server of
    /// the requests knows no more.
    shut: Option<Alarm>,
}

impl Watched {
    /// Whether its port is shut. Whoever asks is woken when that comes.
    fn is_shut(&mut self, cx: &mut Context<'_>) -> bool {
        { self.shut.as_mut() }.is_some_and(|shut| shut.as_mut().poll(cx).is_ready())
    }

    fn progress(
        &mut self,
        cx: &mut Context<'_>,
        written: Poll<io::Result<usize>>,
    ) -> Poll<io::Result<usize>> {
        let guest = self.standing.guest_ended();
        if guest.as_ref().is_some_and(CancellationToken::is_cancelled) {
            return Poll::Ready(Err(io::ErrorKind::ConnectionAborted.into()));
        }
        if written.is_ready() || self.standing.pauses.load(Ordering::Acquire) {
            self.stalled = None;
            return written;
        }
        let clock = &self.clock;
        let stalled = self.stalled.get_or_insert_with(|| {
            let (slept, ended) = (clock.sleep(STALLED), guest.unwrap_or_default());
            Box::pin(async move {
                tokio::select! {
                    () = slept => {}
                    () = ended.cancelled() => {}
                }
            })
        });
        if stalled.as_mut().poll(cx).is_pending() {
            return Poll::Pending;
        }
        self.stalled = None;
        Poll::Ready(Err(io::ErrorKind::TimedOut.into()))
    }
}

impl AsyncRead for Watched {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.is_shut(cx) {
            return Poll::Ready(Err(io::ErrorKind::ConnectionAborted.into()));
        }
        let read = Pin::new(&mut self.stream).poll_read(cx, buffer);
        let guest = self.standing.guest_ended().filter(|_| read.is_pending());
        let Some(guest) = guest else {
            self.ended = None;
            return read;
        };
        let ended = self
            .ended
            .get_or_insert_with(|| Box::pin(guest.cancelled_owned()));
        ended
            .as_mut()
            .poll(cx)
            .map(|()| Err(io::ErrorKind::ConnectionAborted.into()))
    }
}

impl AsyncWrite for Watched {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        if self.is_shut(cx) {
            return Poll::Ready(Err(io::ErrorKind::ConnectionAborted.into()));
        }
        let written = Pin::new(&mut self.stream).poll_write(cx, bytes);
        self.progress(cx, written)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        if self.is_shut(cx) {
            return Poll::Ready(Err(io::ErrorKind::ConnectionAborted.into()));
        }
        let written = Pin::new(&mut self.stream).poll_write_vectored(cx, bytes);
        self.progress(cx, written)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

/// Serves `app` on `socket` until the returned task is ended; with a `filter`,
/// only the connections it lets through.
pub(crate) fn start(
    socket: TcpListener,
    filter: Option<Rule>,
    app: Router,
    capacity: Capacity,
    clock: Arc<dyn Clock>,
) -> JoinHandle<()> {
    match filter {
        Some(rule) => {
            tracing::info!("connections from outside the local network and the tailnet are closed");
            let socket = PrivateOnly::new(socket, Arc::clone(&clock), rule);
            tokio::spawn(accept(socket, app, capacity, clock, None))
        }
        None => tokio::spawn(accept(socket, app, capacity, clock, None)),
    }
}

/// The same for a port that can be shut again (`crate::home`), within the private network: once
/// `shut` nobody is taken in, and every connection that came to it ends, sockets too.
pub(crate) fn start_until(
    shut: CancellationToken,
    socket: TcpListener,
    app: Router,
    capacity: Capacity,
    clock: Arc<dyn Clock>,
) {
    let socket = PrivateOnly::new(socket, Arc::clone(&clock), private_network::accepts);
    let taken = accept(socket, app, capacity, clock, Some(shut.clone()));
    tokio::spawn(shut.run_until_cancelled_owned(taken));
}

async fn accept<L>(
    mut listener: L,
    app: Router,
    capacity: Capacity,
    clock: Arc<dyn Clock>,
    shut: Option<CancellationToken>,
) where
    L: Listener<Io = TcpStream, Addr = SocketAddr>,
{
    let places = Places::new(capacity);
    loop {
        // The listener waits out the errors of `accept`.
        let (stream, peer) = listener.accept().await;
        let Some(place) = places.take(&clock, Sender::at(peer)).await else {
            return;
        };
        let standing = Standing {
            places: places.clone(),
            place: Mutex::new(Some(place)),
            pauses: AtomicBool::new(false),
        };
        let (app, clock) = (app.clone(), Arc::clone(&clock));
        let served = connection(stream, peer, app, standing, clock, shut.clone());
        tokio::spawn(served);
    }
}

/// What `app` says to a request, or that there are too many strangers.
async fn answer(
    app: TowerToHyperService<Router>,
    mut request: Request,
    standing: Arc<Standing>,
    clock: Arc<dyn Clock>,
) -> Response {
    let asked = BodyDeadline::default();
    if !standing.enter() {
        asked.crowd();
    }
    request.extensions_mut().insert(asked.clone());
    let from = Sender::of(request.headers(), request.extensions());
    let Ok(response) = app.call(request).await;
    if standing.settle(&asked) {
        return response;
    }
    let refusals = &standing.places.refusals;
    refusals.note(&clock, "refused", from);
    deadline::too_many()
}

async fn connection(
    stream: TcpStream,
    peer: SocketAddr,
    app: Router,
    standing: Standing,
    clock: Arc<dyn Clock>,
    shut: Option<CancellationToken>,
) {
    // Node's servers send small writes at once; held back, each would wait for
    // the answer to the one before it. A socket that refuses is served as is.
    let _ = stream.set_nodelay(true);
    #[cfg(target_os = "linux")]
    let _ = socket2::SockRef::from(&stream).set_tcp_notsent_lowat(UNSENT);
    let first_head = match *standing.place() {
        Some(Place::Kept(_)) => HURRIED_HEAD,
        _ => FIRST_HEAD,
    };
    let app = TowerToHyperService::new(app);
    let standing = Arc::new(standing);
    let heard = Arc::new(Notify::new());
    let service = {
        let (heard, standing) = (Arc::clone(&heard), Arc::clone(&standing));
        let clock = Arc::clone(&clock);
        service_fn(move |request: hyper::Request<hyper::body::Incoming>| {
            heard.notify_one();
            let mut request = request.map(Body::new);
            // Who asks, for the handlers (`ConnectInfo`).
            request.extensions_mut().insert(ConnectInfo(peer));
            let (standing, clock) = (Arc::clone(&standing), Arc::clone(&clock));
            let answer = answer(app.clone(), request, standing, clock);
            async move { Ok::<_, Infallible>(answer.await) }
        })
    };
    let mut http = http1::Builder::new();
    http.timer(TokioTimer::new())
        .header_read_timeout(NEXT_HEAD)
        .max_buf_size(BUFFER);
    let silent = clock.sleep(first_head);
    let ends = shut.clone().unwrap_or_default();
    let stream = Watched {
        stream,
        standing,
        clock,
        stalled: None,
        ended: None,
        shut: shut.map(|shut| -> Alarm { Box::pin(shut.cancelled_owned()) }),
    };
    let served = http
        .serve_connection(TokioIo::new(stream), service)
        .with_upgrades();
    let mut served = std::pin::pin!(served);
    let served = async {
        tokio::select! {
            ended = &mut served => Some(ended),
            () = heard.notified() => Some(served.await),
            () = silent => None,
        }
    };
    // Dropping the connection closes it, with the request that it is at.
    let Some(Some(ended)) = ends.run_until_cancelled(served).await else {
        return;
    };
    if let Err(error) = ended {
        tracing::debug!(%peer, %error, "a connection ended");
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::sync::atomic::AtomicUsize;

    use axum::Extension;
    use axum::body::Bytes;
    use axum::http::Uri;
    use axum::routing::get;
    use talia_prims::ManualClock;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;

    /// Whose guests ask, how many of their places are taken, and what ends them.
    #[derive(Clone, Default)]
    struct Host {
        taken: Arc<AtomicUsize>,
        ended: CancellationToken,
    }

    struct Taken(Arc<AtomicUsize>);

    impl Drop for Taken {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    impl Host {
        fn vouch(&self, asked: BodyDeadline) {
            self.taken.fetch_add(1, Ordering::SeqCst);
            let mut extensions = axum::http::Extensions::new();
            extensions.insert(asked);
            let pass = GuestPass {
                place: Box::new(Taken(Arc::clone(&self.taken))),
                ended: self.ended.clone(),
            };
            BodyDeadline::vouch_for_guest(&extensions, pass);
        }

        /// Until so many places are taken.
        async fn hosts(&self, guests: usize) {
            while self.taken.load(Ordering::SeqCst) != guests {
                tokio::task::yield_now().await;
            }
        }
    }

    const REQUEST: &[u8] = b"GET / HTTP/1.1\r\nHost: x\r\n\r\n";

    /// More than any socket takes at once.
    const LARGE: usize = 64 * 1024 * 1024;

    async fn serve(filter: Option<Rule>, clock: &ManualClock) -> SocketAddr {
        serve_most(filter, (100, 1), clock).await
    }

    /// With so many places for strangers and kept ones.
    async fn serve_most(
        filter: Option<Rule>,
        places: (usize, usize),
        clock: &ManualClock,
    ) -> SocketAddr {
        serve_guests(&Host::default(), filter, places, clock).await
    }

    async fn serve_guests(
        host: &Host,
        filter: Option<Rule>,
        (strangers, kept): (usize, usize),
        clock: &ManualClock,
    ) -> SocketAddr {
        async fn large(
            host: Extension<Host>,
            crowd: Option<Extension<BodyDeadline>>,
            uri: Uri,
        ) -> Body {
            match (crowd, uri.query()) {
                (Some(Extension(asked)), Some("known")) => asked.vouch(),
                (Some(Extension(asked)), Some("signed")) => {
                    let mut extensions = axum::http::Extensions::new();
                    extensions.insert(asked);
                    BodyDeadline::allow_pauses_for(&extensions);
                }
                (Some(Extension(asked)), Some("guest")) => host.vouch(asked),
                _ => {}
            }
            let pieces =
                (0..LARGE / 65_536).map(|_| Ok::<_, io::Error>(Bytes::from(vec![7; 65_536])));
            Body::from_stream(futures_util::stream::iter(pieces))
        }
        let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = socket.local_addr().unwrap();
        let who = |ConnectInfo(peer): ConnectInfo<SocketAddr>| async move { peer.to_string() };
        let known = |ConnectInfo(peer): ConnectInfo<SocketAddr>, asked: Extension<BodyDeadline>| async move {
            asked.vouch();
            peer.to_string()
        };
        let guest = |ConnectInfo(peer): ConnectInfo<SocketAddr>,
                     host: Extension<Host>,
                     Extension(asked): Extension<BodyDeadline>| async move {
            host.vouch(asked);
            peer.to_string()
        };
        let app = Router::new()
            .route("/", get(who))
            .route("/known", get(known))
            .route("/guest", get(guest))
            .route("/large", get(large))
            .layer(Extension(host.clone()));
        let capacity = Capacity {
            strangers,
            kept,
            bodies: 1,
        };
        start(socket, filter, app, capacity, Arc::new(clock.clone()));
        at
    }

    /// What the server says until it has said `ending`, or closes.
    async fn heard(client: &mut TcpStream, ending: &str) -> String {
        let mut said = Vec::new();
        let mut piece = [0; 1024];
        while !String::from_utf8_lossy(&said).ends_with(ending) {
            let read = client.read(&mut piece).await.unwrap_or(0);
            if read == 0 {
                break;
            }
            said.extend_from_slice(&piece[..read]);
        }
        String::from_utf8(said).unwrap()
    }

    async fn ask(client: &mut TcpStream) -> String {
        ask_for(client, "/").await
    }

    async fn ask_for(client: &mut TcpStream, path: &str) -> String {
        let request = format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n");
        client.write_all(request.as_bytes()).await.unwrap();
        let me = client.local_addr().unwrap().to_string();
        heard(client, &me).await
    }

    async fn waiting(clock: &ManualClock, sleeps: usize) {
        while clock.sleepers() < sleeps {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn the_filter_decides_who_is_served() {
        fn nobody(_: Option<SocketAddr>, _: SocketAddr) -> bool {
            false
        }
        let clock = ManualClock::at(0);
        let at = serve(Some(nobody), &clock).await;
        let mut refused = TcpStream::connect(at).await.unwrap();
        // The request may already meet a closed connection.
        let _ = refused.write_all(REQUEST).await;
        assert_eq!(heard(&mut refused, "never").await, "");

        let at = serve(None, &clock).await;
        let mut served = TcpStream::connect(at).await.unwrap();
        // The handler is told who asks.
        let answer = ask(&mut served).await;
        assert!(answer.starts_with("HTTP/1.1 200 OK\r\n"), "{answer}");
    }

    #[tokio::test]
    async fn a_connection_without_a_whole_request_head_is_closed() {
        let clock = ManualClock::at(0);
        let at = serve(None, &clock).await;
        let mut silent = TcpStream::connect(at).await.unwrap();
        let mut half = TcpStream::connect(at).await.unwrap();
        half.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n")
            .await
            .unwrap();
        waiting(&clock, 2).await;
        clock.advance(FIRST_HEAD).await;
        assert_eq!(heard(&mut silent, "never").await, "");
        assert_eq!(heard(&mut half, "never").await, "");
    }

    /// The one place of strangers is held, and so is the one that is kept.
    #[tokio::test]
    async fn one_connection_too_many_waits_for_another_to_end() {
        let clock = ManualClock::at(0);
        let at = serve_most(None, (1, 1), &clock).await;
        let mut first = TcpStream::connect(at).await.unwrap();
        assert!(ask(&mut first).await.contains("200 OK"));
        let mut silent = TcpStream::connect(at).await.unwrap();
        waiting(&clock, 1).await;
        let mut second = TcpStream::connect(at).await.unwrap();
        second.write_all(REQUEST).await.unwrap();
        let mut byte = [0];
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
        let early = second.try_read(&mut byte);
        assert_eq!(early.unwrap_err().kind(), io::ErrorKind::WouldBlock);
        // Whoever is let in on a kept place has little time to say who it is.
        clock.advance(HURRIED_HEAD).await;
        assert_eq!(heard(&mut silent, "never").await, "");
        assert!(heard(&mut second, "\r\n\r\n").await.contains("503"));
        assert_eq!(heard(&mut second, "never").await, "");
    }

    #[tokio::test]
    async fn who_is_known_gets_in_when_strangers_hold_all_they_may() {
        let clock = ManualClock::at(0);
        let at = serve_most(None, (1, 1), &clock).await;
        let mut stranger = TcpStream::connect(at).await.unwrap();
        assert!(ask(&mut stranger).await.contains("200 OK"));
        // They are not counted: the kept place is free again after each.
        let mut known = Vec::new();
        for _ in 0..5 {
            let mut client = TcpStream::connect(at).await.unwrap();
            assert!(ask_for(&mut client, "/known").await.contains("200 OK"));
            known.push(client);
        }
        // A tunnel uses its connections for everybody.
        let mut reused = known.pop().unwrap();
        reused.write_all(REQUEST).await.unwrap();
        assert!(heard(&mut reused, "\r\n\r\n").await.contains("503"));
        assert!(ask(&mut stranger).await.contains("200 OK"));
        drop(stranger);
        let mut client = known.pop().unwrap();
        // The server hears of the end a moment later.
        while !ask_for(&mut client, "/known").await.contains("200 OK") {}
        let last = b"GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n";
        loop {
            let mut next = TcpStream::connect(at).await.unwrap();
            next.write_all(last).await.unwrap();
            if heard(&mut next, "never").await.contains("200 OK") {
                break;
            }
        }
    }

    /// Reads until there has been nothing for a moment; how much it was.
    async fn drain(client: &mut TcpStream) -> usize {
        let mut piece = vec![0; 65_536];
        let mut all = 0;
        loop {
            let read = tokio::time::timeout(Duration::from_millis(200), client.read(&mut piece));
            match read.await {
                Ok(Ok(read)) if read > 0 => all += read,
                _ => return all,
            }
        }
    }

    async fn stops_reading(at: SocketAddr, path: &str) -> TcpStream {
        let mut client = TcpStream::connect(at).await.unwrap();
        let request = format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n");
        client.write_all(request.as_bytes()).await.unwrap();
        client
    }

    #[tokio::test]
    async fn a_stranger_that_stops_reading_is_let_go() {
        let clock = ManualClock::at(0);
        let at = serve(None, &clock).await;
        let mut client = stops_reading(at, "/large").await;
        waiting(&clock, 1).await;
        // Some of it each time is enough.
        let mut piece = vec![0; 8 * 1024 * 1024];
        let mut read = 0;
        for _ in 0..3 {
            clock.advance(STALLED - Duration::from_secs(1)).await;
            read += client.read_exact(&mut piece).await.unwrap();
            // The server has written more, and waits again.
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        waiting(&clock, 1).await;
        clock.advance(STALLED).await;
        read += drain(&mut client).await;
        assert!(read < LARGE, "{read}");
    }

    #[tokio::test]
    async fn who_is_known_may_stop_reading() {
        let clock = ManualClock::at(0);
        let at = serve(None, &clock).await;
        let mut client = stops_reading(at, "/large?known").await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        clock.advance(STALLED * 10).await;
        assert!(drain(&mut client).await >= LARGE);
    }

    /// Whoever has a signed address may be anybody.
    #[tokio::test]
    async fn who_reads_a_signed_address_may_stop_and_is_counted() {
        let clock = ManualClock::at(0);
        let at = serve_most(None, (1, 1), &clock).await;
        let mut client = stops_reading(at, "/large?signed").await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        clock.advance(STALLED * 10).await;
        let mut next = TcpStream::connect(at).await.unwrap();
        next.write_all(REQUEST).await.unwrap();
        assert!(heard(&mut next, "\r\n\r\n").await.contains("503"));
        assert!(drain(&mut client).await >= LARGE);
    }

    #[tokio::test]
    async fn a_guest_is_counted_by_their_host_and_let_go_when_they_stop_reading() {
        let clock = ManualClock::at(0);
        let host = Host::default();
        let at = serve_guests(&host, None, (1, 1), &clock).await;
        let mut guests = Vec::new();
        for guest in 1..=3 {
            guests.push(stops_reading(at, "/large?guest").await);
            host.hosts(guest).await;
        }
        // The one place of the strangers is free.
        let mut stranger = TcpStream::connect(at).await.unwrap();
        while !ask(&mut stranger).await.contains("200 OK") {}
        waiting(&clock, 3).await;
        clock.advance(STALLED).await;
        host.hosts(0).await;
        for mut guest in guests {
            assert!(drain(&mut guest).await < LARGE);
        }
    }

    #[tokio::test]
    async fn a_guest_whose_pass_ends_is_cut_off_though_they_read_nothing() {
        let clock = ManualClock::at(0);
        let host = Host::default();
        let at = serve_guests(&host, None, (1, 1), &clock).await;
        let mut guest = stops_reading(at, "/large?guest").await;
        waiting(&clock, 1).await;
        host.hosts(1).await;
        // The clock stands still.
        host.ended.cancel();
        host.hosts(0).await;
        assert!(drain(&mut guest).await < LARGE);
    }

    #[tokio::test]
    async fn an_idle_connection_ends_with_the_pass_of_its_guest() {
        let clock = ManualClock::at(0);
        let host = Host::default();
        let at = serve_guests(&host, None, (1, 1), &clock).await;
        let mut guest = TcpStream::connect(at).await.unwrap();
        assert!(ask_for(&mut guest, "/guest").await.contains("200 OK"));
        host.hosts(1).await;
        host.ended.cancel();
        // Long before an idle connection ends anyway.
        let cut = tokio::time::timeout(NEXT_HEAD / 10, heard(&mut guest, "never"));
        assert_eq!(cut.await.unwrap(), "");
        host.hosts(0).await;
    }

    /// A tunnel uses its connections for everybody.
    #[tokio::test]
    async fn a_connection_is_a_guests_until_its_next_request() {
        let clock = ManualClock::at(0);
        let host = Host::default();
        let at = serve_guests(&host, None, (1, 1), &clock).await;
        let mut client = TcpStream::connect(at).await.unwrap();
        assert!(ask_for(&mut client, "/guest").await.contains("200 OK"));
        host.hosts(1).await;
        assert!(ask_for(&mut client, "/known").await.contains("200 OK"));
        host.hosts(0).await;
        host.ended.cancel();
        assert!(ask(&mut client).await.contains("200 OK"));

        // Also when there is no place for a stranger.
        let asked = BodyDeadline::default();
        host.vouch(asked.clone());
        let standing = Standing {
            places: Places::new(Capacity {
                strangers: 0,
                kept: 1,
                bodies: 1,
            }),
            place: Mutex::new(None),
            pauses: AtomicBool::new(false),
        };
        assert!(standing.settle(&asked) && standing.guest_ended().is_some());
        assert!(!standing.enter() && standing.guest_ended().is_none());
        host.hosts(0).await;
    }

    #[tokio::test]
    async fn a_head_has_a_length() {
        let clock = ManualClock::at(0);
        let at = serve(None, &clock).await;
        let mut client = TcpStream::connect(at).await.unwrap();
        let head = format!("GET / HTTP/1.1\r\nHost: x\r\nX: {}", "x".repeat(BUFFER));
        client.write_all(head.as_bytes()).await.unwrap();
        assert!(heard(&mut client, "\r\n\r\n").await.contains("431"));
    }

    #[test]
    fn descriptors_are_left_for_everything_else() {
        let of = |limit| {
            let Capacity {
                strangers,
                kept,
                bodies,
            } = Capacity::of(limit);
            (strangers, kept, bodies)
        };
        assert_eq!(of(Some(256)), (75, 10, 18));
        assert_eq!(of(Some(1024)), (299, 42, 74));
        assert_eq!(of(Some(DESCRIPTORS)), (896, 128, 128));
        assert_eq!(of(Some(1_048_576)), of(None));
    }

    #[tokio::test]
    async fn an_idle_connection_stays_longer_than_promised_and_not_for_ever() {
        let clock = ManualClock::at(0);
        let at = serve(None, &clock).await;
        let mut client = TcpStream::connect(at).await.unwrap();
        assert!(ask(&mut client).await.contains("200 OK"));
        // The first head's time is over once one has come.
        clock.advance(FIRST_HEAD * 2).await;
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(96)).await;
        assert!(ask(&mut client).await.contains("200 OK"));
        tokio::time::advance(NEXT_HEAD + Duration::from_secs(1)).await;
        assert_eq!(heard(&mut client, "never").await, "");
    }
}
