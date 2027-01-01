//! A large message on a slow link, against a socket whose other end the test holds. The tests' time
//! runs ahead by itself when everything waits.

use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message as Frame;
use tokio_tungstenite::tungstenite::protocol::Role;

use super::super::*;
use crate::client::calls::tests::{Server, held, worker};
use crate::send::{Outgoing, Picture};
use crate::transport;

/// A link over which what the client writes moves at 8 KiB a second, or not at all.
async fn slow(moves: bool) -> (Link, Server) {
    let (near, far) = tokio::io::duplex(8 * 1024);
    let (inner, server) = tokio::io::duplex(1 << 21);
    let (mut from_client, mut to_client) = tokio::io::split(far);
    let (mut from_server, mut to_server) = tokio::io::split(inner);
    tokio::spawn(async move {
        if !moves {
            // Nothing is read, and the other end stays open.
            std::future::pending::<()>().await;
        }
        let mut bytes = [0; 8 * 1024];
        loop {
            sleep(Duration::from_secs(1)).await;
            let Ok(length @ 1..) = from_client.read(&mut bytes).await else {
                return;
            };
            if to_server.write_all(&bytes[..length]).await.is_err() {
                return;
            }
        }
    });
    tokio::spawn(async move { tokio::io::copy(&mut from_server, &mut to_client).await });
    let near: Box<dyn transport::Stream> = Box::new(near);
    let socket = WebSocketStream::from_raw_socket(near, Role::Client, None).await;
    let server = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
    let pages = mpsc::unbounded_channel().0;
    (Link::new(socket, Conversation::new(None), pages), server)
}

/// The next request that is not for the thread list: its id, method and payload.
pub(in crate::client) async fn asked(server: &mut Server) -> (String, String, Value) {
    while let Some(Ok(frame)) = server.next().await {
        let mut said: Value = serde_json::from_str(&frame.into_text().unwrap()).unwrap();
        if said["_tag"] == "Request" && said["tag"] != "orchestration.subscribeShell" {
            let id = said["id"].as_str().unwrap().to_owned();
            let method = said["tag"].as_str().unwrap().to_owned();
            held(&method, &said["payload"]);
            return (id, method, said["payload"].take());
        }
    }
    panic!("the client has gone");
}

pub(in crate::client) async fn say(server: &mut Server, frame: Value) {
    server.send(Frame::text(frame.to_string())).await.unwrap();
}

/// A message with a picture that takes well over a minute on the slow link.
fn large() -> Action {
    let mut bytes = vec![0x89, b'P', b'N', b'G'];
    bytes.resize(600_000, 0);
    let picture = Picture::new("large.png", bytes).unwrap();
    Action::Send {
        thread: "t".to_owned(),
        message: Outgoing {
            text: "Look".to_owned(),
            pictures: vec![picture],
            ..Outgoing::default()
        },
    }
}

#[tokio::test(start_paused = true)]
async fn a_picture_on_a_slow_link_stops_neither_reading_nor_stop_and_is_given_its_time() {
    let (mut worker, actions, mut said) = worker();
    // It moves: nothing else is opened beside it.
    worker.spares.forbid();
    let (mut link, mut server) = slow(true).await;
    let (_pages, mut incoming) = mpsc::unbounded_channel();
    let follow = Follow::always("subscribeServerConfig", json!({}));
    actions.send(Action::Follow { number: 1, follow }).unwrap();
    actions.send(large()).unwrap();
    let began = Instant::now();
    let (ended, ()) = tokio::join!(worker.converse(&mut link, &mut incoming), async {
        let (following, ..) = asked(&mut server).await;
        sleep(Duration::from_secs(5)).await;
        // The server is heard while the picture goes out…
        let chunk = json!({"_tag": "Chunk", "requestId": following, "values": [1]});
        say(&mut server, chunk).await;
        let heard = said.recv().await;
        assert!(matches!(heard, Some(Event::Streamed { number: 1, .. })));
        assert!(began.elapsed() < Duration::from_secs(10));
        // …and Stop is taken, to go out after it.
        actions
            .send(Action::Stop {
                thread: "t".to_owned(),
            })
            .unwrap();
        let (upload, method, payload) = asked(&mut server).await;
        assert_eq!(method, UPLOAD);
        assert!(payload["attachments"][0]["dataUrl"].as_str().unwrap().len() > 800_000);
        assert!(
            began.elapsed() > Duration::from_secs(90),
            "{:?}",
            began.elapsed()
        );
        let (_, _, stop) = asked(&mut server).await;
        assert_eq!(stop["type"], "thread.stop");
        let picture = json!({
            "type": "image", "id": "a", "name": "large.png", "mimeType": "image/png",
            "sizeBytes": 600_000,
        });
        let stored = json!({"_tag": "Success", "value": {"attachments": [picture]}});
        say(
            &mut server,
            json!({"_tag": "Exit", "requestId": upload, "exit": stored}),
        )
        .await;
        // Neither Stop's minute nor the upload's was over, and the connection stood: the message
        // comes back only because its turn was stopped since.
        let Some(Event::NotSent {
            message, reason, ..
        }) = said.recv().await
        else {
            panic!("it does not come back");
        };
        assert_eq!(message.pictures.len(), 1);
        assert_eq!(reason, crate::send::STOPPED);
        assert!(said.try_recv().is_err());
        actions.send(Action::Close).unwrap();
    });
    assert!(matches!(ended, Ended::Closed));
}

#[tokio::test(start_paused = true)]
async fn a_long_message_that_no_longer_moves_holds_the_connection_no_longer() {
    let (mut worker, actions, _said) = worker();
    let (mut link, _server) = slow(false).await;
    let (_pages, mut incoming) = mpsc::unbounded_channel();
    actions.send(large()).unwrap();
    let began = Instant::now();
    let ended = worker.converse(&mut link, &mut incoming).await;
    assert!(matches!(ended, Ended::Lost(reason) if reason == "The server stopped answering."));
    assert!(
        began.elapsed() < Duration::from_secs(20),
        "{:?}",
        began.elapsed()
    );
}
