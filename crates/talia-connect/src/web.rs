//! Requests to the account service and to the sign-in: one address at a time, no
//! redirects, and answers of a limited size in a limited time.

use std::io::ErrorKind;
use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt as _, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderName, HeaderValue, USER_AGENT};
use hyper::{HeaderMap, Method, Request, Response, StatusCode};
use rustix::io::Errno;
use serde::Serialize;
use serde::de::DeserializeOwned;
use talia_prims::{Clock, DateTimeUtc, timeout};

const JSON: &str = "application/json";
const LARGEST_ANSWER: usize = 1024 * 1024;

/// There was no answer. Says nothing of what was sent.
#[derive(Clone, Debug, thiserror::Error)]
pub enum NoAnswer {
    #[error("this machine has no TLS certificates")]
    NoCertificates,
    #[error("the request could not be made")]
    Request,
    #[error("it could not be reached ({0})")]
    Unreachable(String),
    /// Something else is in its place: a proxy, or a network that wants a sign-in first.
    #[error("it could not be reached ({0})")]
    Stranger(String),
    #[error("it could not be reached (its name does not exist)")]
    NoSuchName,
    #[error("it could not be reached (its name could not be looked up)")]
    NoLookup,
    #[error("it did not answer in time")]
    Late,
    #[error("this machine has no network")]
    NoNetwork,
    /// It has no file or memory left to ask with, so nothing was asked.
    #[error("this machine could not ask ({0})")]
    Exhausted(String),
}

pub(crate) enum Sent<'a> {
    Nothing,
    Json(Vec<u8>),
    Form(&'a [(&'a str, &'a str)]),
}

impl Sent<'_> {
    pub(crate) fn json(value: &impl Serialize) -> Result<Self, NoAnswer> {
        let body = talia_json::to_vec(value);
        body.map(Self::Json).map_err(|_| NoAnswer::Request)
    }
}

pub(crate) struct Answer {
    pub status: StatusCode,
    headers: HeaderMap,
    body: Bytes,
}

impl Answer {
    #[cfg(test)]
    pub(crate) fn of(status: StatusCode, headers: HeaderMap, body: Bytes) -> Self {
        Self {
            status,
            headers,
            body,
        }
    }

    pub(crate) fn header(&self, name: HeaderName) -> Option<&str> {
        self.headers.get(name)?.to_str().ok()
    }

    pub(crate) fn json<T: DeserializeOwned>(&self) -> Option<T> {
        serde_json::from_slice(&self.body).ok()
    }
}

/// What the resolver said, if `error` is from there. There is no kind for it, and
/// the words are Rust's and those of the C library.
fn unresolved(error: &std::io::Error) -> Option<NoAnswer> {
    // systemd-resolved can say "busy" of a name that does not exist.
    if error.kind() == ErrorKind::ResourceBusy {
        return Some(NoAnswer::NoSuchName);
    }
    let said = error.to_string();
    if !said.contains("failed to lookup address information") {
        return None;
    }
    let none = ["not known", "No address associated"];
    let is_none = none.iter().any(|words| said.contains(words));
    Some(if is_none {
        NoAnswer::NoSuchName
    } else {
        NoAnswer::NoLookup
    })
}

/// Whether this machine lacks what it takes to ask anybody, for a name or for a connection.
///
/// `ADDRNOTAVAIL` is not one of these, though it is also said when no port is left. Where IPv6 is
/// switched off, every IPv6 address gives it, and of a name with both kinds the connector tells
/// only the error of the kind that failed last: IPv4 may have been refused before.
fn is_exhausted(error: &std::io::Error) -> bool {
    const LACKS: [Errno; 3] = [Errno::MFILE, Errno::NFILE, Errno::NOMEM];
    Errno::from_io_error(error).is_some_and(|errno| LACKS.contains(&errno))
}

