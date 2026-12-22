//! The HTTP under the client: hyper with rustls (ring) and the system's
//! certificates, following redirects as `fetch` does.

use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::header::{
    AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, HOST, HeaderMap, HeaderValue, LOCATION,
};
use hyper::{Method, Request, Response, StatusCode, Uri};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::{TokioExecutor, TokioIo};
use url::Position;

const MAX_REDIRECTS: usize = 10;
/// `undici`'s `connectTimeout`.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// An answer, its body cut at the caller's cap.
pub struct Answer {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
    pub truncated: bool,
}

type Pool = Client<HttpsConnector<HttpConnector>, Full<Bytes>>;

/// Made at the first request: reading the system's certificates takes a
/// moment, and a server without pull requests never needs them.
#[derive(Default)]
pub struct Transport(OnceLock<Result<Pool, String>>);

#[allow(
    deprecated,
    reason = "ring: aws-lc-rs is a C library that takes minutes to build"
)]
fn connect() -> Result<Pool, String> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut http = HttpConnector::new();
    // `https` is the wrapper's to take.
    http.enforce_http(false);
    http.set_connect_timeout(Some(CONNECT_TIMEOUT));
    let connector = HttpsConnectorBuilder::new()
        .with_provider_and_native_roots(provider)
        .map_err(|error| error.to_string())?
        // Tests point the client at a plain local server.
        .https_or_http()
        .enable_http1()
        .wrap_connector(http);
    Ok(Client::builder(TokioExecutor::new()).build(connector))
}

impl Transport {
    /// One `GET`, redirects not followed, the body as it arrives. The caller
    /// says what the headers carry to this address.
    ///
    /// # Errors
    ///
    /// No answer: what failed, without the address.
    pub(crate) async fn open(
        &self,
        url: &url::Url,
        headers: HeaderMap,
    ) -> Result<Response<Incoming>, String> {
        let mut request = Request::new(Full::new(Bytes::new()));
        *request.uri_mut() = url.as_str().parse::<Uri>().map_err(|e| e.to_string())?;
        *request.headers_mut() = headers;
        let pool = self.0.get_or_init(connect).as_ref().map_err(Clone::clone)?;
        pool.request(request).await.map_err(chain)
    }

    /// The error names what failed and never the address, which can name
    /// branches and commits.
    /// Sends one request and follows redirects, without the `Authorization`
    /// header to another origin.
    ///
    /// # Errors
    ///
    /// No answer: what failed, without the address.
    pub async fn send(
        &self,
        method: Method,
        url: &str,
        headers: HeaderMap,
        body: Option<Vec<u8>>,
        max_bytes: usize,
        socket: Option<&Path>,
    ) -> Result<Answer, String> {
        self.send_following(MAX_REDIRECTS, method, url, headers, body, max_bytes, socket)
            .await
    }

    /// As `send`, following at most `follow` redirects; a caller that must
    /// choose which to follow asks for none.
    #[allow(clippy::too_many_arguments, reason = "`send`'s own, and how far")]
    pub(crate) async fn send_following(
        &self,
        follow: usize,
        method: Method,
        url: &str,
        headers: HeaderMap,
        body: Option<Vec<u8>>,
        max_bytes: usize,
        socket: Option<&Path>,
    ) -> Result<Answer, String> {
        let mut url = url::Url::parse(url).map_err(|error| error.to_string())?;
        let (mut method, mut headers) = (method, headers);
        let mut body = body.map(Bytes::from);
        let mut redirects = 0;
        loop {
            let mut request = Request::new(Full::new(body.clone().unwrap_or_default()));
            *request.method_mut() = method.clone();
            *request.uri_mut() = url.as_str().parse::<Uri>().map_err(|e| e.to_string())?;
            *request.headers_mut() = headers.clone();
            let response = match socket {
                Some(socket) => over_socket(socket, &url, request).await?,
                None => {
                    let pool = self.0.get_or_init(connect).as_ref().map_err(Clone::clone)?;
                    pool.request(request).await.map_err(chain)?
                }
            };
            let status = response.status();
            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|value| value.to_str().ok())
                .filter(|_| {
                    matches!(
                        status,
                        StatusCode::MOVED_PERMANENTLY
                            | StatusCode::FOUND
                            | StatusCode::SEE_OTHER
                            | StatusCode::TEMPORARY_REDIRECT
                            | StatusCode::PERMANENT_REDIRECT
                    )
                });
            if let Some(location) = location
                && redirects < follow
            {
                let next = url.join(location).map_err(|error| error.to_string())?;
                if next.origin() != url.origin() {
                    headers.remove(AUTHORIZATION);
                }
                let to_get = (status == StatusCode::SEE_OTHER && method != Method::HEAD)
                    || (method == Method::POST
                        && matches!(status, StatusCode::MOVED_PERMANENTLY | StatusCode::FOUND));
                if to_get {
                    method = Method::GET;
                    body = None;
                    headers.remove(CONTENT_TYPE);
                    headers.remove(CONTENT_LENGTH);
                }
                url = next;
                redirects += 1;
                continue;
            }
            let answer_headers = response.headers().clone();
            let mut incoming = response.into_body();
            let mut bytes = Vec::new();
            let mut truncated = false;
            while let Some(frame) = incoming.frame().await {
                let Ok(chunk) = frame.map_err(chain)?.into_data() else {
                    continue;
                };
                let room = max_bytes - bytes.len();
                if chunk.len() > room {
                    bytes.extend_from_slice(&chunk[..room]);
                    truncated = true;
                    break;
                }
                bytes.extend_from_slice(&chunk);
            }
            return Ok(Answer {
                status: status.as_u16(),
                headers: answer_headers,
                body: bytes,
                truncated,
            });
        }
    }
}

/// As `gh` sends what goes over its socket: plain HTTP for the address's own
/// host, on a connection of its own.
async fn over_socket(
    socket: &Path,
    url: &url::Url,
    mut request: Request<Full<Bytes>>,
) -> Result<Response<Incoming>, String> {
    let stream = tokio::net::UnixStream::connect(socket)
        .await
        .map_err(chain)?;
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(chain)?;
    tokio::spawn(connection);
    let host = &url[Position::BeforeHost..Position::AfterPort];
    let host = HeaderValue::from_str(host).map_err(chain)?;
    request.headers_mut().insert(HOST, host);
    let target = &url[Position::BeforePath..Position::AfterQuery];
    *request.uri_mut() = target.parse::<Uri>().map_err(chain)?;
    sender.send_request(request).await.map_err(chain)
}

/// An error with what caused it.
fn chain(error: impl std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text = format!("{text}: {cause}");
        source = cause.source();
    }
    text
}
