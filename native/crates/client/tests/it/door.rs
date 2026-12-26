//! The way of a browser's tabs to `localhost` of the server, through the real server's tunnel.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};

use serde_json::json;
use talia_native_client::browser::door::{Door, Why};
use talia_native_client::browser::stand_in::StandIn;
use talia_native_client::browser::stream::Seen;
use talia_native_client::{Action, Client, Event};
use talia_native_testing::{Home, PATIENCE, Server, call};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

use crate::ONE_AT_A_TIME;
use crate::forward::program;

/// What the way `number` says next.
async fn seen(client: &mut Client, woke: &mut mpsc::UnboundedReceiver<()>, number: u64) -> Seen {
    let next = async {
        loop {
            while let Some(event) = client.event() {
                if let Event::Seen { number: of, seen } = event
                    && of == number
                {
                    return seen;
                }
            }
            woke.recv().await;
        }
    };
    let next = tokio::time::timeout(PATIENCE, next).await;
    next.unwrap_or_else(|_| panic!("the way {number} said nothing"))
}

/// The port and the key of a way's address.
fn read(door: &Door) -> (u16, String) {
    let address = door.address().expect("it listens");
    let rest = address.strip_prefix("socks5://talia:").expect("a key");
    let (key, at) = rest.split_once('@').expect("a place");
    let at: SocketAddr = at.parse().expect("an address");
    assert!(at.ip().is_loopback());
    (at.port(), key.to_owned())
}

/// Goes to `host` with this key: the answer's code and the connection, or how far it came.
async fn goes(
    door: u16,
    key: &str,
    host: &str,
    port: u16,
) -> std::io::Result<Result<TcpStream, u8>> {
    let mut way = TcpStream::connect(("127.0.0.1", door)).await?;
    way.write_all(&[5, 2, 0, 2]).await?;
    let mut chosen = [0; 2];
    way.read_exact(&mut chosen).await?;
    assert_eq!(chosen, [5, 2], "never without a key");
    let mut said = vec![1, 5];
    said.extend(b"talia");
    said.push(u8::try_from(key.len()).expect("a short key"));
    said.extend(key.as_bytes());
    way.write_all(&said).await?;
    let mut taken = [0; 2];
    way.read_exact(&mut taken).await?;
    if taken[1] != 0 {
        assert_eq!(way.read(&mut [0]).await?, 0, "it is closed");
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    let mut asks = vec![5, 1, 0, 3, u8::try_from(host.len()).expect("a short name")];
    asks.extend(host.as_bytes());
    asks.extend(port.to_be_bytes());
    way.write_all(&asks).await?;
    let mut answer = [0; 10];
    way.read_exact(&mut answer).await?;
    Ok(if answer[1] == 0 {
        Ok(way)
    } else {
        Err(answer[1])
    })
}

async fn get(mut way: TcpStream) -> String {
    let answer = async {
        way.write_all(b"GET / HTTP/1.0\r\n\r\n").await?;
        let mut answer = String::new();
        way.read_to_string(&mut answer).await?;
        std::io::Result::Ok(answer)
    };
    let answer = tokio::time::timeout(PATIENCE, answer).await;
    answer.expect("an end").expect("an answer")
}

const HELLO: &str = "HTTP/1.0 200 OK\r\n\r\nhello";

#[tokio::test]
async fn only_who_has_the_key_comes_to_the_servers_localhost() {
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

    let door = Door::default();
    assert_eq!(door.address(), None);
    client.act(Action::Door {
        number: 1,
        door: door.clone(),
    });
    assert_eq!(seen(&mut client, &mut woke, 1).await, Seen::Open);
    let (at, key) = read(&door);
    for host in [
        "localhost",
        "LOCALHOST.",
        "app.localhost",
        "127.0.0.1",
        "127.1",
        "[::1]",
    ] {
        let way = goes(at, &key, host, port).await.expect("an answer");
        assert_eq!(get(way.expect(host)).await, HELLO, "{host}");
    }

    // Another program of this computer, which has the port and not the key.
    let wrong = "0".repeat(key.len());
    for wrong in ["", "x", &key[1..], &wrong, &format!("{key}0")] {
        assert!(goes(at, wrong, "localhost", port).await.is_err());
    }
    for start in [
        &[5, 1, 0][..],
        &[4, 1, 0, 80, 127, 0, 0, 1, 0],
        b"GET / HTTP/1.1\r\n\r\n",
    ] {
        let mut way = TcpStream::connect(("127.0.0.1", at)).await.expect("there");
        way.write_all(start).await.expect("said");
        let mut told = Vec::new();
        let ends = tokio::time::timeout(PATIENCE, way.read_to_end(&mut told)).await;
        // What was not read of it breaks the connection off.
        let _ = ends.expect("it is closed");
        assert!(told.is_empty() || told == [5, 0xff], "{told:?}");
    }

    // A name with more dots than a system knows is nobody's, and no rule of the engine's has it.
    let dots = goes(at, &key, "localhost..", port).await;
    assert_eq!(dots.expect("an answer").err(), Some(4));

    // What does not come through is known by its port.
    let unused = {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
        listener.local_addr().expect("its port").port()
    };
    let refused = goes(at, &key, "localhost", unused)
        .await
        .expect("an answer");
    assert_eq!(refused.err(), Some(5));
    assert_eq!(door.why(unused), Some(Why::Nothing));
    let own = url::Url::parse(&session.origin).expect("an address").port();
    let own = own.expect("a port");
    let refused = goes(at, &key, "localhost", own).await.expect("an answer");
    assert_eq!((refused.err(), door.why(own)), (Some(1), Some(Why::Own)));
    let patch = json!({"patch": {"enablePreviewTunnel": false}});
    call(&session, "server.updateSettings", &patch).await;
    let refused = goes(at, &key, "localhost", port).await.expect("an answer");
    assert_eq!((refused.err(), door.why(port)), (Some(1), Some(Why::Off)));
    let patch = json!({"patch": {"enablePreviewTunnel": true}});
    call(&session, "server.updateSettings", &patch).await;
    let way = goes(at, &key, "localhost", port).await.expect("an answer");
    assert!(way.is_ok() && door.why(port).is_none());

    // Another host is reached from here, where this machine has an address besides its own.
    let probe = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).expect("a socket");
    if probe.connect(("192.0.2.1", 9)).is_ok() {
        let here = probe.local_addr().expect("an address").ip();
        let listener = TcpListener::bind((here, 0)).await.expect("a port");
        let there = listener.local_addr().expect("its port").port();
        let takes = async { listener.accept().await.expect("it comes").0 };
        let name = here.to_string();
        let (way, mut taken) = tokio::join!(goes(at, &key, &name, there), takes);
        let mut way = way.expect("an answer").expect("a way");
        way.write_all(b"hello").await.expect("said");
        let mut heard = [0; 5];
        taken.read_exact(&mut heard).await.expect("heard");
        assert_eq!(&heard, b"hello");
    }

    // One that is open ends with the door, and nobody listens any more.
    let mut way = way.expect("a way");
    client.act(Action::Unwatch { number: 1 });
    let mut rest = Vec::new();
    let ends = tokio::time::timeout(PATIENCE, way.read_to_end(&mut rest)).await;
    let _ = ends.expect("it ends");
    let gone = async {
        while TcpStream::connect(("127.0.0.1", at)).await.is_ok() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    };
    let gone = tokio::time::timeout(PATIENCE, gone).await;
    gone.expect("nobody listens");
    drop(client);
    server.kill().await;
}

