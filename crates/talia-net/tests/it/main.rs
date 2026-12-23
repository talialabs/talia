//! Requests through made-up proxies on the loopback. The names asked for do not
//! exist: only the proxy knows them.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt as _, Full};
use hyper::body::Bytes;
use hyper_util::client::legacy;
use hyper_util::rt::TokioExecutor;
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::{ClientConfig, RootCertStore, ServerConfig};
use talia_net::Proxies;
use talia_prims::{Clock, ManualClock, SystemClock};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio_rustls::{TlsAcceptor, TlsConnector};

const AUTHORITY: &[u8] = include_bytes!("../fixtures/ca.pem");
const CERTIFICATE: &[u8] = include_bytes!("../fixtures/leaf.pem");
const KEY: &[u8] = include_bytes!("../fixtures/leaf-key.der");
/// `someone:hidden`
const LOGIN: &str = "c29tZW9uZTpoaWRkZW4=";

#[allow(
    deprecated,
    reason = "ring: aws-lc-rs is a C library that takes minutes to build"
)]
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// A client's configuration that trusts the made-up authority, or nothing.
fn trusting(authority: bool) -> ClientConfig {
    let mut roots = RootCertStore::empty();
    if authority {
        let authority = CertificateDer::from_pem_slice(AUTHORITY).unwrap();
        roots.add(authority).unwrap();
    }
    ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth()
}

fn acceptor() -> TlsAcceptor {
    let certificate = CertificateDer::from_pem_slice(CERTIFICATE).unwrap();
    let key = PrivateKeyDer::Pkcs8(KEY.to_vec().into());
    let config = ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certificate], key)
        .unwrap();
    TlsAcceptor::from(Arc::new(config))
}

fn proxies(address: &str) -> Arc<Proxies> {
    proxies_at(address, Arc::new(SystemClock::new()))
}

fn proxies_at(address: &str, clock: Arc<dyn Clock>) -> Arc<Proxies> {
    let variables = |name: &str| match name {
        "NODE_USE_ENV_PROXY" => Some("1".to_owned()),
        "HTTP_PROXY" => Some(address.to_owned()),
        _ => None,
    };
    Arc::new(Proxies::from_variables(variables, clock))
}

async fn listen() -> (TcpListener, u16) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    (listener, port)
}

/// The head of a request, in lower case.
async fn head(stream: &mut (impl AsyncRead + Unpin)) -> String {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(stream.read_u8().await.unwrap());
    }
    String::from_utf8(head).unwrap().to_lowercase()
}

/// Answers one request, and says what it was asked.
async fn answer(stream: &mut (impl AsyncRead + AsyncWrite + Unpin)) -> String {
    let asked = head(stream).await;
    let answer = b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nhi";
    stream.write_all(answer).await.unwrap();
    stream.flush().await.unwrap();
    asked
}

/// Takes a `CONNECT`, then plays the server behind the tunnel over TLS.
async fn tunnelled(mut stream: impl AsyncRead + AsyncWrite + Unpin) -> (String, Option<String>) {
    let asked = head(&mut stream).await;
    stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
    stream.flush().await.unwrap();
    let behind = match acceptor().accept(stream).await {
        Ok(mut server) => Some(answer(&mut server).await),
        // The client would not have the certificate.
        Err(_) => None,
    };
    (asked, behind)
}

async fn get(proxies: &Arc<Proxies>, tls: ClientConfig, url: &str) -> Result<String, String> {
    get_within(proxies, tls, None, url).await
}

async fn get_within(
    proxies: &Arc<Proxies>,
    tls: ClientConfig,
    limit: Option<Duration>,
    url: &str,
) -> Result<String, String> {
    let connector = proxies.connector(tls, limit);
    let builder = legacy::Client::builder(TokioExecutor::new());
    let client = proxies.client::<Full<Bytes>, _>(&builder, connector);
    let request = hyper::Request::get(url).body(Full::default()).unwrap();
    let response = client.request(request).await;
    // As a log would have it.
    let response = response.map_err(|error| format!("{error}: {error:?}"))?;
    let body = response.into_body().collect().await.unwrap().to_bytes();
    Ok(String::from_utf8(body.to_vec()).unwrap())
}

fn plain_proxy(listener: TcpListener) -> JoinHandle<String> {
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        answer(&mut stream).await
    })
}

#[tokio::test]
async fn a_plain_request_is_given_to_the_proxy_with_its_login() {
    let (listener, port) = listen().await;
    let proxy = plain_proxy(listener);
    let proxies = proxies(&format!("http://someone:hidden@127.0.0.1:{port}"));
    let body = get(&proxies, trusting(false), "http://peer.test/thread").await;
    assert_eq!(body.as_deref(), Ok("hi"));
    let asked = proxy.await.unwrap();
    assert!(
        asked.starts_with("get http://peer.test/thread http/1.1\r\n"),
        "{asked}"
    );
    let login = format!("proxy-authorization: basic {}\r\n", LOGIN.to_lowercase());
    assert!(asked.contains(&login), "{asked}");
}

