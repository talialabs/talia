//! What a check of the tunnel asks of the internet, asked for real. Upstream:
//! `probeEndpoint` and what it needs, in `cloud/ConnectReachability.ts`.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use http_body_util::Full;
use hyper::body::Bytes;
use hyper_util::client::legacy;
use hyper_util::rt::TokioExecutor;
use talia_net::{Client, Connector};
use talia_prims::{Clock, timeout};
use tokio::net::TcpStream;
use url::Url;

use crate::reach::{EDGE_PORT, Endpoint, Outside};
use crate::web::{NoAnswer, Web, read};

/// Where `cloudflared` finds Cloudflare, over QUIC and HTTP/2 alike.
const EDGE: [&str; 2] = ["region1.v2.argotunnel.com", "region2.v2.argotunnel.com"];
const EDGE_PATIENCE: Duration = Duration::from_secs(5);
const PATIENCE: Duration = Duration::from_secs(10);
/// For the rest of Cloudflare's page, once its status is known.
const PAGE_PATIENCE: Duration = Duration::from_secs(2);
/// By its number, so that the answer is not this machine's own resolver's.
const PUBLIC_DNS: &str = "https://1.1.1.1/dns-query";
const DNS_PATIENCE: Duration = Duration::from_secs(5);
const HTTPS: u16 = 443;

pub(crate) struct Internet {
    web: Web,
    clock: Arc<dyn Clock>,
    dns: String,
    /// Where a machine's name is asked.
    port: u16,
}

impl Internet {
    pub(crate) fn new(clock: Arc<dyn Clock>) -> Result<Self, NoAnswer> {
        let trusted = talia_tls::client_config().map_err(|_| NoAnswer::NoCertificates)?;
        let client = afresh(talia_net::connector(trusted));
        Ok(Self {
            web: Web::with(client, Arc::clone(&clock)),
            clock,
            dns: PUBLIC_DNS.to_owned(),
            port: HTTPS,
        })
    }

    /// What it means that `host` gave no answer.
    async fn without_answer(&self, host: &str, why: NoAnswer) -> Endpoint {
        match why {
            NoAnswer::Late => Endpoint::Late,
            NoAnswer::NoNetwork => Endpoint::NoNetwork,
            NoAnswer::NoSuchName => Endpoint::NoName(self.has_name(host).await),
            NoAnswer::NoLookup => Endpoint::NoName(None),
            NoAnswer::NoCertificates
            | NoAnswer::Request
            | NoAnswer::Exhausted(_)
            | NoAnswer::Unreachable(_)
            | NoAnswer::Stranger(_) => Endpoint::Failed,
        }
    }
}

/// Connects for each request: a connection that is kept can be dead after the
/// network changed, and leads to the same server of Cloudflare as before.
pub(crate) fn afresh(connector: Connector) -> Client<Full<Bytes>> {
    let mut builder = legacy::Client::builder(TokioExecutor::new());
    builder.pool_max_idle_per_host(0);
    talia_net::client_with(&builder, connector)
}

/// `error_code` of Cloudflare's page, as JSON or as text.
fn cloudflare_error(page: &str) -> Option<u16> {
    let page = page.to_ascii_lowercase();
    let mut rest = page.as_str();
    while let Some(at) = rest.find("error") {
        rest = &rest[at + "error".len()..];
        let code = rest.strip_prefix(['_', ' ']);
        let code = code.and_then(|rest| rest.strip_prefix("code"));
        let code = code.map(|rest| rest.strip_prefix('"').unwrap_or(rest));
        let code = code.and_then(|rest| rest.strip_prefix(':'));
        let digits = code.and_then(|rest| rest.trim_start().get(..4));
        if let Some(digits) = digits.filter(|it| it.bytes().all(|it| it.is_ascii_digit())) {
            return digits.parse().ok();
        }
    }
    None
}

