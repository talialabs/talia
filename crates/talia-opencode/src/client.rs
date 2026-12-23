//! The HTTP side of an OpenCode server, as upstream's SDK speaks it: basic
//! authentication, the folder in the query of a read and in a header of a
//! write, errors with the message the SDK gives them, and the event stream.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use http_body_util::{BodyExt as _, Full};
use hyper::body::{Bytes, Frame, Incoming};
use hyper::header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use hyper::{Method, Request, Response};
use serde_json::{Value, json};
use talia_prims::{Clock, js, timeout};
use talia_provider::NativeLog;

/// What the native provider log calls this.
const PROTOCOL: &str = "opencode.http";

/// The connections of every server talia speaks to.
#[derive(Clone)]
pub struct Http(talia_net::Client<Full<Bytes>>);

impl Default for Http {
    fn default() -> Self {
        // Without any certificate only plain HTTP works, which is all a server
        // talia starts itself needs.
        let connector = talia_net::connector(talia_tls::client_config_or_none());
        Self(talia_net::client(connector))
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

/// The log of the session, which never shows the server's password, should a
/// tool print it.
fn recording(password: &str) -> NativeLog {
    let native = NativeLog::current();
    native.environment([(&"OPENCODE_SERVER_PASSWORD".into(), &password.into())]);
    native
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
    /// That of the session this client is made for.
    native: NativeLog,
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
            native: recording(password),
        }
    }

    /// Records an event of the stream.
    pub(crate) fn heard(&self, event: &Value) {
        if self.native.is_recording() {
            // As upstream's logger sees one, which is how its passing updates
            // are known (`shouldPersistProviderEvent`).
            let named = json!({ "type": event["type"], "payload": event });
            self.native.received(PROTOCOL, &named);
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
        let mut request = Request::builder().method(method.clone()).uri(&url);
        if !read {
            request = request.header("x-opencode-directory", folder);
        }
        if let Some(authorization) = &self.authorization {
            request = request.header(AUTHORIZATION, authorization);
        }
        if self.native.is_recording() {
            let asked = json!({ "method": method.as_str(), "path": path, "body": body });
            self.native.sent(PROTOCOL, &asked);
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
        if self.native.is_recording() {
            let answered = serde_json::from_slice::<Value>(&bytes)
                .unwrap_or_else(|_| String::from_utf8_lossy(&bytes).into());
            let answered = json!({
                "method": method.as_str(),
                "path": path,
                "status": status.as_u16(),
                "body": answered,
            });
            self.native.received(PROTOCOL, &answered);
        }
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
            if let Some(event) = self.held() {
                return Some(Ok(event));
            }
            let frame = self.body.frame().await?;
            if let Err(broken) = self.take(frame) {
                return Some(Err(broken));
            }
        }
    }

    /// The same, but a stream that sends nothing at all for `silence`, not
    /// even a comment, is broken.
    pub async fn next_unless_silent(
        &mut self,
        clock: &dyn Clock,
        silence: Duration,
    ) -> Option<Result<Value, Broken>> {
        loop {
            if let Some(event) = self.held() {
                return Some(Ok(event));
            }
            let Some(frame) = timeout(clock, silence, self.body.frame()).await else {
                return Some(Err(Broken));
            };
            if let Err(broken) = self.take(frame?) {
                return Some(Err(broken));
            }
        }
    }

    /// The next event among what has come already.
    fn held(&mut self) -> Option<Value> {
        while let Some(block) = take_block(&mut self.buffer) {
            if let Some(event) = parse_block(&block) {
                return Some(event);
            }
        }
        None
    }

    fn take(&mut self, frame: Result<Frame<Bytes>, hyper::Error>) -> Result<(), Broken> {
        let frame = frame.map_err(|_| Broken)?;
        if let Some(data) = frame.data_ref() {
            self.buffer.extend_from_slice(data);
        }
        Ok(())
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

#[cfg(test)]
mod recording_tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    #[derive(Default)]
    struct Hidden(Mutex<Vec<Value>>);

    impl talia_provider::SessionLog for Hidden {
        fn frame(&self, _: &str, _: bool, _: bool, _: Value) {}

        fn hide(&self, value: &Value) {
            self.0.lock().unwrap().push(value.clone());
        }
    }

    #[tokio::test]
    async fn the_servers_password_is_named_to_the_log() {
        let hidden = Arc::new(Hidden::default());
        let log = NativeLog::new(hidden.clone());
        let opening = async { Client::new(Http::default(), "http://127.0.0.1:1", "made-up", "/") };
        log.during(opening).await;
        let named = serde_json::json!({ "env": { "OPENCODE_SERVER_PASSWORD": "made-up" } });
        assert_eq!(*hidden.0.lock().unwrap(), [named]);
    }
}
