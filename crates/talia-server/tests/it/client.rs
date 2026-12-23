//! Talks to `/ws` as the web app does: the same query, frames in parts, an
//! `Ack` for every chunk, payloads and answers of the contract's types.

use std::collections::{HashMap, VecDeque};
use std::fmt;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use talia_contracts_rpc::Rpc;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::server::{Log, PATIENCE, SECRET, Server};

/// `appendOrchestrationProtocol` and `makeSession` of the client runtime.
pub const QUERY: &str = "orchestrationProtocol=2\
    &clientCapabilities=settingsSecretReferences%2ChttpUsageLimitSources\
    &frameParts=1&ackWindow=4";

/// How one call went. The report has a line for each.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Works,
    /// Nobody has built the method.
    Missing,
    /// The method exists and its answer is an error, a defect or not of the
    /// contract's type.
    Fails(String),
}

pub struct Client {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    pub log: Log,
    next_id: u64,
    parts: String,
    /// Messages that came while waiting for another request's.
    waiting: HashMap<String, VecDeque<Value>>,
    pub report: Report,
}

#[derive(Clone, Debug, Default)]
pub struct Report(pub Vec<(&'static str, Outcome)>);

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (method, outcome) in &self.0 {
            match outcome {
                Outcome::Works => writeln!(f, "ok       {method}")?,
                Outcome::Missing => writeln!(f, "missing  {method}")?,
                Outcome::Fails(why) => writeln!(f, "FAILS    {method}: {why}")?,
            }
        }
        Ok(())
    }
}

impl Report {
    pub fn failures(&self) -> Vec<&(&'static str, Outcome)> {
        self.0
            .iter()
            .filter(|(_, outcome)| matches!(outcome, Outcome::Fails(_)))
            .collect()
    }
}

fn is_unbuilt(cause: &Value) -> bool {
    cause
        .pointer("/0/defect")
        .and_then(Value::as_str)
        .is_some_and(|text| text.ends_with(" is not available on this server yet"))
}

impl Client {
    /// With the test session.
    pub async fn connect(server: &Server) -> Self {
        Self::open_socket(server, "", Some(SECRET)).await
    }

    /// As the web app does after it signed in.
    pub async fn connect_with_ticket(server: &Server, ticket: &str) -> Self {
        Self::open_socket(server, &format!("&wsTicket={ticket}"), None).await
    }

    /// With a ticket, as a proxy on this machine passes it on from `from`.
    pub async fn connect_forwarded(server: &Server, ticket: &str, from: &str) -> Self {
        let query = format!("&wsTicket={ticket}");
        Self::open_socket_from(server, &query, None, Some(from)).await
    }

    /// With a bearer token, as `talia auth session issue` hands one out.
    pub async fn connect_bearer(server: &Server, token: &str) -> Self {
        Self::open_socket(server, "", Some(token)).await
    }

    async fn open_socket(server: &Server, query: &str, secret: Option<&str>) -> Self {
        Self::open_socket_from(server, query, secret, None).await
    }

    async fn open_socket_from(
        server: &Server,
        query: &str,
        secret: Option<&str>,
        forwarded: Option<&str>,
    ) -> Self {
        let origin = server.origin.replacen("http", "ws", 1);
        let url = format!("{origin}/ws?{QUERY}{query}");
        let mut request = url.into_client_request().expect("a URL");
        if let Some(secret) = secret {
            let secret = format!("Bearer {secret}").parse().expect("a header");
            request.headers_mut().insert("authorization", secret);
        }
        if let Some(from) = forwarded {
            let from = from.parse().expect("a header");
            request.headers_mut().insert("x-forwarded-for", from);
        }
        let (socket, _) = tokio_tungstenite::connect_async(request)
            .await
            .expect("a socket");
        Self {
            socket,
            log: server.log.clone(),
            next_id: 0,
            parts: String::new(),
            waiting: HashMap::new(),
            report: Report::default(),
        }
    }

    pub async fn send(&mut self, message: &Value) {
        let text = talia_json::stringify(message);
        self.socket
            .send(Message::text(text))
            .await
            .expect("the socket is open");
    }

    /// The next whole message, or how the server closed the socket.
    pub async fn receive(&mut self) -> Result<Value, Option<CloseFrame>> {
        loop {
            let message = match tokio::time::timeout(PATIENCE, self.socket.next()).await {
                Err(_) => panic!("the server says nothing:\n{}", self.log.text()),
                Ok(None) => return Err(None),
                Ok(Some(message)) => message.expect("the socket works"),
            };
            match message {
                Message::Text(text) => {
                    if let Some(part) = text.strip_prefix('\u{1e}') {
                        self.parts.push_str(part);
                        continue;
                    }
                    let whole = std::mem::take(&mut self.parts) + text.as_str();
                    return Ok(talia_json::parse(&whole).expect("the server writes JSON"));
                }
                Message::Close(frame) => return Err(frame),
                _ => {}
            }
        }
    }

