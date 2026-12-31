//! A port forwarded through the real server's preview tunnel.

use std::time::Duration;

use serde_json::json;
use talia_native_client::browser::stream::Seen;
use talia_native_client::connection::State;
use talia_native_client::details_card::forward::{Forward, Told, Why};
use talia_native_client::{Action, Client, Event, Session};
use talia_native_testing::{Home, PATIENCE, Server, call};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::{JoinHandle, JoinSet};

use crate::ONE_AT_A_TIME;

/// What the watch `number` says next.
async fn told(client: &mut Client, woke: &mut mpsc::UnboundedReceiver<()>, number: u64) -> Told {
    let next = async {
        loop {
            while let Some(event) = client.event() {
                if let Event::Seen {
                    number: of,
                    seen: Seen::Said(value),
                } = event
                    && of == number
                    && let Some(told) = Told::read(&value)
                {
                    return told;
                }
            }
            woke.recv().await;
        }
    };
    let next = tokio::time::timeout(PATIENCE, next).await;
    next.unwrap_or_else(|_| panic!("watch {number} said nothing"))
}

/// A program on the server's machine that says hello to whoever asks.
pub(crate) async fn program() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let port = listener.local_addr().expect("its port").port();
    tokio::spawn(async move {
        while let Ok((mut connection, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut asked = [0; 1024];
                if connection.read(&mut asked).await.is_ok() {
                    let said = b"HTTP/1.0 200 OK\r\n\r\nhello";
                    let _ = connection.write_all(said).await;
                }
            });
        }
    });
    port
}

async fn asks(port: u16) -> std::io::Result<TcpStream> {
    let mut connection = TcpStream::connect(("127.0.0.1", port)).await?;
    connection.write_all(b"GET / HTTP/1.0\r\n\r\n").await?;
    Ok(connection)
}

async fn get(port: u16) -> String {
    let answer = async {
        let mut connection = asks(port).await?;
        let mut answer = String::new();
        connection.read_to_string(&mut answer).await?;
        std::io::Result::Ok(answer)
    };
    let answer = tokio::time::timeout(PATIENCE, answer).await;
    answer.expect("an end").unwrap_or_default()
}

/// The line to the server, which can be cut and mended without waiting for a server to start.
struct Line {
    /// Where the app goes.
    at: u16,
    to: u16,
    runs: JoinHandle<()>,
}

impl Line {
    async fn new(to: u16) -> Self {
        let (at, runs) = Self::runs(0, to).await;
        Self { at, to, runs }
    }

    async fn runs(at: u16, to: u16) -> (u16, JoinHandle<()>) {
        let listener = TcpListener::bind(("127.0.0.1", at)).await.expect("a port");
        let at = listener.local_addr().expect("its port").port();
        let runs = tokio::spawn(async move {
            // Dropped with this.
            let mut open = JoinSet::new();
            while let Ok((mut app, _)) = listener.accept().await {
                open.spawn(async move {
                    if let Ok(mut server) = TcpStream::connect(("127.0.0.1", to)).await {
                        let _ = tokio::io::copy_bidirectional(&mut app, &mut server).await;
                    }
                });
            }
        });
        (at, runs)
    }

    async fn cut(&mut self) {
        self.runs.abort();
        let _ = (&mut self.runs).await;
    }

    async fn mend(&mut self) {
        (_, self.runs) = Self::runs(self.at, self.to).await;
    }
}

