//! The preview tunnel: what is refused, against upstream's own, and a way
//! through to a port of this machine that ends when it should.

use futures_util::{SinkExt as _, StreamExt as _};
use http_body_util::{BodyExt as _, Empty};
use hyper::body::Bytes;
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::support::{PATIENCE, Server};

/// A port nothing listens on.
async fn closed() -> anyhow::Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    Ok(listener.local_addr()?.port())
}

#[tokio::test]
async fn refuses_as_upstream_does() -> anyhow::Result<()> {
    let recorded: Vec<Value> = serde_json::from_str(include_str!("../fixtures/tunnel.json"))?;
    assert!(recorded.len() > 15);
    let server = Server::start(None).await?;
    let (own, dead) = (
        server.address.port().to_string(),
        closed().await?.to_string(),
    );
    let client = Client::builder(TokioExecutor::new()).build_http::<Empty<Bytes>>();
    for case in recorded {
        server.settings.set(case["disabled"] != true);
        let ticket = match case["scope"].as_str() {
            Some("orchestration:read") => "reader",
            _ => "stranger",
        };
        let query = case["query"].as_str().unwrap_or_default();
        let query = query.replace("<own>", &own).replace("<closed>", &dead);
        let uri = format!(
            "http://{}/api/preview/tunnel?{query}&wsTicket={ticket}",
            server.address
        );
        let mut request = hyper::Request::builder().uri(uri);
        if case["upgrade"] != false {
            request = request
                .header("connection", "Upgrade")
                .header("upgrade", "websocket")
                .header("sec-websocket-version", "13")
                .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==");
        }
        let response = client.request(request.body(Empty::new())?).await?;
        let status = response.status().as_u16();
        let header = |name: &str| {
            let value = response.headers().get(name);
            value
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        };
        let kind = header("content-type");
        let marks: Vec<&str> = response
            .headers()
            .keys()
            .map(hyper::header::HeaderName::as_str)
            .filter(|name| name.starts_with("x-t3-"))
            .collect();
        let marks = json!(marks);
        let body = response.into_body().collect().await?.to_bytes();
        let mut body = String::from_utf8(body.to_vec())?
            .replace(&own, "<own>")
            .replace(&dead, "<closed>");
        if let Ok(mut said) = serde_json::from_str::<Value>(&body) {
            said["traceId"] = "-".into();
            body = talia_json::stringify(&said);
        }
        assert_eq!(
            json!([status, kind, marks, body]),
            json!([
                case["status"],
                case["answerType"],
                case["marks"],
                case["answer"]
            ]),
            "{}",
            case["name"]
        );
    }
    server.stop().await
}

type Tunnel = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// A tunnel to a port of `address`, and the end of it there.
async fn through(server: &Server, address: &str) -> anyhow::Result<(Tunnel, TcpStream)> {
    let listener = TcpListener::bind(address).await?;
    let port = listener.local_addr()?.port();
    let url = format!(
        "ws://{}/api/preview/tunnel?port={port}&wsTicket=stranger",
        server.address
    );
    let connect = tokio_tungstenite::connect_async(url);
    let (tunnel, there) = tokio::try_join!(async { Ok(connect.await?.0) }, async {
        anyhow::Ok(listener.accept().await?.0)
    })?;
    Ok((tunnel, there))
}

/// Bytes go both ways.
async fn carries(tunnel: &mut Tunnel, there: &mut TcpStream) -> anyhow::Result<()> {
    tunnel.send(Message::binary(b"asked".to_vec())).await?;
    let mut heard = [0; 5];
    there.read_exact(&mut heard).await?;
    assert_eq!(&heard, b"asked");
    there.write_all(b"answered").await?;
    let mut said = Vec::new();
    while said.len() < 8 {
        match tunnel.next().await {
            Some(Ok(Message::Binary(bytes))) => said.extend_from_slice(&bytes),
            other => anyhow::bail!("{other:?}"),
        }
    }
    assert_eq!(said, b"answered");
    Ok(())
}

/// Both ends are told it is over.
async fn ends(mut tunnel: Tunnel, mut there: TcpStream) -> anyhow::Result<()> {
    let both = async {
        let closed = loop {
            match tunnel.next().await {
                Some(Ok(Message::Close(frame))) => break frame,
                Some(Ok(_)) => {}
                other => anyhow::bail!("{other:?}"),
            }
        };
        assert_eq!(closed.map(|frame| u16::from(frame.code)), Some(1000));
        assert_eq!(there.read(&mut [0; 8]).await?, 0);
        Ok(())
    };
    tokio::time::timeout(PATIENCE, both).await?
}

