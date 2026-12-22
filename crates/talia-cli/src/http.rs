//! One request to the server over HTTP/1.1, to the origin it wrote down.

use std::time::Duration;

use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use http_body_util::{BodyExt as _, Full};
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use talia_prims::Clock;
use tokio::net::TcpStream;
use url::Url;

const CONNECT: Duration = Duration::from_secs(10);
/// How long upstream's `fetch` waits for an answer.
const REPLY: Duration = Duration::from_secs(300);

pub(crate) struct Answer {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
    /// Why, when the request was answered in this process and refused.
    pub reason: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum HttpError {
    /// Nothing was sent: no change can have been made.
    #[error("{0}")]
    NotConnected(String),
    /// The server may have done what was asked.
    #[error("{0}")]
    NoReply(String),
}

async fn connect(clock: &dyn Clock, url: &Url) -> std::io::Result<TcpStream> {
    let address = url.socket_addrs(|| Some(80))?;
    let connected = TcpStream::connect(address.as_slice());
    talia_prims::timeout(clock, CONNECT, connected)
        .await
        .unwrap_or_else(|| Err(std::io::ErrorKind::TimedOut.into()))
}

/// Whether something listens at `origin`. Nothing is sent.
pub(crate) async fn reachable(clock: &dyn Clock, origin: &str) -> bool {
    match Url::parse(origin) {
        Ok(url) => connect(clock, &url).await.is_ok(),
        Err(_) => false,
    }
}

pub(crate) async fn request(
    clock: &dyn Clock,
    origin: &str,
    method: Method,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<Vec<u8>>,
) -> Result<Answer, HttpError> {
    let unreachable = |error: &dyn std::fmt::Display| HttpError::NotConnected(error.to_string());
    let url = Url::parse(origin).map_err(|error| unreachable(&error))?;
    let stream = connect(clock, &url)
        .await
        .map_err(|error| unreachable(&error))?;
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|error| unreachable(&error))?;
    let connection = tokio::spawn(connection);
    let authority = url.authority();
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, authority);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let request = request
        .body(Full::new(Bytes::from(body.unwrap_or_default())))
        .map_err(|error| unreachable(&error))?;
    let lost = |error: hyper::Error| HttpError::NoReply(error.to_string());
    let answered = async {
        let response = sender.send_request(request).await.map_err(lost)?;
        let status = response.status();
        let headers = response.headers().clone();
        let body = response.into_body().collect().await.map_err(lost)?;
        Ok(Answer {
            status,
            headers,
            body: body.to_bytes().to_vec(),
            reason: None,
        })
    };
    let answer = talia_prims::timeout(clock, REPLY, answered).await;
    connection.abort();
    answer.unwrap_or_else(|| Err(HttpError::NoReply("no answer in time".to_owned())))
}
