//! The MCP endpoint over HTTP, and the messages of its answers
//! (`packages/shared/src/mcpResponsePayloads.ts`).

use std::collections::VecDeque;

use http_body_util::{BodyExt as _, Full};
use hyper::body::{Bytes, Incoming};
use hyper::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderName, HeaderValue};
use hyper::{Method, Request, Response, StatusCode, Uri};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use serde_json::Value;

/// The session header of the MCP transport.
pub const SESSION: &str = "mcp-session-id";
/// The header that names the protocol version in use.
pub const VERSION: &str = "mcp-protocol-version";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("The MCP endpoint is not an HTTP address.")]
    Endpoint,
    #[error("The request holds what an HTTP header cannot carry.")]
    Header,
    #[error(transparent)]
    Send(#[from] hyper_util::client::legacy::Error),
    #[error(transparent)]
    Body(#[from] hyper::Error),
    #[error(transparent)]
    Json(#[from] talia_json::SyntaxError),
}

/// This server's endpoint, with the session's bearer.
pub struct Endpoint {
    client: Client<HttpConnector, Full<Bytes>>,
    uri: Uri,
    authorization: HeaderValue,
}

impl Endpoint {
    /// # Errors
    ///
    /// When the address is not `http://` or the bearer cannot be a header.
    pub fn new(endpoint: &str, authorization: &str) -> Result<Self, Error> {
        let uri: Uri = endpoint.parse().map_err(|_| Error::Endpoint)?;
        if uri.scheme_str() != Some("http") {
            return Err(Error::Endpoint);
        }
        let mut authorization = HeaderValue::from_str(authorization).map_err(|_| Error::Header)?;
        authorization.set_sensitive(true);
        Ok(Self {
            client: Client::builder(TokioExecutor::new()).build_http(),
            uri,
            authorization,
        })
    }

    /// Sends `body`, or nothing, with the usual headers and `headers`.
    pub async fn send(
        &self,
        method: Method,
        headers: &[(&str, &str)],
        body: Option<String>,
    ) -> Result<Response<Incoming>, Error> {
        let mut request = Request::new(Full::default());
        *request.uri_mut() = self.uri.clone();
        *request.method_mut() = method;
        let all = request.headers_mut();
        all.insert(
            ACCEPT,
            HeaderValue::from_static("application/json, text/event-stream"),
        );
        all.insert(AUTHORIZATION, self.authorization.clone());
        if body.is_some() {
            all.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        }
        for (name, value) in headers {
            let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| Error::Header)?;
            let value = HeaderValue::from_str(value).map_err(|_| Error::Header)?;
            all.insert(name, value);
        }
        if let Some(body) = body {
            *request.body_mut() = Full::new(Bytes::from(body));
        }
        Ok(self.client.request(request).await?)
    }
}

/// The value of a header of an answer.
#[must_use]
pub fn header(response: &Response<Incoming>, name: &str) -> Option<String> {
    let value = response.headers().get(name)?.to_str().ok()?;
    Some(value.to_owned())
}

/// The events of a `text/event-stream`, taken in as the bytes come.
#[derive(Default)]
struct Events {
    line: Vec<u8>,
    lines: Vec<String>,
    after_return: bool,
    ready: VecDeque<String>,
}

impl Events {
    /// The data of an event of MCP messages; other named events are not
    /// JSON-RPC.
    fn data(lines: &[String]) -> Option<String> {
        let kind = lines
            .iter()
            .rfind(|line| *line == "event" || line.starts_with("event:"));
        let message = [
            "event",
            "event:",
            "event: ",
            "event:message",
            "event: message",
        ];
        if kind.is_some_and(|kind| !message.contains(&kind.as_str())) {
            return None;
        }
        let data: Vec<&str> = lines
            .iter()
            .filter_map(|line| line.strip_prefix("data:"))
            .map(str::trim_start)
            .collect();
        let data = data.join("\n");
        (!data.is_empty()).then_some(data)
    }

    fn take(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            let joined = std::mem::replace(&mut self.after_return, byte == b'\r');
            if joined && byte == b'\n' {
                continue;
            }
            if byte != b'\n' && byte != b'\r' {
                self.line.push(byte);
            } else if self.line.is_empty() {
                let lines = std::mem::take(&mut self.lines);
                self.ready.extend(Self::data(&lines));
            } else {
                let line = std::mem::take(&mut self.line);
                self.lines.push(String::from_utf8_lossy(&line).into_owned());
            }
        }
    }
}

enum Body {
    /// An event that the stream ends within is dropped.
    Stream(Incoming, Events),
    Whole(Incoming),
    Done,
}

/// The JSON-RPC messages of an answer, one at a time.
pub struct Payloads(Body);

impl Payloads {
    #[must_use]
    pub fn of(response: Response<Incoming>) -> Self {
        let status = response.status();
        if status == StatusCode::ACCEPTED || status == StatusCode::NO_CONTENT {
            return Self(Body::Done);
        }
        let kind = header(&response, CONTENT_TYPE.as_str()).unwrap_or_default();
        let kind = kind.split(';').next().unwrap_or_default().trim();
        let stream = kind.eq_ignore_ascii_case("text/event-stream");
        let body = response.into_body();
        Self(match stream {
            true => Body::Stream(body, Events::default()),
            false => Body::Whole(body),
        })
    }

    pub async fn next(&mut self) -> Result<Option<Value>, Error> {
        match &mut self.0 {
            Body::Done => Ok(None),
            Body::Stream(body, events) => loop {
                if let Some(data) = events.ready.pop_front() {
                    return Ok(Some(talia_json::parse(&data)?));
                }
                let Some(frame) = body.frame().await else {
                    return Ok(None);
                };
                if let Ok(bytes) = frame?.into_data() {
                    events.take(&bytes);
                }
            },
            Body::Whole(body) => {
                let bytes = body.collect().await?.to_bytes();
                self.0 = Body::Done;
                let text = String::from_utf8_lossy(&bytes);
                let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
                if text.trim().is_empty() {
                    return Ok(None);
                }
                Ok(Some(talia_json::parse(text)?))
            }
        }
    }
}

/// The protocol version a result names.
#[must_use]
pub fn version_of(payload: &Value) -> Option<&str> {
    let version = payload.get("result")?.get("protocolVersion")?.as_str()?;
    (!version.is_empty()).then_some(version)
}
