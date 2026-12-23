//! Files over 50 MiB: only over a direct connection, to the disk as they arrive,
//! with room kept for them and nothing left of one that breaks off.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use talia_app::RpcRequest;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

use crate::support::Server;

const LARGE: usize = 51 * 1024 * 1024;
const GIB: u64 = 1024 * 1024 * 1024;

async fn issue(server: &Server, size: usize) -> (String, String) {
    let input = json!({ "type": "file", "name": "big.zip", "mimeType": "application/zip",
        "sizeBytes": size });
    let request = RpcRequest::local("attachments.createUploadUrl", input);
    let issued: Value = server.app.rpc.call(request).await.expect("a URL");
    let text = |key: &str| issued[key].as_str().expect("text").to_owned();
    (text("relativeUrl"), text("attachmentId"))
}

fn attachments(server: &Server) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(server.state_dir.join("attachments"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// Waits, without sleeping, until `done`.
async fn until(what: &str, done: impl Fn() -> bool) {
    let limit = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < limit, "{what}");
        tokio::task::yield_now().await;
    }
}

fn parts(server: &Server) -> Vec<PathBuf> {
    let directory = server.state_dir.join("attachments");
    attachments(server)
        .into_iter()
        .filter(|name| name.ends_with(".part"))
        .map(|name| directory.join(name))
        .collect()
}

/// An upload that has sent its head and `sent` bytes, and no more.
async fn started(server: &Server, url: &str, size: usize, sent: usize) -> TcpStream {
    let before = parts(server).len();
    let mut stream = TcpStream::connect(server.address())
        .await
        .expect("connected");
    let head = format!("POST {url} HTTP/1.1\r\nhost: x\r\ncontent-length: {size}\r\n\r\n");
    stream.write_all(head.as_bytes()).await.expect("sent");
    stream.write_all(&vec![7; sent]).await.expect("sent");
    until("the upload is being written", || {
        let parts = parts(server);
        parts.len() > before
            && parts
                .iter()
                .any(|part| part.metadata().is_ok_and(|file| file.len() > 0))
    })
    .await;
    stream
}

#[tokio::test]
async fn a_direct_connection_takes_a_file_over_the_usual_limit() {
    let server = Server::start(None).await;
    let (url, id) = issue(&server, LARGE).await;
    let bytes = vec![3; LARGE];
    let answer = server.send("POST", &url, &[], bytes, false).await;
    assert_eq!(answer.status, 204);
    let stored = server.state_dir.join(format!("attachments/{id}.zip"));
    assert_eq!(stored.metadata().expect("stored").len(), LARGE as u64);
    assert_eq!(attachments(&server), [format!("{id}.zip")]);
}

#[tokio::test]
async fn a_relayed_connection_is_refused_a_large_file() {
    let server = Server::start(None).await;
    for header in [
        ("cf-ray", "1"),
        ("x-forwarded-for", "203.0.113.9"),
        ("x-forwarded-for", "192.168.1.9"),
        ("forwarded", "for=192.168.1.9"),
    ] {
        let (url, _) = issue(&server, LARGE).await;
        let headers = [(header.0.to_owned(), header.1.to_owned())];
        // Refused before the body is read.
        let answer = server
            .send("POST", &url, &headers, vec![0; LARGE], false)
            .await;
        assert_eq!(answer.status, 413, "{header:?}");
        assert_eq!(answer.body, b"This connection accepts files up to 50 MB.");
    }
    assert!(attachments(&server).is_empty());
}

#[tokio::test]
async fn a_tailnet_forwarded_by_tailscale_serve_is_direct() {
    let server = Server::start(None).await;
    let (url, _) = issue(&server, LARGE).await;
    let headers = [("x-forwarded-for".to_owned(), "100.101.102.103".to_owned())];
    let answer = server
        .send("POST", &url, &headers, vec![1; LARGE], false)
        .await;
    assert_eq!(answer.status, 204);
}

