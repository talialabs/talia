//! HTTP to another environment. It never follows a redirect: only the address
//! that was checked may see a pairing code or a token.

use std::error::Error as StdError;
use std::io;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use http_body_util::{BodyExt as _, Full};
use hyper::body::{Bytes, Incoming};
use hyper::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue, USER_AGENT};
use hyper::{Method, Request, Response, Uri};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use rustls::{CertificateError, Error as TlsError};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use talia_prims::{Clock, timeout};

use crate::proxy::{self, Matcher, Route};

/// More than any answer but a thread needs.
const MAX_BODY: usize = 64 * 1024 * 1024;

type Pool = Client<HttpsConnector<Route>, Full<Bytes>>;

/// Why no answer came. The codes are Node's, which upstream shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Unanswered {
    Certificate(&'static str),
    Connection(Option<&'static str>),
}

pub(crate) struct Reply {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Reply {
    pub(crate) fn json<T: DeserializeOwned>(&self) -> Option<T> {
        talia_json::from_slice(&self.body).ok()
    }
}

pub(crate) enum Body {
    None,
    Json(Value),
    Form(Vec<(&'static str, String)>),
    /// A file, with what it says it is.
    Bytes(HeaderValue, Vec<u8>),
}

/// The header a link's token goes in, kept out of any `Debug`.
pub(crate) fn bearer(token: &str) -> Option<HeaderMap> {
    let mut value = HeaderValue::from_str(&format!("Bearer {token}")).ok()?;
    value.set_sensitive(true);
    Some(HeaderMap::from_iter([(AUTHORIZATION, value)]))
}

/// Reading the system's certificates takes a moment, so the pool is made at
/// the first request.
#[derive(Clone, Default)]
pub(crate) struct Transport {
    pool: Arc<OnceLock<Option<Pool>>>,
    proxy: Option<Arc<Matcher>>,
}

#[allow(
    deprecated,
    reason = "ring: aws-lc-rs is a C library that takes minutes to build"
)]
fn connect(proxy: Option<Arc<Matcher>>) -> Option<Pool> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let connector = HttpsConnectorBuilder::new()
        .with_provider_and_native_roots(provider)
        .inspect_err(|error| tracing::error!(%error, "could not read the system's certificates"))
        .ok()?
        // `address::origin` decides which plain addresses may be used.
        .https_or_http()
        .enable_http1()
        .wrap_connector(Route::new(proxy));
    Some(Client::builder(TokioExecutor::new()).build(connector))
}

impl Transport {
    /// With the proxy of the environment, when Node would use it (`proxy.rs`).
    pub(crate) fn new(variable: impl Fn(&str) -> Option<String>) -> Self {
        Self {
            pool: Arc::default(),
            proxy: proxy::of_environment(variable).map(Arc::new),
        }
    }

    /// Sends a request; the body of the answer is still to be read.
    pub(crate) async fn open(
        &self,
        method: Method,
        url: &str,
        mut headers: HeaderMap,
        body: Body,
    ) -> Result<Response<Incoming>, Unanswered> {
        let unsent = |_| Unanswered::Connection(None);
        let (content_type, bytes) = match body {
            Body::None => (None, Vec::new()),
            Body::Json(value) => (
                Some(HeaderValue::from_static("application/json")),
                talia_json::stringify(&value).into_bytes(),
            ),
            Body::Form(fields) => {
                let mut form = url::form_urlencoded::Serializer::new(String::new());
                form.extend_pairs(fields);
                let form = form.finish().into_bytes();
                let kind = HeaderValue::from_static("application/x-www-form-urlencoded");
                (Some(kind), form)
            }
            Body::Bytes(content_type, bytes) => (Some(content_type), bytes),
        };
        if let Some(content_type) = content_type {
            headers.insert(CONTENT_TYPE, content_type);
        }
        headers.insert(USER_AGENT, HeaderValue::from_static("talia"));
        headers
            .entry(ACCEPT)
            .or_insert(HeaderValue::from_static("application/json"));
        let mut request = Request::new(Full::new(Bytes::from(bytes)));
        *request.method_mut() = method;
        *request.uri_mut() = url
            .parse::<Uri>()
            .map_err(|_| Unanswered::Connection(None))?;
        *request.headers_mut() = headers;
        let pool = self
            .pool
            .get_or_init(|| connect(self.proxy.clone()))
            .as_ref()
            .ok_or(());
        let response = pool.map_err(unsent)?.request(request).await;
        response.map_err(|error| reason(&error))
    }

    pub(crate) async fn send(
        &self,
        method: Method,
        url: &str,
        headers: HeaderMap,
        body: Body,
    ) -> Result<Reply, Unanswered> {
        let response = self.open(method, url, headers, body).await?;
        read(response).await
    }

    pub(crate) async fn post(&self, url: &str, body: Body) -> Result<Reply, Unanswered> {
        self.send(Method::POST, url, HeaderMap::new(), body).await
    }
}

/// Reads an answer to its end, however long that takes.
pub(crate) async fn read(response: Response<Incoming>) -> Result<Reply, Unanswered> {
    collect(response, None).await
}

/// Reads an answer that may take long, but never says nothing for `silence`.
pub(crate) async fn read_unless_silent(
    response: Response<Incoming>,
    clock: &dyn Clock,
    silence: Duration,
) -> Result<Reply, Unanswered> {
    collect(response, Some((clock, silence))).await
}

async fn collect(
    response: Response<Incoming>,
    silence: Option<(&dyn Clock, Duration)>,
) -> Result<Reply, Unanswered> {
    let (parts, mut incoming) = response.into_parts();
    let mut body = Vec::new();
    loop {
        let next = incoming.frame();
        let next = match silence {
            None => next.await,
            Some((clock, limit)) => timeout(clock, limit, next)
                .await
                .ok_or(Unanswered::Connection(None))?,
        };
        let Some(frame) = next else { break };
        let frame = frame.map_err(|error| reason(&error))?;
        if let Ok(chunk) = frame.into_data() {
            if body.len() + chunk.len() > MAX_BODY {
                return Err(Unanswered::Connection(None));
            }
            body.extend_from_slice(&chunk);
        }
    }
    Ok(Reply {
        status: parts.status.as_u16(),
        headers: parts.headers,
        body,
    })
}

/// What a value looks like on the wire. It cannot fail for the plain structs
/// this crate sends.
pub(crate) fn encoded(value: &impl Serialize) -> Value {
    serde_json::to_value(value).unwrap_or_default()
}

fn reason(error: &(dyn StdError + 'static)) -> Unanswered {
    let mut current = Some(error);
    let mut code = None;
    while let Some(error) = current {
        if let Some(tls) = error.downcast_ref::<TlsError>()
            && let Some(certificate) = certificate(tls)
        {
            return Unanswered::Certificate(certificate);
        }
        if let Some(io) = error.downcast_ref::<io::Error>() {
            code = code.or_else(|| system_code(io));
            // `source` of an io error skips the error it wraps.
            if let Some(inner) = io.get_ref() {
                current = Some(inner);
                continue;
            }
        }
        current = error.source();
    }
    Unanswered::Connection(code)
}

/// OpenSSL's names, as Node gives them.
fn certificate(error: &TlsError) -> Option<&'static str> {
    let TlsError::InvalidCertificate(error) = error else {
        return None;
    };
    Some(match error {
        CertificateError::Expired | CertificateError::ExpiredContext { .. } => "CERT_HAS_EXPIRED",
        CertificateError::NotValidYet | CertificateError::NotValidYetContext { .. } => {
            "CERT_NOT_YET_VALID"
        }
        CertificateError::Revoked => "CERT_REVOKED",
        CertificateError::UnknownIssuer => "UNABLE_TO_VERIFY_LEAF_SIGNATURE",
        CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. } => {
            "ERR_TLS_CERT_ALTNAME_INVALID"
        }
        CertificateError::InvalidPurpose | CertificateError::InvalidPurposeContext { .. } => {
            "INVALID_PURPOSE"
        }
        _ => "CERT_REJECTED",
    })
}

fn system_code(error: &io::Error) -> Option<&'static str> {
    use io::ErrorKind as Kind;
    match error.kind() {
        Kind::ConnectionRefused => return Some("ECONNREFUSED"),
        Kind::ConnectionReset => return Some("ECONNRESET"),
        Kind::HostUnreachable => return Some("EHOSTUNREACH"),
        Kind::NetworkUnreachable => return Some("ENETUNREACH"),
        Kind::TimedOut => return Some("ETIMEDOUT"),
        Kind::BrokenPipe => return Some("EPIPE"),
        Kind::PermissionDenied => return Some("EACCES"),
        _ => {}
    }
    // The resolver's errors have no kind of their own.
    let text = error.to_string();
    if text.contains("Temporary failure in name resolution") {
        Some("EAI_AGAIN")
    } else if text.contains("failed to lookup address") {
        Some("ENOTFOUND")
    } else {
        None
    }
}