    pub async fn request(&mut self, method: &str, payload: Value) -> String {
        self.next_id += 1;
        let id = self.next_id.to_string();
        self.send(&json!({
            "_tag": "Request", "id": id, "tag": method, "payload": payload, "headers": [],
        }))
        .await;
        id
    }

    /// The next `Chunk` or `Exit` of a request. Chunks are acknowledged. Nothing is
    /// lost when the caller stops waiting.
    pub async fn next(&mut self, id: &str) -> Value {
        loop {
            if let Some(message) = self.waiting.get_mut(id).and_then(VecDeque::pop_front) {
                return message;
            }
            let message = self.receive().await.expect("the socket stays open");
            let Some(of) = message.get("requestId").and_then(Value::as_str) else {
                continue;
            };
            let of = of.to_owned();
            let is_chunk = message["_tag"] == "Chunk";
            let waiting = self.waiting.entry(of.clone()).or_default();
            waiting.push_back(message);
            if is_chunk {
                self.send(&json!({ "_tag": "Ack", "requestId": of })).await;
            }
        }
    }

    fn payload<R: Rpc>(payload: Value) -> Value {
        if let Err(error) = serde_json::from_value::<R::Payload>(payload.clone()) {
            panic!("the test's payload for {} is wrong: {error}", R::METHOD);
        }
        payload
    }

    /// Reads an answer as the web app does: the contract's schema first, which
    /// also expands the compact forms, then the type.
    fn decoded<R: Rpc>(value: &Value) -> Result<R::Success, Outcome> {
        let fails = |error: String| {
            let mut text = talia_json::stringify(value);
            if let Some((end, _)) = text.char_indices().nth(400) {
                text.truncate(end);
            }
            Outcome::Fails(format!("not the contract's type: {error}: {text}"))
        };
        let schema = talia_schema::schema(&format!("rpc:{}:success", R::METHOD))
            .unwrap_or_else(|| panic!("no schema for the answer of {}", R::METHOD));
        let decoded = schema
            .decode(value)
            .map_err(|error| fails(error.message()))?;
        serde_json::from_value(decoded).map_err(|error| fails(error.to_string()))
    }

    /// Calls a one-shot method.
    pub async fn call<R: Rpc>(&mut self, payload: Value) -> Option<R::Success> {
        assert!(!R::STREAM, "{} is a stream", R::METHOD);
        let id = self.request(R::METHOD, Self::payload::<R>(payload)).await;
        let exit = self.next(&id).await["exit"].take();
        let answer = if exit["_tag"] == "Success" {
            // `undefined` is a missing key.
            Self::decoded::<R>(exit.get("value").unwrap_or(&Value::Null))
        } else if is_unbuilt(&exit["cause"]) {
            Err(Outcome::Missing)
        } else {
            Err(Outcome::Fails(talia_json::stringify(&exit["cause"])))
        };
        self.note(R::METHOD, answer)
    }

    /// Opens a stream and waits for its first chunk. The stream stays open;
    /// [`Self::items`] reads on.
    pub async fn open<R: Rpc>(&mut self, payload: Value) -> Option<(String, Vec<R::Success>)> {
        assert!(R::STREAM, "{} is not a stream", R::METHOD);
        let id = self.request(R::METHOD, Self::payload::<R>(payload)).await;
        // An unbuilt stream says nothing at all; the server's log says that.
        let missing = format!("missing  {} (the stream", R::METHOD);
        let mut log = self.log.clone();
        let first = tokio::select! {
            message = self.next(&id) => Some(message),
            Some(()) = log.wait(|line| line.contains(&missing).then_some(())) => None,
        };
        let items = match first {
            None => Err(Outcome::Missing),
            Some(message) => Self::chunk::<R>(&message),
        };
        let items = self.note(R::METHOD, items)?;
        Some((id, items))
    }

    /// The items of the next chunk of a stream opened before.
    pub async fn items<R: Rpc>(&mut self, id: &str) -> Vec<R::Success> {
        let message = self.next(id).await;
        Self::chunk::<R>(&message)
            .unwrap_or_else(|why| panic!("{}: {why:?}\n{}", R::METHOD, self.log.text()))
    }

    fn chunk<R: Rpc>(message: &Value) -> Result<Vec<R::Success>, Outcome> {
        let Some(values) = message.get("values").and_then(Value::as_array) else {
            let end = talia_json::stringify(message);
            return Err(Outcome::Fails(format!("the stream ended: {end}")));
        };
        values.iter().map(Self::decoded::<R>).collect()
    }

    fn note<T>(&mut self, method: &'static str, answer: Result<T, Outcome>) -> Option<T> {
        let (outcome, answer) = match answer {
            Ok(answer) => (Outcome::Works, Some(answer)),
            Err(outcome) => (outcome, None),
        };
        self.report.0.push((method, outcome));
        answer
    }
}
