//! One request to the server over HTTP/1.1, to the origin it wrote down.

use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use http_body_util::{BodyExt as _, Full};
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use tokio::net::TcpStream;
use url::Url;

pub(crate) struct Answer {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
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

pub(crate) async fn request(
    origin: &str,
    method: Method,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<Vec<u8>>,
) -> Result<Answer, HttpError> {
    let unreachable = |error: &dyn std::fmt::Display| HttpError::NotConnected(error.to_string());
    let url = Url::parse(origin).map_err(|error| unreachable(&error))?;
    let address = url
        .socket_addrs(|| Some(80))
        .map_err(|error| unreachable(&error))?;
    let stream = TcpStream::connect(address.as_slice())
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
    let response = sender.send_request(request).await.map_err(lost)?;
    let status = response.status();
    let headers = response.headers().clone();
    let body = response.into_body().collect().await.map_err(lost)?;
    connection.abort();
    Ok(Answer {
        status,
        headers,
        body: body.to_bytes().to_vec(),
    })
}
