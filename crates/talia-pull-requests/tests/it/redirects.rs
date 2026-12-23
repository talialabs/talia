//! Redirects of a request with a text in it: over `gh`'s socket none leads to
//! another origin (`GitHubHttpClient.ts`), without it `fetch` follows.

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use talia_pull_requests::github::{HeaderMap, Method, Transport};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::net::{TcpListener, UnixListener};

/// The request lines a server was asked, in order.
type Asked = Arc<Mutex<Vec<String>>>;

/// Reads one request and redirects `/first` to `location`; all else is found.
async fn answer(mut stream: impl AsyncRead + AsyncWrite + Unpin, to: (u16, &str), asked: &Asked) {
    let mut request = Vec::new();
    let mut chunk = [0; 1024];
    loop {
        let text = String::from_utf8_lossy(&request).into_owned();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let length = head.lines().find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().unwrap())
            });
            if body.len() >= length.unwrap_or(0) {
                break;
            }
        }
        let read = stream.read(&mut chunk).await.unwrap();
        assert_ne!(read, 0, "the request was cut short");
        request.extend_from_slice(&chunk[..read]);
    }
    let text = String::from_utf8(request).unwrap();
    let line = text.lines().next().unwrap().to_owned();
    let mut head = match line.split(' ').nth(1) {
        Some("/first") => format!("HTTP/1.1 {} Moved\r\nlocation: {}\r\n", to.0, to.1),
        _ => "HTTP/1.1 200 OK\r\n".to_owned(),
    };
    asked.lock().unwrap().push(line);
    write!(head, "content-length: 0\r\nconnection: close\r\n\r\n").unwrap();
    stream.write_all(head.as_bytes()).await.unwrap();
}

/// The status and what was asked, for one request over a socket.
async fn over_socket(
    status: u16,
    location: &'static str,
    method: Method,
    body: Option<&str>,
) -> (u16, Vec<String>) {
    // A socket's path has to be short, which the temporary folder's may not be.
    let folder = tempfile::tempdir_in("/tmp").unwrap();
    let socket = folder.path().join("gh.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let asked = Asked::default();
    let seen = Arc::clone(&asked);
    let server = tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            answer(stream, (status, location), &seen).await;
        }
    });
    let answered = Transport::default()
        .send(
            method,
            "https://api.github.invalid/first",
            HeaderMap::new(),
            body.map(|body| body.as_bytes().to_vec()),
            1024,
            Some(&socket),
        )
        .await
        .unwrap();
    server.abort();
    let asked = asked.lock().unwrap().clone();
    (answered.status, asked)
}

#[tokio::test]
async fn over_the_socket_a_text_is_not_sent_on_to_another_origin() {
    for status in [301, 302, 303, 307, 308] {
        for method in [Method::POST, Method::PATCH] {
            let elsewhere = "https://elsewhere.invalid/taken";
            let (answered, asked) =
                over_socket(status, elsewhere, method.clone(), Some("a comment")).await;
            assert_eq!(answered, status, "{method}");
            assert_eq!(asked, [format!("{method} /first HTTP/1.1")], "{status}");
        }
    }
}

#[tokio::test]
async fn over_the_socket_other_redirects_are_followed() {
    // A text stays at its own origin, and a request without one goes on.
    let (answered, asked) = over_socket(307, "/taken", Method::POST, Some("a comment")).await;
    assert_eq!(answered, 200);
    assert_eq!(asked, ["POST /first HTTP/1.1", "POST /taken HTTP/1.1"]);
    let elsewhere = "https://elsewhere.invalid/taken";
    let (answered, asked) = over_socket(307, elsewhere, Method::GET, None).await;
    assert_eq!(answered, 200);
    assert_eq!(asked, ["GET /first HTTP/1.1", "GET /taken HTTP/1.1"]);
}

#[tokio::test]
async fn without_the_socket_a_text_follows_to_another_origin() {
    let asked = Asked::default();
    let [first, second] = [
        TcpListener::bind("127.0.0.1:0").await.unwrap(),
        TcpListener::bind("127.0.0.1:0").await.unwrap(),
    ];
    let url = format!("http://{}/first", first.local_addr().unwrap());
    let taken = format!("http://{}/taken", second.local_addr().unwrap());
    let seen = Arc::clone(&asked);
    let server = tokio::spawn(async move {
        let (stream, _) = first.accept().await.unwrap();
        answer(stream, (307, &taken), &seen).await;
        let (stream, _) = second.accept().await.unwrap();
        answer(stream, (307, &taken), &seen).await;
    });
    let answered = Transport::default()
        .send(
            Method::POST,
            &url,
            HeaderMap::new(),
            Some(b"a comment".to_vec()),
            1024,
            None,
        )
        .await
        .unwrap();
    server.await.unwrap();
    assert_eq!(answered.status, 200);
    let asked = asked.lock().unwrap().clone();
    assert_eq!(asked, ["POST /first HTTP/1.1", "POST /taken HTTP/1.1"]);
}