fn unreachable(error: &talia_net::RequestError) -> NoAnswer {
    if error.is_refused_by_proxy() {
        return NoAnswer::Stranger(error.to_string());
    }
    let mut cause: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(one) = cause {
        if let Some(io) = one.downcast_ref::<std::io::Error>() {
            if is_exhausted(io) {
                return NoAnswer::Exhausted(io.to_string());
            }
            if io.kind() == ErrorKind::NetworkUnreachable {
                return NoAnswer::NoNetwork;
            }
            if let Some(unresolved) = unresolved(io) {
                return unresolved;
            }
            // Its certificate, or what it speaks, is not that of who was asked: how `rustls` says it.
            if io.kind() == ErrorKind::InvalidData {
                return NoAnswer::Stranger(io.to_string());
            }
            // The TLS connector wraps the error of the handshake in one of these, whose
            // `source` leaves out what it holds.
            if let Some(held) = io.get_ref() {
                cause = Some(held);
                continue;
            }
        }
        if one
            .downcast_ref::<hyper::Error>()
            .is_some_and(hyper::Error::is_parse)
        {
            return NoAnswer::Stranger(one.to_string());
        }
        cause = one.source();
    }
    NoAnswer::Unreachable(error.to_string())
}

#[derive(Clone)]
pub(crate) struct Web {
    client: talia_net::Client<Full<Bytes>>,
    clock: Arc<dyn Clock>,
}

impl Web {
    pub(crate) fn new(clock: Arc<dyn Clock>) -> Result<Self, NoAnswer> {
        let trusted = talia_tls::client_config().map_err(|_| NoAnswer::NoCertificates)?;
        let client = talia_net::client(talia_net::connector(trusted));
        Ok(Self::with(client, clock))
    }

    pub(crate) fn with(client: talia_net::Client<Full<Bytes>>, clock: Arc<dyn Clock>) -> Self {
        Self { client, clock }
    }

    pub(crate) fn now(&self) -> DateTimeUtc {
        DateTimeUtc::now(self.clock.as_ref())
    }

    pub(crate) async fn ask(
        &self,
        method: Method,
        address: &str,
        bearer: Option<&str>,
        sent: Sent<'_>,
        patience: Duration,
    ) -> Result<Answer, NoAnswer> {
        let answer = self.send(method, address, JSON, bearer, sent);
        self.whole(answer, patience).await
    }

    /// Asks for an answer of another kind than JSON.
    pub(crate) async fn get_as(
        &self,
        kind: &'static str,
        address: &str,
        patience: Duration,
    ) -> Result<Answer, NoAnswer> {
        let answer = self.send(Method::GET, address, kind, None, Sent::Nothing);
        self.whole(answer, patience).await
    }

    /// Asks for JSON, and has the answer as soon as it begins.
    pub(crate) async fn begin(
        &self,
        address: &str,
        patience: Duration,
    ) -> Result<Response<Incoming>, NoAnswer> {
        let answer = self.send(Method::GET, address, JSON, None, Sent::Nothing);
        let answer = timeout(self.clock.as_ref(), patience, answer).await;
        answer.unwrap_or(Err(NoAnswer::Late))
    }

    async fn whole(
        &self,
        answer: impl Future<Output = Result<Response<Incoming>, NoAnswer>>,
        patience: Duration,
    ) -> Result<Answer, NoAnswer> {
        let whole = async {
            let (parts, body) = answer.await?.into_parts();
            Ok(Answer {
                status: parts.status,
                headers: parts.headers,
                body: read(body).await?,
            })
        };
        let answered = timeout(self.clock.as_ref(), patience, whole).await;
        answered.unwrap_or(Err(NoAnswer::Late))
    }

