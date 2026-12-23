use std::sync::Arc;

use talia_net::Proxies;
use talia_prims::SystemClock;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

use super::{Body, Transport};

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

/// Reads the head of a request.
async fn head(stream: &mut TcpStream) -> String {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(stream.read_u8().await.unwrap());
    }
    String::from_utf8(head).unwrap()
}

#[tokio::test]
async fn a_link_goes_through_the_environments_proxy() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let proxy = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let request = head(&mut stream).await;
        let answer = b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nhi";
        stream.write_all(answer).await.unwrap();
        request
    });
    let address = format!("http://user:word@127.0.0.1:{port}");
    let variables = [("NODE_USE_ENV_PROXY", "1"), ("http_proxy", &address)];
    let clock = Arc::new(SystemClock::new());
    let proxies = Proxies::from_variables(environment(&variables), clock);
    let transport = Transport::new(Arc::new(proxies));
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
    // As Node: a plain request is given to the proxy to send on.
    let request = proxy.await.unwrap().to_lowercase();
    assert!(
        request.starts_with("get http://peer.invalid/thread http/1.1\r\n"),
        "{request}"
    );
    assert!(
        request.contains("proxy-authorization: basic dxnlcjp3b3jk"),
        "{request}"
    );
}