#[async_trait]
impl Outside for Internet {
    async fn endpoint(&self, host: &str) -> Endpoint {
        let port = match self.port {
            HTTPS => String::new(),
            port => format!(":{port}"),
        };
        let address = format!("https://{host}{port}/.well-known/t3/environment");
        // A redirect is the answer: it is not followed.
        let answer = match self.web.begin(&address, PATIENCE).await {
            Ok(answer) => answer,
            Err(why) => return self.without_answer(host, why).await,
        };
        let status = answer.status().as_u16();
        let mut cloudflare = None;
        if status == 530 {
            let page = read(answer.into_body());
            let page = timeout(self.clock.as_ref(), PAGE_PATIENCE, page).await;
            let page = page.and_then(Result::ok);
            cloudflare = page.and_then(|page| cloudflare_error(&String::from_utf8_lossy(&page)));
        }
        Endpoint::Status { status, cloudflare }
    }

    async fn edge(&self) -> bool {
        let opens = |host| async move {
            let opened = TcpStream::connect((host, EDGE_PORT));
            let opened = timeout(self.clock.as_ref(), EDGE_PATIENCE, opened).await;
            matches!(opened, Some(Ok(_)))
        };
        let (one, other) = tokio::join!(opens(EDGE[0]), opens(EDGE[1]));
        one || other
    }

