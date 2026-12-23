//! The HTTP side of an OpenCode server, as upstream's SDK speaks it: basic
//! authentication, the folder in the query of a read and in a header of a
//! write, errors with the message the SDK gives them, and the event stream.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use http_body_util::{BodyExt as _, Full};
use hyper::body::{Bytes, Incoming};
use hyper::header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use hyper::{Method, Request, Response};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client as Pool;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use serde_json::Value;
use talia_prims::js;

type Connector = HttpsConnector<HttpConnector>;

/// The connections of every server talia speaks to.
#[derive(Clone)]
pub struct Http(Pool<Connector, Full<Bytes>>);

impl Default for Http {
    #[allow(
        deprecated,
        reason = "ring: aws-lc-rs is a C library that takes minutes to build"
    )]
    fn default() -> Self {
        let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
        let builder = HttpsConnectorBuilder::new();
        // Without the system's certificates only plain HTTP works, which is all
        // a server talia starts itself needs.
        let connector =
            match builder.with_provider_and_native_roots(std::sync::Arc::clone(&provider)) {
                Ok(builder) => builder.https_or_http().enable_http1().build(),
                Err(error) => {
                    tracing::warn!(%error, "no TLS for OpenCode servers");
                    HttpsConnectorBuilder::new()
                        .with_tls_config(
                            rustls::ClientConfig::builder_with_provider(provider)
                                .with_safe_default_protocol_versions()
                                .expect("ring has the default versions")
                                .with_root_certificates(rustls::RootCertStore::empty())
                                .with_no_client_auth(),
                        )
                        .https_or_http()
                        .enable_http1()
                        .build()
                }
            };
        Self(Pool::builder(TokioExecutor::new()).build(connector))
    }
}

impl Http {
    /// One request, its body still to be read. `None` when no answer came.
    pub(crate) async fn open(&self, request: Request<Full<Bytes>>) -> Option<Response<Incoming>> {
        self.0.request(request).await.ok()
    }

    /// One request whose status, content type and body are all that matter.
    /// `None` when no answer came.
    pub async fn fetch(&self, request: Request<Full<Bytes>>) -> Option<(u16, String, Bytes)> {
        let response = self.0.request(request).await.ok()?;
        let status = response.status().as_u16();
        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let body = response.into_body().collect().await.ok()?.to_bytes();
        Some((status, content_type, body))
    }
}

/// A request that did not get a usable answer. It reads as the SDK's error.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error("{message}")]
pub struct ClientError {
    pub message: String,
    /// `None` when no answer came.
    pub status: Option<u16>,
}

impl ClientError {
    pub(crate) fn without_answer(message: &str) -> Self {
        Self {
            message: message.to_owned(),
            status: None,
        }
    }
}

const HTML: &str =
    "Request is not supported by this version of OpenCode Server (Server responded with text/html)";

/// One server, spoken to about one folder.
#[derive(Clone)]
pub struct Client {
    http: Http,
    /// Without a `/` at its end.
    base: String,
    authorization: Option<HeaderValue>,
    directory: String,
}

impl Client {
    pub fn new(http: Http, base: &str, password: &str, directory: &str) -> Self {
        let authorization = (!password.is_empty())
            .then(|| format!("Basic {}", STANDARD.encode(format!("opencode:{password}"))))
            .and_then(|value| HeaderValue::from_str(&value).ok());
        Self {
            http,
            base: base.trim_end_matches('/').to_owned(),
            authorization,
            directory: directory.to_owned(),
        }
    }