/// For an engine that never asks a proxy for `localhost` itself.
#[tokio::test]
async fn another_name_leads_there_and_the_program_hears_its_own() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start(&home, 0).await;
    let session = server.pair().await;
    // It answers with what it was asked, as a page.
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let port = listener.local_addr().expect("its port").port();
    tokio::spawn(async move {
        while let Ok((mut asks, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut heard = Vec::new();
                while !heard.ends_with(b"\r\n\r\n") {
                    let Ok(sign) = asks.read_u8().await else {
                        return;
                    };
                    heard.push(sign);
                }
                let head = "HTTP/1.0 200 OK\r\nContent-Type: text/html\r\n\r\n";
                let _ = asks.write_all(head.as_bytes()).await;
                let _ = asks.write_all(&heard).await;
            });
        }
    });
    let (wake, mut woke) = mpsc::unbounded_channel();
    let client = Client::start(session, move || {
        let _ = wake.send(());
    });
    let mut client = client.expect("a thread");
    let names = StandIn::new(u128::MAX);
    let door = Door::standing_in(names.clone());
    client.act(Action::Door {
        number: 1,
        door: door.clone(),
    });
    assert_eq!(seen(&mut client, &mut woke, 1).await, Seen::Open);
    let (at, key) = read(&door);

    let own = format!("http://localhost:{port}/");
    let there = names.address(&own).expect("another name");
    let there = url::Url::parse(&there).expect("an address");
    let name = there.host_str().expect("a name");
    let way = goes(at, &key, name, port).await.expect("an answer");
    let mut way = way.expect("a way");
    let ask = format!("GET / HTTP/1.1\r\nHost: {name}:{port}\r\nReferer: {there}\r\n\r\n");
    way.write_all(ask.as_bytes()).await.expect("asked");
    let mut answer = String::new();
    let ends = tokio::time::timeout(PATIENCE, way.read_to_string(&mut answer)).await;
    ends.expect("in time").expect("an answer");
    // The program heard `localhost`, and of what it says the address has the other name again.
    let (_, page) = answer.split_once("\r\n\r\n").expect("a head");
    let expected = format!("GET / HTTP/1.1\r\nHost: localhost:{port}\r\nReferer: {there}\r\n\r\n");
    assert_eq!(page, expected);

    // Nothing else, neither the server's nor another site's: the engine goes there by itself.
    let other = StandIn::new(0).address(&own).expect("another's name");
    let other = url::Url::parse(&other).expect("an address");
    let other = other.host_str().expect("a name");
    for host in [
        "localhost",
        "app.localhost",
        "127.0.0.1",
        "example.com",
        other,
    ] {
        let refused = goes(at, &key, host, port).await.expect("an answer");
        assert_eq!(refused.err(), Some(2), "{host}");
    }
    drop(client);
    server.kill().await;
}