    async fn has_name(&self, host: &str) -> Option<bool> {
        let asked = [("name", host), ("type", "A")];
        let address = Url::parse_with_params(&self.dns, asked).ok()?;
        let kind = "application/dns-json";
        let answer = self.web.get_as(kind, address.as_str(), DNS_PATIENCE).await;
        let answer: serde_json::Value = answer.ok()?.json()?;
        match answer.get("Status")?.as_u64()? {
            0 => Some(true),
            3 => Some(false),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use talia_prims::ManualClock;
    use talia_prims::clock::Sleep;
    use talia_tls::Extra;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::{TcpListener, TcpSocket};
    use tokio::sync::mpsc;
    use tokio_rustls::TlsAcceptor;
    use tokio_rustls::rustls::ServerConfig;
    use tokio_rustls::rustls::crypto::ring;
    use tokio_rustls::rustls::pki_types::pem::PemObject as _;
    use tokio_rustls::rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};

    use super::*;

    /// Made up, and for 127.0.0.1 (`talia-tls/tests/fixtures`).
    const AUTHORITY: &[u8] = include_bytes!("../../talia-tls/tests/fixtures/ca.pem");
    const CERTIFICATE: &[u8] = include_bytes!("../../talia-tls/tests/fixtures/host.pem");
    const KEY: &[u8] = include_bytes!("../../talia-tls/tests/fixtures/host.key.der");
    const HERE: &str = "127.0.0.1";

    /// The test's clock, which writes down how long the sleeps are.
    struct Noting {
        clock: ManualClock,
        sleeps: Arc<Mutex<Vec<Duration>>>,
    }

    impl Clock for Noting {
        fn now_millis(&self) -> i64 {
            self.clock.now_millis()
        }
        fn monotonic(&self) -> Duration {
            self.clock.monotonic()
        }
        fn sleep(&self, duration: Duration) -> Sleep {
            self.sleeps.lock().unwrap().push(duration);
            self.clock.sleep(duration)
        }
    }

    struct Site {
        internet: Arc<Internet>,
        clock: ManualClock,
        sleeps: Arc<Mutex<Vec<Duration>>>,
        connections: Arc<AtomicUsize>,
        /// The head of each request, in small letters.
        heard: mpsc::UnboundedReceiver<String>,
    }

    impl Site {
        /// An HTTPS server on this machine that answers each request with
        /// `answer`, and then hangs up unless it `holds` the connection for
        /// more requests. The
        /// real [`Internet`] asks it, as Cloudflare and as the public DNS.
        #[allow(deprecated, reason = "ring, as the client uses")]
        async fn open(answer: &str, holds: bool) -> Self {
            let certificate = CertificateDer::from_pem_slice(CERTIFICATE).unwrap();
            let config = ServerConfig::builder_with_provider(Arc::new(ring::default_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![certificate], PrivatePkcs8KeyDer::from(KEY).into())
                .unwrap();
            let acceptor = TlsAcceptor::from(Arc::new(config));
            let listener = TcpListener::bind((HERE, 0)).await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let (hears, heard) = mpsc::unbounded_channel();
            let answer = answer.to_owned();
            let connections = Arc::new(AtomicUsize::new(0));
            let count = Arc::clone(&connections);
            tokio::spawn(async move {
                while let Ok((socket, _)) = listener.accept().await {
                    count.fetch_add(1, Ordering::Relaxed);
                    let mut socket = acceptor.accept(socket).await.unwrap();
                    let (hears, answer) = (hears.clone(), answer.clone());
                    tokio::spawn(async move {
                        let mut head = Vec::new();
                        while let Ok(byte) = socket.read_u8().await {
                            head.push(byte);
                            if !head.ends_with(b"\r\n\r\n") {
                                continue;
                            }
                            let head = String::from_utf8(std::mem::take(&mut head)).unwrap();
                            let _ = hears.send(head.to_lowercase());
                            socket.write_all(answer.as_bytes()).await.unwrap();
                            socket.flush().await.unwrap();
                            if !holds {
                                let _ = socket.shutdown().await;
                                return;
                            }
                        }
                    });
                }
            });

            let authority = CertificateDer::from_pem_slice(AUTHORITY).unwrap();
            let trusted = talia_tls::trusting(vec![authority], Extra::default());
            let client = afresh(talia_net::connector(trusted));
            let (clock, sleeps) = (ManualClock::at(0), Arc::default());
            let noting: Arc<dyn Clock> = Arc::new(Noting {
                clock: clock.clone(),
                sleeps: Arc::clone(&sleeps),
            });
            let internet = Arc::new(Internet {
                web: Web::with(client, Arc::clone(&noting)),
                clock: noting,
                dns: format!("https://{HERE}:{port}/dns-query"),
                port,
            });
            Self {
                internet,
                clock,
                sleeps,
                connections,
                heard,
            }
        }

        async fn answering(status: &str, body: &str) -> Self {
            let length = body.len();
            let answer = format!("HTTP/1.1 {status} X\r\nContent-Length: {length}\r\n\r\n{body}");
            Self::open(&answer, false).await
        }

        fn asks(&self) -> tokio::task::JoinHandle<Endpoint> {
            let internet = Arc::clone(&self.internet);
            tokio::spawn(async move { internet.endpoint(HERE).await })
        }
    }

    fn status(status: u16, cloudflare: Option<u16>) -> Endpoint {
        Endpoint::Status { status, cloudflare }
    }

    #[tokio::test]
    async fn the_answer_of_the_address_is_what_was_found() {
        let page = r#"{"status":530,"error_code":1033,"error_name":"tunnel_error"}"#;
        for (said, body, found) in [
            ("200", r#"{"environmentId":"one"}"#, status(200, None)),
            ("502", "", status(502, None)),
            ("530", page, status(530, Some(1033))),
            ("530", "error code: 1016", status(530, Some(1016))),
            ("530", "<h1>Error</h1>", status(530, None)),
        ] {
            let mut site = Site::answering(said, body).await;
            assert_eq!(site.internet.endpoint(HERE).await, found, "{said} {body}");
            let head = site.heard.recv().await.unwrap();
            assert!(
                head.starts_with("get /.well-known/t3/environment http/1.1\r\n"),
                "{head}"
            );
            // Without it Cloudflare's page is HTML, and has no number to read.
            assert!(head.contains("\r\naccept: application/json\r\n"), "{head}");
        }
    }

    #[tokio::test]
    async fn a_redirect_is_not_followed() {
        let answer = "HTTP/1.1 302 X\r\nLocation: /elsewhere\r\nContent-Length: 0\r\n\r\n";
        let mut site = Site::open(answer, false).await;
        assert_eq!(site.internet.endpoint(HERE).await, status(302, None));
        assert!(site.heard.try_recv().is_ok());
        assert!(site.heard.try_recv().is_err());
    }

    /// The status is known before the page is read.
    #[tokio::test]
    async fn a_page_that_breaks_off_does_not_hide_its_status() {
        for (said, found) in [("530", status(530, None)), ("200", status(200, None))] {
            let answer = format!("HTTP/1.1 {said} X\r\nContent-Length: 99\r\n\r\nerror");
            let site = Site::open(&answer, false).await;
            assert_eq!(site.internet.endpoint(HERE).await, found);
        }
        let page = "HTTP/1.1 530 X\r\nContent-Length: 99\r\n\r\nerror";
        let site = Site::open(page, true).await;
        let asked = site.asks();
        let begins = async {
            while site.sleeps.lock().unwrap().last() != Some(&PAGE_PATIENCE) {
                tokio::task::yield_now().await;
            }
        };
        let begins = tokio::time::timeout(Duration::from_secs(20), begins).await;
        assert!(begins.is_ok(), "the page is not waited for");
        site.clock.advance(PAGE_PATIENCE).await;
        assert_eq!(asked.await.unwrap(), status(530, None));
    }

    #[tokio::test]
    async fn an_address_that_does_not_answer_in_time_is_late() {
        let mut site = Site::open("", true).await;
        let asked = site.asks();
        site.heard.recv().await.unwrap();
        site.clock
            .advance(PATIENCE - Duration::from_millis(1))
            .await;
        assert!(!asked.is_finished());
        site.clock.advance(Duration::from_millis(1)).await;
        assert_eq!(asked.await.unwrap(), Endpoint::Late);
    }

    #[tokio::test]
    async fn an_address_that_refuses_is_not_without_a_name() {
        let mut site = Site::answering("200", "").await;
        // Nobody else gets the port, and nobody listens there.
        let taken = TcpSocket::new_v4().unwrap();
        taken.bind(format!("{HERE}:0").parse().unwrap()).unwrap();
        let port = taken.local_addr().unwrap().port();
        Arc::get_mut(&mut site.internet).unwrap().port = port;
        assert_eq!(site.internet.endpoint(HERE).await, Endpoint::Failed);
    }

    #[tokio::test]
    async fn the_public_dns_says_whether_there_is_a_name() {
        for (body, known) in [
            (r#"{"Status":0,"Answer":[]}"#, Some(true)),
            (r#"{"Status":3}"#, Some(false)),
            (r#"{"Status":2}"#, None),
            ("busy", None),
        ] {
            let mut site = Site::answering("200", body).await;
            let host = "prod-0123456789.connect.example";
            assert_eq!(site.internet.has_name(host).await, known, "{body}");
            let head = site.heard.recv().await.unwrap();
            let line = format!("get /dns-query?name={host}&type=a http/1.1\r\n");
            assert!(head.starts_with(&line), "{head}");
            assert!(
                head.contains("\r\naccept: application/dns-json\r\n"),
                "{head}"
            );
            // Only asked when this machine's resolver says that there is none.
            let found = |why| site.internet.without_answer(host, why);
            let none = found(NoAnswer::NoSuchName).await;
            assert_eq!(none, Endpoint::NoName(known), "{body}");
            assert_eq!(found(NoAnswer::NoLookup).await, Endpoint::NoName(None));
            assert_eq!(site.connections.load(Ordering::Relaxed), 2);
        }
    }

    /// The server would take the second request on the first connection.
    #[tokio::test]
    async fn each_look_makes_a_connection_of_its_own() {
        let answer = "HTTP/1.1 200 X\r\nContent-Length: 2\r\n\r\n{}";
        let site = Site::open(answer, true).await;
        for looks in 1..=2 {
            assert_eq!(site.internet.endpoint(HERE).await, status(200, None));
            assert_eq!(site.connections.load(Ordering::Relaxed), looks);
        }
    }

    #[test]
    fn cloudflares_number_is_found_on_its_pages() {
        for (page, code) in [
            (r#"{"title":"Error 1033","error_code":1033}"#, Some(1033)),
            ("error code: 1016", Some(1016)),
            ("Error Code: 1033\n", Some(1033)),
            ("error code: 10", None),
            ("<h1>Error</h1> 1033", None),
            ("", None),
        ] {
            assert_eq!(cloudflare_error(page), code, "{page}");
        }
    }
}