    /// The same server, about another folder.
    pub fn in_folder(&self, directory: &str) -> Self {
        Self {
            directory: directory.to_owned(),
            ..self.clone()
        }
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(Response<Incoming>, String), ClientError> {
        let folder = js::encode_uri_component(&self.directory)
            .map_err(|error| ClientError::without_answer(&error.to_string()))?;
        let read = method == Method::GET;
        let mut url = format!("{}{path}", self.base);
        if read {
            let joint = if url.contains('?') { '&' } else { '?' };
            url = format!("{url}{joint}directory={folder}");
        }
        let mut request = Request::builder().method(method).uri(&url);
        if !read {
            request = request.header("x-opencode-directory", folder);
        }
        if let Some(authorization) = &self.authorization {
            request = request.header(AUTHORIZATION, authorization);
        }
        let bytes = match body {
            Some(body) => {
                request = request.header(CONTENT_TYPE, "application/json");
                Bytes::from(talia_json::stringify(body))
            }
            None => Bytes::new(),
        };
        let request = request
            .body(Full::new(bytes))
            .map_err(|_| ClientError::without_answer("fetch failed"))?;
        let response = self.http.0.request(request).await;
        let response = response.map_err(|_| ClientError::without_answer("fetch failed"))?;
        Ok((response, url))
    }

    /// The answer's JSON, `null` for none.
    async fn request(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, ClientError> {
        let (response, url) = self.send(method.clone(), path, body).await?;
        let status = response.status();
        let html = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with("text/html"));
        let bytes = response.into_body().collect().await;
        let bytes = bytes
            .map_err(|_| ClientError::without_answer("fetch failed"))?
            .to_bytes();
        if html {
            return Err(ClientError {
                message: HTML.to_owned(),
                status: Some(status.as_u16()),
            });
        }
        if status.is_success() {
            return Ok(serde_json::from_slice(&bytes).unwrap_or(Value::Null));
        }
        // `wrapClientError`
        let text = String::from_utf8_lossy(&bytes);
        let body: Value =
            serde_json::from_str(&text).unwrap_or_else(|_| Value::String(text.to_string()));
        let named = [
            &body["data"]["message"],
            &body["message"],
            &body["name"],
            &body,
        ];
        let message = named
            .iter()
            .find_map(|value| value.as_str().filter(|text| !text.is_empty()))
            .map(str::to_owned);
        let has_fields = body.as_object().is_some_and(|fields| !fields.is_empty())
            || body.as_array().is_some_and(|items| !items.is_empty());
        let message = message.unwrap_or_else(|| {
            let reason = status.canonical_reason().unwrap_or_default();
            let described = format!("{method} {url} \u{2192} {} {reason}", status.as_u16());
            let described = described.trim_end();
            if has_fields {
                described.to_owned()
            } else {
                format!("opencode server {described}: (empty response body)")
            }
        });
        Err(ClientError {
            message: js::trim(&message).to_owned(),
            status: Some(status.as_u16()),
        })
    }

    pub async fn get(&self, path: &str) -> Result<Value, ClientError> {
        self.request(Method::GET, path, None).await
    }

    pub async fn post(&self, path: &str, body: Option<&Value>) -> Result<Value, ClientError> {
        self.request(Method::POST, path, body).await
    }

    pub async fn patch(&self, path: &str, body: &Value) -> Result<Value, ClientError> {
        self.request(Method::PATCH, path, Some(body)).await
    }

    pub async fn delete(&self, path: &str) -> Result<Value, ClientError> {
        self.request(Method::DELETE, path, None).await
    }

    /// One connection to `/event`.
    pub async fn events(&self) -> Result<Events, ClientError> {
        let (response, url) = self.send(Method::GET, "/event", None).await?;
        let status = response.status();
        if !status.is_success() {
            let reason = status.canonical_reason().unwrap_or_default();
            return Err(ClientError {
                message: format!("SSE failed: {} {reason} ({url})", status.as_u16()),
                status: Some(status.as_u16()),
            });
        }
        Ok(Events::of(response.into_body()))
    }
}

/// The events of one connection.
pub struct Events {
    body: Incoming,
    buffer: Vec<u8>,
}

/// The connection broke, so it is worth opening another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Broken;

impl Events {
    /// The events of an answer that was accepted.
    pub(crate) fn of(body: Incoming) -> Self {
        Self {
            body,
            buffer: Vec::new(),
        }
    }

    /// The next event. `None`: the server ended the stream. Cancel safe.
    pub async fn next(&mut self) -> Option<Result<Value, Broken>> {
        loop {
            while let Some(block) = take_block(&mut self.buffer) {
                if let Some(event) = parse_block(&block) {
                    return Some(Ok(event));
                }
            }
            match self.body.frame().await? {
                Ok(frame) => {
                    if let Some(data) = frame.data_ref() {
                        self.buffer.extend_from_slice(data);
                    }
                }
                Err(_) => return Some(Err(Broken)),
            }
        }
    }
}

/// What stands before the first empty line, which is taken out with it.
fn take_block(buffer: &mut Vec<u8>) -> Option<Vec<u8>> {
    let mut line = 0;
    for (index, byte) in buffer.iter().enumerate() {
        if *byte != b'\n' {
            continue;
        }
        let text = &buffer[line..index];
        if text.is_empty() || text == b"\r" {
            let block = buffer[..line].to_vec();
            buffer.drain(..=index);
            return Some(block);
        }
        line = index + 1;
    }
    None
}

/// The `data:` lines of a block as JSON.
fn parse_block(block: &[u8]) -> Option<Value> {
    let text = String::from_utf8_lossy(block);
    let data: Vec<&str> = text
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .map(js::trim_start)
        .collect();
    if data.is_empty() {
        return None;
    }
    serde_json::from_str(&data.join("\n")).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_are_cut_at_empty_lines() {
        let mut buffer = b"data: {\"a\":\r\ndata: 1}\r\n\r\n: ping\n\ndata: 2".to_vec();
        let first = take_block(&mut buffer).and_then(|block| parse_block(&block));
        assert_eq!(first, Some(serde_json::json!({ "a": 1 })));
        let ping = take_block(&mut buffer).expect("a comment is a block");
        assert_eq!(parse_block(&ping), None);
        assert_eq!(take_block(&mut buffer), None);
        assert_eq!(buffer, b"data: 2");
    }
}