#[tokio::test]
async fn an_https_request_goes_through_a_tunnel() {
    let (listener, port) = listen().await;
    let proxy = tokio::spawn(async move { tunnelled(listener.accept().await.unwrap().0).await });
    let proxies = proxies(&format!("http://someone:hidden@127.0.0.1:{port}"));
    let body = get(&proxies, trusting(true), "https://peer.test/thread").await;
    assert_eq!(body.as_deref(), Ok("hi"));
    let (asked, behind) = proxy.await.unwrap();
    assert!(
        asked.starts_with("connect peer.test:443 http/1.1\r\n"),
        "{asked}"
    );
    assert!(asked.contains(&LOGIN.to_lowercase()), "{asked}");
    // The login is the proxy's alone.
    let behind = behind.unwrap();
    assert!(behind.starts_with("get /thread http/1.1\r\n"), "{behind}");
    assert!(!behind.contains("proxy-authorization"), "{behind}");
}

#[tokio::test]
async fn a_certificate_that_is_not_trusted_is_refused_behind_a_proxy() {
    let (listener, port) = listen().await;
    let proxy = tokio::spawn(async move { tunnelled(listener.accept().await.unwrap().0).await });
    let proxies = proxies(&format!("http://someone:hidden@127.0.0.1:{port}"));
    let error = get(&proxies, trusting(false), "https://peer.test/")
        .await
        .unwrap_err();
    assert!(error.contains("UnknownIssuer"), "{error}");
    assert!(
        !error.contains("hidden") && !error.contains(LOGIN),
        "{error}"
    );
    assert_eq!(proxy.await.unwrap().1, None);
}

#[tokio::test]
async fn a_proxy_over_tls_is_spoken_to_over_tls_and_checked() {
    let (listener, port) = listen().await;
    let proxy = tokio::spawn(async move {
        let secured = async || {
            let (stream, _) = listener.accept().await.unwrap();
            acceptor().accept(stream).await
        };
        let plain = answer(&mut secured().await.unwrap()).await;
        let tunnel = tunnelled(secured().await.unwrap()).await;
        let refused = secured().await.is_err();
        (plain, tunnel, refused)
    });
    let proxies = proxies(&format!("https://localhost:{port}"));
    let body = get(&proxies, trusting(true), "http://peer.test/").await;
    assert_eq!(body.as_deref(), Ok("hi"));
    let body = get(&proxies, trusting(true), "https://peer.test/").await;
    assert_eq!(body.as_deref(), Ok("hi"));
    assert!(
        get(&proxies, trusting(false), "http://peer.test/")
            .await
            .is_err()
    );
    let (plain, (asked, behind), refused) = proxy.await.unwrap();
    assert!(
        plain.starts_with("get http://peer.test/ http/1.1\r\n"),
        "{plain}"
    );
    assert!(asked.starts_with("connect peer.test:443 "), "{asked}");
    assert!(behind.is_some());
    assert!(
        refused,
        "nothing may be sent to a proxy that is not trusted"
    );
}

/// A SOCKS5 proxy that wants a login: who logged in, and where it was asked to
/// go.
async fn socks(stream: &mut TcpStream) -> (String, String) {
    let mut start = [0; 2];
    stream.read_exact(&mut start).await.unwrap();
    let mut methods = vec![0; usize::from(start[1])];
    stream.read_exact(&mut methods).await.unwrap();
    stream.write_all(&[5, 2]).await.unwrap();
    let text = async |stream: &mut TcpStream| {
        let mut text = vec![0; usize::from(stream.read_u8().await.unwrap())];
        stream.read_exact(&mut text).await.unwrap();
        String::from_utf8(text).unwrap()
    };
    assert_eq!(stream.read_u8().await.unwrap(), 1);
    let user = text(stream).await;
    let login = format!("{user}:{}", text(stream).await);
    stream.write_all(&[1, 0]).await.unwrap();
    let mut request = [0; 4];
    stream.read_exact(&mut request).await.unwrap();
    assert_eq!(request, [5, 1, 0, 3], "a name, for the proxy to look up");
    let name = text(stream).await;
    let to = format!("{name}:{}", stream.read_u16().await.unwrap());
    stream
        .write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])
        .await
        .unwrap();
    (login, to)
}