#[tokio::test]
async fn the_disk_keeps_room_for_the_uploads_under_way() {
    // Room for one file of this size and its copy, not for two.
    let size = LARGE as u64;
    let server = Server::start_with_disk(GIB + 2 * size + size).await;
    let (url, _) = issue(&server, LARGE).await;
    let first = started(&server, &url, LARGE, 1024).await;

    let (url, id) = issue(&server, LARGE).await;
    let answer = server.send("POST", &url, &[], vec![1; LARGE], false).await;
    assert_eq!(answer.status, 507);
    assert_eq!(answer.body, b"Not enough disk space for this file.");

    // A small file needs no room kept.
    let (small, _) = issue(&server, 3).await;
    let answer = server.send("POST", &small, &[], vec![1; 3], false).await;
    assert_eq!(answer.status, 204);

    // The first gives up: its file and its room are gone.
    drop(first);
    until("the unfinished file goes", || parts(&server).is_empty()).await;
    let answer = server.send("POST", &url, &[], vec![1; LARGE], false).await;
    assert_eq!(answer.status, 204);
    assert!(
        server
            .state_dir
            .join(format!("attachments/{id}.zip"))
            .exists()
    );
}

#[tokio::test]
async fn an_upload_that_breaks_off_leaves_nothing() {
    let server = Server::start(None).await;
    for size in [LARGE, 1000] {
        let (url, _) = issue(&server, size).await;
        let stream = started(&server, &url, size, 500).await;
        drop(stream);
        until("the unfinished file goes", || {
            attachments(&server).is_empty()
        })
        .await;
    }
}

#[tokio::test]
async fn a_large_upload_that_goes_quiet_is_given_up() {
    let server = Server::start(None).await;
    let (url, _) = issue(&server, LARGE).await;
    let mut stream = started(&server, &url, LARGE, 1024).await;
    until("the upload waits for more", || server.clock.sleepers() > 0).await;
    server.clock.advance(Duration::from_secs(5 * 60)).await;
    let mut answer = [0; 12];
    stream.read_exact(&mut answer).await.expect("an answer");
    assert_eq!(&answer, b"HTTP/1.1 500");
    until("the unfinished file goes", || {
        attachments(&server).is_empty()
    })
    .await;
}

/// Sends the rest of an upload and reads how it was answered.
async fn finish(mut stream: TcpStream, byte: u8, rest: usize) -> u16 {
    stream.write_all(&vec![byte; rest]).await.expect("sent");
    let mut answer = [0; 12];
    stream.read_exact(&mut answer).await.expect("an answer");
    let status = std::str::from_utf8(&answer[9..]).expect("a status");
    status.parse().expect("a number")
}

#[tokio::test]
async fn two_uploads_to_one_address_publish_one_file() {
    let server = Server::start(None).await;
    for (second, expected) in [(7, [204, 204]), (8, [204, 409])] {
        let (url, id) = issue(&server, 1000).await;
        let first = started(&server, &url, 1000, 500).await;
        let other = started(&server, &url, 1000, 500).await;
        let answers = [
            finish(first, 7, 500).await,
            finish(other, second, 500).await,
        ];
        assert_eq!(answers, expected);
        let stored = server.state_dir.join(format!("attachments/{id}.zip"));
        assert_eq!(std::fs::read(stored).expect("stored"), vec![7; 1000]);
        assert!(parts(&server).is_empty());
    }
}

#[tokio::test]
async fn a_stop_ends_the_uploads_under_way_and_takes_their_files() {
    let server = Server::start(None).await;
    let (url, _) = issue(&server, LARGE).await;
    let large = started(&server, &url, LARGE, 1024).await;
    let (url, _) = issue(&server, 1000).await;
    let small = started(&server, &url, 1000, 500).await;
    for (_, hook) in &server.app.stop {
        hook().await.expect("stopped");
    }
    // Gone by the time the hook answers, not some time later.
    assert!(attachments(&server).is_empty());
    for stream in [large, small] {
        assert_eq!(finish(stream, 7, 0).await, 500);
    }
}