    /// The one place where a request is made. `http`'s builder keeps its first
    /// error whatever it is given afterwards, so all that a request needs comes
    /// here at once, its address too.
    async fn send(
        &self,
        method: Method,
        address: &str,
        accept: &'static str,
        bearer: Option<&str>,
        sent: Sent<'_>,
    ) -> Result<Response<Incoming>, NoAnswer> {
        let (kind, body) = match sent {
            Sent::Nothing => (None, Bytes::new()),
            Sent::Json(body) => (Some(JSON), body.into()),
            Sent::Form(fields) => {
                let mut form = url::form_urlencoded::Serializer::new(String::new());
                let form = form.extend_pairs(fields).finish();
                (Some("application/x-www-form-urlencoded"), form.into())
            }
        };
        let mut request = Request::builder()
            .method(method)
            .uri(address)
            .header(ACCEPT, accept)
            .header(USER_AGENT, "talia");
        if let Some(kind) = kind {
            request = request.header(CONTENT_TYPE, kind);
        }
        if let Some(bearer) = bearer {
            let bearer = HeaderValue::try_from(format!("Bearer {bearer}"));
            let mut bearer = bearer.map_err(|_| NoAnswer::Request)?;
            // So that no log shows it.
            bearer.set_sensitive(true);
            request = request.header(AUTHORIZATION, bearer);
        }
        let request = request.body(Full::new(body));
        let request = request.map_err(|_| NoAnswer::Request)?;
        let answer = self.client.request(request).await;
        answer.map_err(|error| unreachable(&error))
    }
}

/// The body of an answer.
pub(crate) async fn read(body: Incoming) -> Result<Bytes, NoAnswer> {
    let body = Limited::new(body, LARGEST_ANSWER).collect().await;
    let body = body.map_err(|error| NoAnswer::Unreachable(error.to_string()))?;
    Ok(body.to_bytes())
}

#[cfg(test)]
mod tests {
    use std::net::ToSocketAddrs as _;