/// What a program of this computer does while the server is away for a moment, as in a restart or on
/// another network: it gets its answer late, not a closed connection.
#[tokio::test]
async fn a_connection_made_while_the_server_is_away_waits_for_it() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start(&home, 0).await;
    let mut line = Line::new(server.port()).await;
    let session = Session {
        origin: format!("http://127.0.0.1:{}", line.at),
        ..server.pair().await
    };
    let port = program().await;
    let (wake, mut woke) = mpsc::unbounded_channel();
    let client = Client::start(session, move || {
        let _ = wake.send(());
    });
    let mut client = client.expect("a thread");
    forward(&client, 1, Forward::Unprobed(port));
    let Told::Listening(local) = told(&mut client, &mut woke, 1).await else {
        panic!("not listening");
    };
    assert_eq!(get(local).await, "HTTP/1.0 200 OK\r\n\r\nhello");
    let hears = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let port = hears.local_addr().expect("its port").port();
    forward(&client, 2, Forward::Unprobed(port));
    let Told::Listening(into) = told(&mut client, &mut woke, 2).await else {
        panic!("not listening");
    };

    line.cut().await;
    crate::until(&mut client, "a lost connection", |view| {
        matches!(view.connection, State::Waiting { .. })
    })
    .await;
    let mut waits = asks(local).await.expect("it is taken in");
    // This one says all and closes its side, as `nc -N` does.
    let mut sends = TcpStream::connect(("127.0.0.1", into))
        .await
        .expect("it is taken in");
    sends.write_all(b"all of it").await.expect("said");
    sends.shutdown().await.expect("its side is closed");
    line.mend().await;
    client.act(Action::RetryNow);
    let mut answer = String::new();
    let read = tokio::time::timeout(PATIENCE, waits.read_to_string(&mut answer)).await;
    read.expect("an end").expect("an answer");
    assert_eq!(answer, "HTTP/1.0 200 OK\r\n\r\nhello");
    let came = async {
        let (mut connection, _) = hears.accept().await.expect("a connection");
        let mut came = String::new();
        connection
            .read_to_string(&mut came)
            .await
            .expect("all of it");
        came
    };
    let came = tokio::time::timeout(PATIENCE, came).await;
    assert_eq!(came.expect("an end"), "all of it");
    drop(client);
    server.kill().await;
}

fn forward(client: &Client, number: u64, forward: Forward) {
    client.act(Action::Forward { number, forward });
}

#[tokio::test]
async fn a_port_of_the_servers_machine_is_forwarded() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start(&home, 0).await;
    let session = server.pair().await;
    let port = program().await;
    let (wake, mut woke) = mpsc::unbounded_channel();
    let client = Client::start(session.clone(), move || {
        let _ = wake.send(());
    });
    let mut client = client.expect("a thread");

    // With the tunnel off the port is listened on and nothing gets through.
    let patch = json!({"patch": {"enablePreviewTunnel": false}});
    call(&session, "server.updateSettings", &patch).await;
    forward(&client, 1, Forward::Unprobed(port));
    let Told::Listening(local) = told(&mut client, &mut woke, 1).await else {
        panic!("not listening");
    };
    assert_ne!(local, port, "it is taken on this machine");
    assert_eq!(get(local).await, "");
    client.act(Action::Unwatch { number: 1 });

    let patch = json!({"patch": {"enablePreviewTunnel": true}});
    call(&session, "server.updateSettings", &patch).await;
    // The test's server is on this machine, which the probe finds out through it.
    forward(&client, 2, Forward::Probe);
    assert_eq!(told(&mut client, &mut woke, 2).await, Told::Shares(true));
    forward(&client, 3, Forward::Port(port));
    let failed = Told::Failed(Why::SameMachine);
    assert_eq!(told(&mut client, &mut woke, 3).await, failed);

    forward(&client, 4, Forward::Unprobed(port));
    let Told::Listening(local) = told(&mut client, &mut woke, 4).await else {
        panic!("not listening");
    };
    for _ in 0..3 {
        assert_eq!(get(local).await, "HTTP/1.0 200 OK\r\n\r\nhello");
    }
    client.act(Action::Unwatch { number: 4 });
    let gone = async {
        while TcpStream::connect(("127.0.0.1", local)).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(PATIENCE, gone)
        .await
        .expect("nothing listens any more");
    // The client goes with the app, and with a server that is removed: so does its forward.
    forward(&client, 5, Forward::Unprobed(port));
    let Told::Listening(local) = told(&mut client, &mut woke, 5).await else {
        panic!("not listening");
    };
    drop(client);
    let gone = async {
        while TcpStream::connect(("127.0.0.1", local)).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(PATIENCE, gone)
        .await
        .expect("nothing listens any more");
    server.kill().await;
}
