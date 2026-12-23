use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

use super::of_environment;
use crate::transport::{Body, Transport};

fn environment(variables: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> + use<> {
    let variables: Vec<(String, String)> = variables
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    move |name| {
        let found = variables.iter().find(|(known, _)| known == name);
        found.map(|(_, value)| value.clone())
    }
}

#[test]
fn a_proxy_is_used_only_when_node_would_use_it() {
    let proxied = |variables: &[(&str, &str)], address: &str| {
        of_environment(environment(variables))
            .and_then(|all| all.intercept(&address.parse().unwrap()))
            .map(|proxy| proxy.uri().to_string())
    };
    let proxy = ("HTTP_PROXY", "http://proxy.test:3128");
    let on = ("NODE_USE_ENV_PROXY", "1");
    assert_eq!(proxied(&[proxy], "http://peer.test/"), None);
    assert_eq!(proxied(&[on], "http://peer.test/"), None);
    let expected = Some("http://proxy.test:3128/".to_owned());
    assert_eq!(proxied(&[on, proxy], "http://peer.test/"), expected);
    // The one for http serves https when there is no other.
    assert_eq!(proxied(&[on, proxy], "https://peer.test/"), expected);
    let except = ("no_proxy", "peer.test");
    assert_eq!(proxied(&[on, proxy, except], "https://peer.test/"), None);
}

/// Reads the head of a request.
async fn head(stream: &mut TcpStream) -> String {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(stream.read_u8().await.unwrap());
    }
    String::from_utf8(head).unwrap()
}

#[tokio::test]
async fn a_request_goes_through_the_proxys_tunnel() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let proxy = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let asked = head(&mut stream).await;
        stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
        // What goes through the tunnel is for the peer, which this plays too.
        let request = head(&mut stream).await;
        let answer = b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nhi";
        stream.write_all(answer).await.unwrap();
        (asked, request)
    });
    let address = format!("http://user:word@127.0.0.1:{port}");
    let variables = [("NODE_USE_ENV_PROXY", "1"), ("http_proxy", &address)];
    let transport = Transport::new(environment(&variables));
    // A name nothing resolves: only the proxy knows where it is.
    let reply = transport
        .send(
            hyper::Method::GET,
            "http://peer.invalid/thread",
            hyper::HeaderMap::new(),
            Body::None,
        )
        .await;
    assert_eq!(reply.ok().map(|reply| reply.body), Some(b"hi".to_vec()));
    let (asked, request) = proxy.await.unwrap();
    assert!(
        asked.starts_with("CONNECT peer.invalid:80 HTTP/1.1\r\n"),
        "{asked}"
    );
    assert!(asked.contains("Basic dXNlcjp3b3Jk"), "{asked}");
    assert!(request.starts_with("GET /thread HTTP/1.1\r\n"), "{request}");
    assert!(!request.to_lowercase().contains("proxy-authorization"));
}