    use hyper_util::client::legacy;
    use hyper_util::rt::TokioExecutor;
    use talia_net::Proxies;
    use talia_prims::SystemClock;
    use talia_tls::Extra;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::{TcpListener, TcpStream};
    use tokio_rustls::TlsAcceptor;
    use tokio_rustls::rustls::ServerConfig;
    use tokio_rustls::rustls::crypto::ring;
    use tokio_rustls::rustls::pki_types::pem::PemObject as _;
    use tokio_rustls::rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};

    use super::*;

    /// What a request to a name says when the resolver gives `error`.
    async fn said(error: fn() -> std::io::Error) -> NoAnswer {
        let lookup: talia_net::Lookup = Arc::new(move |_| Box::pin(async move { Err(error()) }));
        let tls = talia_tls::trusting(Vec::new(), Extra::default());
        let client = talia_net::direct_client::<Full<Bytes>>(tls, lookup);
        let request = Request::get("https://prod-0123456789.connect.example/");
        let request = request.body(Full::default()).unwrap();
        unreachable(&client.request(request).await.unwrap_err())
    }

    #[tokio::test]
    async fn a_name_that_does_not_exist_is_told_from_one_that_cannot_be_looked_up() {
        // The C library's own answer. The name is too long for it to ask anybody.
        let none = said(|| {
            let long = "a".repeat(64) + ".example";
            (long.as_str(), 443).to_socket_addrs().unwrap_err()
        });
        assert!(matches!(none.await, NoAnswer::NoSuchName));
        let busy = said(|| ErrorKind::ResourceBusy.into());
        assert!(matches!(busy.await, NoAnswer::NoSuchName));
        let words = "failed to lookup address information: Temporary failure in name resolution";
        let away = std::io::Error::other(words);
        assert!(matches!(unresolved(&away), Some(NoAnswer::NoLookup)));
        let refused = said(|| ErrorKind::ConnectionRefused.into());
        assert!(matches!(refused.await, NoAnswer::Unreachable(_)));
    }

    /// It must not look as if the service were gone: devices are let in without it then.
    #[tokio::test]
    async fn what_this_machine_lacks_is_no_silence_of_the_service() {
        fn of(errno: Errno) -> std::io::Error {
            std::io::Error::from_raw_os_error(errno.raw_os_error())
        }
        for error in [
            || of(Errno::MFILE),
            || of(Errno::NFILE),
            || of(Errno::NOMEM),
        ] {
            let why = said(error).await;
            assert!(matches!(why, NoAnswer::Exhausted(_)), "{why:?}");
        }
        let away = said(|| of(Errno::NETUNREACH)).await;
        assert!(matches!(away, NoAnswer::NoNetwork), "{away:?}");
        for error in [
            || of(Errno::CONNREFUSED),
            || of(Errno::CONNRESET),
            // The last word on a machine without IPv6, whatever IPv4 said.
            || of(Errno::ADDRNOTAVAIL),
        ] {
            let why = said(error).await;
            assert!(matches!(why, NoAnswer::Unreachable(_)), "{why:?}");
        }
    }

    /// What `server` does with the one connection it gets.
    async fn listening<F>(server: impl FnOnce(TcpStream) -> F + Send + 'static) -> u16
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            server(stream).await;
        });
        port
    }

    /// Trusts nobody.
    fn tls() -> tokio_rustls::rustls::ClientConfig {
        talia_tls::trusting(Vec::new(), Extra::default())
    }

    async fn asked(proxies: Proxies, address: &str) -> NoAnswer {
        let proxies = Arc::new(proxies);
        let builder = legacy::Client::builder(TokioExecutor::new());
        let client = proxies.client(&builder, proxies.connector(tls(), None));
        let web = Web::with(client, Arc::new(SystemClock::new()));
        let patience = Duration::from_secs(30);
        web.begin(address, patience).await.unwrap_err()
    }

    #[tokio::test]
    #[allow(deprecated, reason = "ring, as the client uses")]
    async fn another_certificate_is_a_stranger_and_not_silence() {
        // Made up (`talia-tls/tests/fixtures`).
        const CERTIFICATE: &[u8] = include_bytes!("../../talia-tls/tests/fixtures/host.pem");
        const KEY: &[u8] = include_bytes!("../../talia-tls/tests/fixtures/host.key.der");
        let port = listening(|stream| async move {
            let certificate = CertificateDer::from_pem_slice(CERTIFICATE).unwrap();
            let provider = Arc::new(ring::default_provider());
            let config = ServerConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![certificate], PrivatePkcs8KeyDer::from(KEY).into())
                .unwrap();
            let acceptor = TlsAcceptor::from(Arc::new(config));
            assert!(acceptor.accept(stream).await.is_err(), "nobody trusts it");
        });
        let said = asked(
            Proxies::default(),
            &format!("https://127.0.0.1:{}/", port.await),
        )
        .await;
        assert!(
            matches!(&said, NoAnswer::Stranger(why) if why.contains("certificate")),
            "{said:?}"
        );

        // One that hangs up in the middle of the handshake says nothing.
        let port = listening(|mut stream| async move {
            stream.read_u8().await.unwrap();
        });
        let said = asked(
            Proxies::default(),
            &format!("https://127.0.0.1:{}/", port.await),
        )
        .await;
        assert!(matches!(said, NoAnswer::Unreachable(_)), "{said:?}");
    }

    #[tokio::test]
    async fn a_proxy_that_refuses_is_a_stranger_and_not_silence() {
        let through = |port: u16| {
            let variables = move |name: &str| match name {
                "NODE_USE_ENV_PROXY" => Some("1".to_owned()),
                "HTTPS_PROXY" => Some(format!("http://127.0.0.1:{port}")),
                _ => None,
            };
            Proxies::from_variables(variables, Arc::new(SystemClock::new()))
        };
        for status in ["403 Forbidden", "407 Proxy Authentication Required"] {
            let port = listening(move |mut stream| async move {
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    head.push(stream.read_u8().await.unwrap());
                }
                assert!(head.starts_with(b"CONNECT service.test:443 "));
                let answer = format!("HTTP/1.1 {status}\r\ncontent-length: 0\r\n\r\n");
                stream.write_all(answer.as_bytes()).await.unwrap();
            });
            let said = asked(through(port.await), "https://service.test/").await;
            assert!(matches!(said, NoAnswer::Stranger(_)), "{status}: {said:?}");
        }

        // No proxy at all is silence.
        let port = listening(|stream| async move { drop(stream) });
        let said = asked(through(port.await), "https://service.test/").await;
        assert!(matches!(said, NoAnswer::Unreachable(_)), "{said:?}");
    }
}
