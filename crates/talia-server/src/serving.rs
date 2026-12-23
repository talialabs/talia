//! The connections of the HTTP server: which are served (`--lan`'s filter,
//! [`crate::private_network`]) and how long one may stay without a request.
//! `axum::serve` closes none, so anybody who reaches the port could hold
//! connections until the process has no file descriptor left for git or an
//! agent.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{ConnectInfo, Request};
use axum::serve::Listener;
use hyper::server::conn::http1;
use hyper::service::{Service as _, service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use talia_prims::Clock;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use crate::private_network::{PrivateOnly, Rule};

/// Node's `headersTimeout`: a connection that has not sent a whole request head
/// by then is closed.
const FIRST_HEAD: Duration = Duration::from_secs(60);

/// From an answer to the whole head of the next request. Idle connections stay
/// longer than the 95 seconds that `front` promises.
const NEXT_HEAD: Duration = Duration::from_secs(100);

/// Serves `app` on `socket` until the returned task is ended; with a `filter`,
/// only the connections it lets through.
pub(crate) fn start(
    socket: TcpListener,
    filter: Option<Rule>,
    app: Router,
    clock: Arc<dyn Clock>,
) -> JoinHandle<()> {
    match filter {
        Some(rule) => {
            tracing::info!("connections from outside the local network and the tailnet are closed");
            let socket = PrivateOnly::new(socket, Arc::clone(&clock), rule);
            tokio::spawn(accept(socket, app, clock))
        }
        None => tokio::spawn(accept(socket, app, clock)),
    }
}

async fn accept<L>(mut listener: L, app: Router, clock: Arc<dyn Clock>)
where
    L: Listener<Io = TcpStream, Addr = SocketAddr>,
{
    loop {
        // The listener waits out the errors of `accept`.
        let (stream, peer) = listener.accept().await;
        tokio::spawn(connection(stream, peer, app.clone(), Arc::clone(&clock)));
    }
}

async fn connection(stream: TcpStream, peer: SocketAddr, app: Router, clock: Arc<dyn Clock>) {
    // Node's servers send small writes at once; held back, each would wait for
    // the answer to the one before it. A socket that refuses is served as is.
    let _ = stream.set_nodelay(true);
    let heard = Arc::new(Notify::new());
    let app = TowerToHyperService::new(app);
    let service = {
        let heard = Arc::clone(&heard);
        service_fn(move |mut request: Request<hyper::body::Incoming>| {
            heard.notify_one();
            // Who asks, for the handlers (`ConnectInfo`).
            request.extensions_mut().insert(ConnectInfo(peer));
            app.call(request)
        })
    };
    let mut http = http1::Builder::new();
    http.timer(TokioTimer::new()).header_read_timeout(NEXT_HEAD);
    let served = http
        .serve_connection(TokioIo::new(stream), service)
        .with_upgrades();
    let mut served = std::pin::pin!(served);
    let silent = clock.sleep(FIRST_HEAD);
    let ended = tokio::select! {
        ended = &mut served => ended,
        () = heard.notified() => served.await,
        // Dropping the connection closes it.
        () = silent => return,
    };
    if let Err(error) = ended {
        tracing::debug!(%peer, %error, "a connection ended");
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use axum::routing::get;
    use talia_prims::ManualClock;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;

    const REQUEST: &[u8] = b"GET / HTTP/1.1\r\nHost: x\r\n\r\n";

    async fn serve(filter: Option<Rule>, clock: &ManualClock) -> SocketAddr {
        let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = socket.local_addr().unwrap();
        let who = |ConnectInfo(peer): ConnectInfo<SocketAddr>| async move { peer.to_string() };
        let app = Router::new().route("/", get(who));
        start(socket, filter, app, Arc::new(clock.clone()));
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
        client.write_all(REQUEST).await.unwrap();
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
