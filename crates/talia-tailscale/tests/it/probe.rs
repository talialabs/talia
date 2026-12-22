//! Only this server's descriptor counts.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;

use talia_prims::SystemClock;
use talia_tailscale::{Answerer, answers_as, who_answers};

/// Answers one request with `status` and `body`, and hands back its first line.
fn answer_once(status: &str, body: &str) -> (String, std::thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = listener.local_addr().expect("an address").port();
    let answer = format!(
        "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    let served = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("a connection");
        let mut request = [0; 1024];
        let read = stream.read(&mut request).expect("a request");
        stream.write_all(answer.as_bytes()).expect("answered");
        let text = String::from_utf8_lossy(&request[..read]).into_owned();
        text.lines().next().unwrap_or_default().to_owned()
    });
    (format!("http://127.0.0.1:{port}/"), served)
}

#[tokio::test]
async fn only_this_server_counts() {
    let clock = SystemClock::new();
    for (status, body, ours) in [
        ("200 OK", r#"{"environmentId":"this"}"#, true),
        ("200 OK", r#"{"environmentId":"another"}"#, false),
        ("404 Not Found", r#"{"environmentId":"this"}"#, false),
        ("200 OK", "<html>", false),
    ] {
        let (url, served) = answer_once(status, body);
        assert_eq!(
            answers_as(&clock, &url, "this").await,
            ours,
            "{status} {body}"
        );
        let asked = served.join().expect("served");
        assert_eq!(asked, "GET /.well-known/t3/environment HTTP/1.1");
    }
    // Nobody there.
    assert!(!answers_as(&clock, "http://127.0.0.1:1/", "this").await);
}

#[tokio::test]
async fn a_gateway_with_nothing_behind_it_is_nobody() {
    let clock = SystemClock::new();
    for (status, body, answerer) in [
        (
            "200 OK",
            r#"{"environmentId":"a"}"#,
            Answerer::Server("a".to_owned()),
        ),
        ("502 Bad Gateway", "", Answerer::Nobody),
        ("503 Service Unavailable", "", Answerer::Nobody),
        ("504 Gateway Timeout", "", Answerer::Nobody),
        ("404 Not Found", "", Answerer::Other),
        ("200 OK", "<html>", Answerer::Other),
    ] {
        let (url, served) = answer_once(status, body);
        assert_eq!(who_answers(&clock, &url).await, answerer, "{status} {body}");
        served.join().expect("served");
    }
    let nobody = who_answers(&clock, "http://127.0.0.1:1/").await;
    assert_eq!(nobody, Answerer::Nobody);
}
