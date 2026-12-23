//! The HTTP side of an OpenCode 2 server, as upstream's client speaks it
//! (`OpenCode2Client.ts`): basic authentication, the folder as
//! `location[directory]`, and errors told apart by what went wrong.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use http_body_util::{BodyExt as _, Full};
use hyper::body::Bytes;
use hyper::header::{ACCEPT, AUTHORIZATION, HeaderValue};
use hyper::{Method, Request};
use serde_json::{Value, json};
use talia_prims::{Clock, js, timeout};
use talia_provider::NativeLog;

use crate::client::{Events, Http, PROTOCOL, recording};

/// Why a request got no usable answer.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Failure {
    #[error("Could not reach the OpenCode server.")]
    Unreachable,
    #[error("Timed out waiting for the OpenCode server.")]
    Slow,
    #[error("The OpenCode server rejected the server password.")]
    Unauthorized,
    #[error("The OpenCode server returned HTTP {status}.")]
    Refused { status: u16, body: Value },
    /// A 2xx that is not what an OpenCode 2 server answers, such as 1.x's HTML.
    #[error("The server is not an OpenCode 2 server.")]
    Unreadable,
}

impl Failure {
    /// A server that is still activating a location's plugins says so for up
    /// to a minute.
    pub fn activating_plugins(&self) -> bool {
        matches!(self, Self::Refused { body, .. }
            if body["_tag"] == "ServiceUnavailableError" && body["service"] == "plugin")
    }
}

#[derive(Clone)]
pub(crate) struct Api {
    http: Http,
    /// Without a `/` at its end.
    pub base: String,
    authorization: HeaderValue,
    password: Arc<str>,
    clock: Arc<dyn Clock>,
    /// That of the session this is used for, none otherwise.
    native: NativeLog,
}

/// `?location[directory]=…`, or nothing: the server then uses its own.
fn location(directory: Option<&str>) -> Result<String, Failure> {
    let Some(directory) = directory else {
        return Ok(String::new());
    };
    let value = js::encode_uri_component(directory).map_err(|_| Failure::Unreadable)?;
    Ok(format!("?location%5Bdirectory%5D={value}"))
}

impl Api {
    pub fn new(http: Http, base: &str, password: &str, clock: Arc<dyn Clock>) -> Self {
        let pair = STANDARD.encode(format!("opencode:{password}"));
        let authorization = HeaderValue::from_str(&format!("Basic {pair}"))
            .unwrap_or_else(|_| HeaderValue::from_static("Basic"));
        Self {
            http,
            base: base.trim_end_matches('/').to_owned(),
            authorization,
            password: password.into(),
            clock,
            native: NativeLog::default(),
        }
    }

    /// The same server, recorded in the log of the session being opened.
    pub fn recording(&self) -> Self {
        Self {
            native: recording(&self.password),
            ..self.clone()
        }
    }

    /// Records an event of the stream. A part's deltas are left out: what they
    /// add up to comes whole when it ends.
    pub fn heard(&self, event: &Value) {
        let kind = event["type"].as_str();
        if self.native.is_recording() && !kind.is_some_and(|kind| kind.ends_with(".delta")) {
            let named = json!({ "type": event["type"], "payload": event });
            self.native.received(PROTOCOL, &named);
        }
    }

    fn request(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Request<Full<Bytes>>, Failure> {
        let mut request = Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.base))
            .header(AUTHORIZATION, self.authorization.clone());
        let bytes = match body {
            Some(body) => {
                request = request.header(hyper::header::CONTENT_TYPE, "application/json");
                Bytes::from(talia_json::stringify(body))
            }
            None => Bytes::new(),
        };
        request
            .body(Full::new(bytes))
            .map_err(|_| Failure::Unreachable)
    }

    /// The answer's JSON, `null` for none.
    pub async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, Failure> {
        let request = self.request(method.clone(), path, body)?;
        if self.native.is_recording() {
            let asked = json!({ "method": method.as_str(), "path": path, "body": body });
            self.native.sent(PROTOCOL, &asked);
        }
        let response = self.http.open(request).await.ok_or(Failure::Unreachable)?;
        let status = response.status();
        let bytes = response.into_body().collect().await;
        let bytes = bytes.map_err(|_| Failure::Unreachable)?.to_bytes();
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
        if status.as_u16() == 401 {
            return Err(Failure::Unauthorized);
        }
        if !status.is_success() {
            let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            return Err(Failure::Refused {
                status: status.as_u16(),
                body,
            });
        }
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&bytes).map_err(|_| Failure::Unreadable)
    }

    /// A read whose caller tells the answers apart itself: the status, the kind
    /// of content and the body.
    pub async fn answer(
        &self,
        path: &str,
        directory: Option<&str>,
    ) -> Result<(u16, String, Bytes), Failure> {
        let path = format!("{path}{}", location(directory)?);
        let request = self.request(Method::GET, &path, None)?;
        let response = self.http.open(request).await.ok_or(Failure::Unreachable)?;
        let status = response.status().as_u16();
        let kind = response.headers().get(hyper::header::CONTENT_TYPE);
        let kind = kind.and_then(|kind| kind.to_str().ok()).unwrap_or("");
        let kind = kind.split(';').next().unwrap_or("").trim().to_owned();
        let bytes = response.into_body().collect().await;
        let bytes = bytes.map_err(|_| Failure::Unreachable)?.to_bytes();
        Ok((status, kind, bytes))
    }

    pub async fn get(&self, path: &str) -> Result<Value, Failure> {
        self.send(Method::GET, path, None).await
    }

    /// The `data` of a read about a folder.
    pub async fn read(&self, path: &str, directory: Option<&str>) -> Result<Value, Failure> {
        let path = format!("{path}{}", location(directory)?);
        let mut answer = self.get(&path).await?;
        match answer.get_mut("data") {
            Some(data) => Ok(data.take()),
            None => Err(Failure::Unreadable),
        }
    }

    /// The same for a list.
    pub async fn list(&self, path: &str, directory: Option<&str>) -> Result<Vec<Value>, Failure> {
        match self.read(path, directory).await? {
            Value::Array(items) => Ok(items),
            _ => Err(Failure::Unreadable),
        }
    }

    /// `verifyServer`: only the server's information proves it is ready.
    pub async fn version(&self, limit: Duration) -> Result<String, Failure> {
        let info = timeout(&*self.clock, limit, self.get("/api/info"));
        let info = info.await.ok_or(Failure::Slow)??;
        match info["version"].as_str() {
            Some(version) => Ok(version.to_owned()),
            None => Err(Failure::Unreadable),
        }
    }

    /// One connection to the event stream, once the server accepted it.
    pub async fn events(&self) -> Result<Events, Failure> {
        let mut request = self.request(Method::GET, "/api/event", None)?;
        let accept = HeaderValue::from_static("text/event-stream");
        request.headers_mut().insert(ACCEPT, accept);
        let response = self.http.open(request).await.ok_or(Failure::Unreachable)?;
        let status = response.status().as_u16();
        match status {
            200..300 => Ok(Events::of(response.into_body())),
            401 => Err(Failure::Unauthorized),
            status => Err(Failure::Refused {
                status,
                body: Value::Null,
            }),
        }
    }
}
