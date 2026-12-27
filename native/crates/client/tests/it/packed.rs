//! The socket of a server on another machine is packed, and an older server's is not. The server is
//! reached at the number that stands for a machine at home, through a relay that counts.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use talia_native_client::connection::State;
use talia_native_client::{Action, Client, Session};
use talia_native_testing::{Home, Server};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

use crate::{ONE_AT_A_TIME, THREAD, answered, send, until};

const OFFER: &str = "sec-websocket-extensions: ";

#[derive(Default)]
pub(crate) struct Passed {
    /// What the app asked the server.
    asked: Mutex<String>,
    /// How many bytes came from the server.
    pub(crate) came: AtomicUsize,
}

/// Passes everything on to `port`. As before an older server, `without` the app's offer to unpack.
pub(crate) async fn relay(port: u16, without: bool) -> (u16, Arc<Passed>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let own = listener.local_addr().expect("an address").port();
    let passed = Arc::<Passed>::default();
    let record = Arc::clone(&passed);
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            let record = Arc::clone(&record);
            tokio::spawn(async move {
                let Ok(server) = TcpStream::connect(("127.0.0.1", port)).await else {
                    return;
                };
                let (mut from_client, mut to_client) = client.into_split();
                let (mut from_server, mut to_server) = server.into_split();
                let count = Arc::clone(&record);
                tokio::spawn(async move {
                    let mut bytes = vec![0; 1 << 16];
                    while let Ok(length @ 1..) = from_server.read(&mut bytes).await {
                        count.came.fetch_add(length, Ordering::Relaxed);
                        if to_client.write_all(&bytes[..length]).await.is_err() {
                            return;
                        }
                    }
                });
                let mut bytes = vec![0; 1 << 16];
                while let Ok(length @ 1..) = from_client.read(&mut bytes).await {
                    let mut part = bytes[..length].to_vec();
                    // The head of a request is one piece.
                    if part.starts_with(b"GET ") {
                        let head = String::from_utf8_lossy(&part).into_owned();
                        if without {
                            let lines = head.split_inclusive("\r\n");
                            let left = lines.filter(|line| !line.starts_with(OFFER));
                            part = left.collect::<String>().into();
                        }
                        record.asked.lock().expect("what was asked").push_str(&head);
                    }
                    if to_server.write_all(&part).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    (own, passed)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_of_another_machine_comes_packed_where_the_server_can() {
    let _one = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start(&home, 0).await;
    let plain = server.pair().await;
    server.create_project(&home, &plain).await;
    server.create_thread(&plain, THREAD, "First thread").await;

    let words: Vec<String> = (0..4_000)
        .map(|at| format!("lamp {}", at * 7919 % 4001))
        .collect();
    let words = words.join(" ");
    let answer = format!("You said: {words}");
    let open = async |session: Session| {
        let mut client = Client::start(session, || {}).expect("a thread");
        client.act(Action::Open(Some(THREAD.to_owned())));
        until(&mut client, "a connection", |view| {
            matches!(view.connection, State::Connected { .. }) && view.shell.loaded
        })
        .await;
        client
    };
    // Of a server on this computer nothing packed is asked.
    let (port, passed) = relay(server.port(), false).await;
    let session = Session {
        origin: format!("http://127.0.0.1:{port}"),
        ..plain.clone()
    };
    let mut client = open(session).await;
    send(&client, &words);
    until(&mut client, "an answer", |view| answered(view, &answer)).await;
    drop(client);
    let asked = passed.asked.lock().expect("what was asked").clone();
    assert!(asked.contains("sec-websocket-key: "), "{asked}");
    assert!(!asked.contains(OFFER), "{asked}");

    let mut came = Vec::new();
    for without in [false, true] {
        let (port, passed) = relay(server.port(), without).await;
        let session = Session {
            origin: format!("http://0.0.0.0:{port}"),
            ..plain.clone()
        };
        let mut client = open(session).await;
        until(&mut client, "the answer", |view| answered(view, &answer)).await;
        drop(client);
        let asked = passed.asked.lock().expect("what was asked").clone();
        assert!(asked.contains(OFFER), "{asked}");
        came.push(passed.came.load(Ordering::Relaxed));
    }
    let [packed, whole] = came[..] else {
        unreachable!();
    };
    assert!(whole > answer.len(), "{whole} bytes for {}", answer.len());
    assert!(packed * 2 < whole, "{packed} bytes packed, {whole} not");
    server.kill().await;
}