#[tokio::test]
async fn a_socks_proxy_is_given_the_name_and_the_login() {
    let (listener, port) = listen().await;
    let proxy = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let asked = socks(&mut stream).await;
        let behind = answer(&mut stream).await;
        (asked, behind)
    });
    let proxies = proxies(&format!("socks5://someone:hidden@127.0.0.1:{port}"));
    let body = get(&proxies, trusting(false), "http://peer.test/thread").await;
    assert_eq!(body.as_deref(), Ok("hi"));
    let ((login, to), behind) = proxy.await.unwrap();
    assert_eq!(
        (login.as_str(), to.as_str()),
        ("someone:hidden", "peer.test:80")
    );
    // A tunnel: the request is for the server.
    assert!(behind.starts_with("get /thread http/1.1\r\n"), "{behind}");
}

#[tokio::test]
async fn a_socket_is_dialled_through_a_tunnel() {
    let (listener, port) = listen().await;
    let proxy = tokio::spawn(async move { tunnelled(listener.accept().await.unwrap().0).await });
    let proxies = proxies(&format!("http://127.0.0.1:{port}"));
    let destination = "http://peer.test/socket".parse().unwrap();
    let tunnel = proxies.dial(trusting(false), destination).await.unwrap();
    let name = ServerName::try_from("peer.test").unwrap();
    let connector = TlsConnector::from(Arc::new(trusting(true)));
    let mut secured = connector.connect(name, tunnel).await.unwrap();
    secured.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
    secured.flush().await.unwrap();
    let (asked, behind) = proxy.await.unwrap();
    assert!(asked.starts_with("connect peer.test:80 "), "{asked}");
    assert!(behind.is_some());
}

#[tokio::test]
async fn a_proxy_that_cannot_be_used_is_not_gone_around() {
    let proxies = proxies("ftp://someone:hidden@127.0.0.1:1");
    let error = get(&proxies, trusting(true), "http://peer.test/")
        .await
        .unwrap_err();
    assert!(error.contains("the proxy setting"), "{error}");
    assert!(!error.contains("hidden"), "{error}");
}

#[tokio::test]
async fn this_machine_is_reached_directly() {
    let (listener, port) = listen().await;
    let server = plain_proxy(listener);
    // The proxy is nobody.
    let proxies = proxies("http://127.0.0.1:1");
    let url = format!("http://127.0.0.1:{port}/here");
    let body = get(&proxies, trusting(false), &url).await;
    assert_eq!(body.as_deref(), Ok("hi"));
    assert!(server.await.unwrap().starts_with("get /here "));
}

#[tokio::test]
async fn a_proxy_that_says_nothing_is_given_up() {
    let seconds = Duration::from_secs;
    let cases = [
        // The `CONNECT` is never answered.
        ("http", "https://peer.test/", None, 300),
        // Nor the SOCKS greeting.
        ("socks5", "http://peer.test/", None, 10),
        // Nor the handshake of a proxy over TLS.
        ("https", "https://peer.test/", None, 10),
        // The caller's limit, where it has one.
        ("http", "https://peer.test/", Some(seconds(2)), 2),
    ];
    for (scheme, url, limit, after) in cases {
        let (listener, port) = listen().await;
        let clock = ManualClock::default();
        let address = format!("{scheme}://localhost:{port}");
        let proxies = proxies_at(&address, Arc::new(clock.clone()));
        let asking =
            tokio::spawn(async move { get_within(&proxies, trusting(true), limit, url).await });
        let held = listener.accept().await.unwrap();
        clock.advance(seconds(after - 1)).await;
        assert!(!asking.is_finished(), "{scheme}: given up too soon");
        clock.advance(seconds(1)).await;
        let error = asking.await.unwrap().unwrap_err();
        assert!(error.contains("took too long"), "{scheme}: {error}");
        drop(held);
    }
}

#[tokio::test]
async fn a_proxy_that_refuses_the_login_is_not_taken_for_the_server() {
    let (listener, port) = listen().await;
    let proxy = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        head(&mut stream).await;
        let answer = b"HTTP/1.1 407 Proxy Authentication Required\r\n\
            proxy-authenticate: Basic realm=\"office\"\r\ncontent-length: 0\r\n\r\n";
        stream.write_all(answer).await.unwrap();
    });
    let proxies = proxies(&format!("http://someone:hidden@127.0.0.1:{port}"));
    let error = get(&proxies, trusting(false), "http://peer.test/")
        .await
        .unwrap_err();
    assert!(
        error.starts_with("Proxy Authentication Required (407)"),
        "{error}"
    );
    assert!(
        !error.contains("hidden") && !error.contains(LOGIN),
        "{error}"
    );
    proxy.await.unwrap();
}

#[tokio::test]
async fn a_socks_proxy_that_is_down_leaves_the_cause_in_the_error() {
    // Nobody listens on port 1.
    let proxies = proxies("socks5://someone:hidden@127.0.0.1:1");
    let error = get(&proxies, trusting(false), "http://peer.test/")
        .await
        .unwrap_err();
    assert!(error.contains("ConnectionRefused"), "{error}");
    assert!(!error.contains("hidden"), "{error}");
}