#[tokio::test]
async fn a_tunnel_reaches_a_loopback_port_until_something_ends_it() -> anyhow::Result<()> {
    let server = Server::start(None).await?;

    // Whatever listens hangs up.
    let (mut tunnel, mut there) = through(&server, "127.0.0.1:0").await?;
    carries(&mut tunnel, &mut there).await?;
    drop(there);
    let next = tokio::time::timeout(PATIENCE, tunnel.next()).await?;
    assert!(matches!(next, Some(Ok(Message::Close(_)))), "{next:?}");

    // Or the client does.
    let (mut tunnel, mut there) = through(&server, "127.0.0.1:0").await?;
    carries(&mut tunnel, &mut there).await?;
    tunnel.close(None).await?;
    let read = tokio::time::timeout(PATIENCE, there.read(&mut [0; 8])).await??;
    assert_eq!(read, 0);

    // The session is revoked.
    let (mut tunnel, mut there) = through(&server, "127.0.0.1:0").await?;
    carries(&mut tunnel, &mut there).await?;
    let open = server.open.lock().map(|open| open.clone());
    for session in open.unwrap_or_default() {
        session.cancel();
    }
    ends(tunnel, there).await?;

    // The switch is turned off, and on again for one only of IPv6.
    let (mut tunnel, mut there) = through(&server, "127.0.0.1:0").await?;
    carries(&mut tunnel, &mut there).await?;
    server.settings.set(true);
    carries(&mut tunnel, &mut there).await?;
    server.settings.set(false);
    ends(tunnel, there).await?;
    server.settings.set(true);

    // Off counts though it is on again before anything has looked.
    let (mut tunnel, mut there) = through(&server, "127.0.0.1:0").await?;
    carries(&mut tunnel, &mut there).await?;
    server.settings.set(false);
    server.settings.set(true);
    ends(tunnel, there).await?;
    let (mut tunnel, mut there) = through(&server, "[::1]:0").await?;
    carries(&mut tunnel, &mut there).await?;

    // And the server stops.
    let (_, hook) = &server.app.stop[0];
    hook().await.map_err(|error| anyhow::anyhow!("{error}"))?;
    ends(tunnel, there).await
}

#[tokio::test]
async fn an_answer_arrives_whole_though_the_client_is_still_sending() -> anyhow::Result<()> {
    // More than the client takes unread, less than the server can hold back.
    const ANSWER: usize = 1024 * 1024;
    let server = Server::start(None).await?;
    let (tunnel, there) = through(&server, "127.0.0.1:0").await?;
    // The port answers, ends its side and reads on, until the tunnel lets go.
    let port = tokio::spawn(async move {
        let (mut read, mut write) = there.into_split();
        let answering = async {
            write.write_all(&vec![7; ANSWER]).await?;
            write.shutdown().await
        };
        let mut unread = tokio::io::sink();
        let _ = tokio::join!(answering, tokio::io::copy(&mut read, &mut unread));
    });
    let (mut to, mut from) = tunnel.split();
    let sending = tokio::spawn(async move {
        while to.send(Message::binary(vec![1])).await.is_ok() {
            tokio::task::yield_now().await;
        }
    });
    // The client reads only once the tunnel has let go of the port, with
    // the answer's end still on the way; or a moment later, should it not
    // fit in between.
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), port).await;
    let all = async {
        let mut heard = 0;
        let code = loop {
            match from.next().await {
                Some(Ok(Message::Binary(bytes))) => heard += bytes.len(),
                Some(Ok(Message::Close(frame))) => break frame.map(|frame| u16::from(frame.code)),
                Some(Ok(_)) => {}
                other => anyhow::bail!("after {heard} bytes: {other:?}"),
            }
        };
        // Reading on sends the client's own close.
        while from.next().await.is_some_and(|more| more.is_ok()) {}
        Ok((heard, code))
    };
    let heard = tokio::time::timeout(PATIENCE, all).await??;
    assert_eq!(heard, (ANSWER, Some(1000)));
    sending.await?;
    server.stop().await
}

#[tokio::test]
async fn a_large_message_passes_as_upstream_lets_it() -> anyhow::Result<()> {
    // Above what the server's own sockets take.
    const LARGE: usize = 20 * 1024 * 1024;
    let server = Server::start(None).await?;
    let (mut tunnel, mut there) = through(&server, "127.0.0.1:0").await?;
    let sending = async {
        tunnel.send(Message::binary(vec![3; LARGE])).await?;
        Ok(())
    };
    let mut heard = vec![0; LARGE];
    let hearing = async {
        there.read_exact(&mut heard).await?;
        anyhow::Ok(())
    };
    tokio::time::timeout(PATIENCE, async { tokio::try_join!(sending, hearing) }).await??;
    assert!(heard.iter().all(|byte| *byte == 3));
    server.stop().await
}
