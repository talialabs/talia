//! Who is given the session.
//!
//! The token may only go to the server it came from. An address alone does not say that: a laptop
//! on another network can find something else at the same address. So this file opens every
//! connection that carries the token, or something of the person's, or a ticket: it asks on that
//! connection which server it is, and sends on the same one. A connection that closes in between
//! is opened and asked again. Beside that, [`Keys`] sends only while the client's own connection
//! ([`Gate::connect`]) is up. Nobody else is given the token.
//!
//! What this does not stop: the server's id is public, so a server that copies it still gets the
//! token, and over plain `http` anybody on the way can read and change what is sent. `https` is
//! the answer to both. Pairing sends the code of the link, never a token.

use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt as _, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::client::conn::http1::SendRequest;
use hyper::header::{self, HeaderValue};
use hyper::http::request::Builder;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use tokio::sync::watch;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;
use url::Url;

use crate::client::NOT_CONNECTED;
use crate::http::{HttpError, PROTOCOL};
use crate::rpc::socket_url;
use crate::store::Session;
use crate::transport::{self, Trust};
use crate::wire::{Capabilities, Environment};

/// Said when something else answers at the saved address.
pub(crate) const OTHER_SERVER: &str = "Another server answers at this address now.";

/// The client's side: it holds the session and says when the connection is up.
pub(crate) struct Gate {
    keys: Keys,
    up: watch::Sender<bool>,
}

impl Gate {
    pub(crate) fn new(session: Session, trust: Trust) -> Self {
        let (up, seen) = watch::channel(false);
        let keys = Keys {
            session: Arc::new(session),
            trust,
            up: seen,
        };
        Self { keys, up }
    }

    /// The connection to the checked server is open, or is not.
    pub(crate) fn set(&self, up: bool) {
        self.up.send_replace(up);
    }

    /// For what runs beside the client's connection.
    pub(crate) fn keys(&self) -> Keys {
        self.keys.clone()
    }

    /// The worker's own connection, which is what says that the client is connected. The future
    /// borrows nothing.
    pub(crate) fn connect(
        &self,
    ) -> impl Future<Output = Result<(Socket, Capabilities), Unopened>> + use<> {
        let keys = self.keys();
        async move {
            let address = socket_url(&keys.session.origin);
            let opening = keys.upgrade(&address, true, Some(PROTOCOL));
            tokio::time::timeout(SOCKET_OPEN_TIMEOUT, opening)
                .await
                .unwrap_or_else(|_| Err(Unopened::Failed("The server did not answer.".to_owned())))
        }
    }
}

pub(crate) type Socket = WebSocketStream<Box<dyn transport::Stream>>;

/// Why there is no connection to send on.
pub(crate) enum Unopened {
    /// In words for the person.
    Failed(String),
    SignIn,
    OtherServer,
    OtherVersion,
    /// The server was reached and nothing listens on the port that the tunnel names.
    NothingThere,
}

impl Unopened {
    pub(crate) fn words(self) -> String {
        match self {
            Self::Failed(why) => why,
            Self::SignIn => "The server does not accept this sign-in any more.".to_owned(),
            Self::OtherServer => OTHER_SERVER.to_owned(),
            Self::OtherVersion => "This server speaks another version.".to_owned(),
            Self::NothingThere => "Nothing listens on that port there.".to_owned(),
        }
    }
}

/// A request that has no answer.
#[derive(Debug)]
pub(crate) enum Unanswered {
    /// Nothing of it was sent: why, in words.
    NotSent(String),
    /// It may have arrived: what went wrong.
    Lost(String),
}

/// Set by the server's tunnel when it reached the port and nothing listens.
const PORT_REFUSED: &str = "x-t3-tunnel-port-refused";
const SOCKET_OPEN_TIMEOUT: Duration = Duration::from_secs(15);
/// To open a connection and to be told on it which server it is.
const CHECK_PATIENCE: Duration = Duration::from_secs(15);
/// A connection that a server or a proxy closes right after the check is opened again this often.
const TRIES: u32 = 3;
/// A server's description is small.
const LARGEST_DESCRIPTION: usize = 64 * 1024;
/// The largest answer read whole.
const LARGEST_ANSWER: usize = 64 * 1024 * 1024;

/// What [`Keys::on_checked`] got no answer for.
enum Unsent {
    Words(String),
    Unopened(Unopened),
    Lost(String),
}

/// The client is gone.
#[derive(Debug)]
pub(crate) struct Gone;

/// What a task beside the client's connection has of the session.
#[derive(Clone)]
pub(crate) struct Keys {
    session: Arc<Session>,
    trust: Trust,
    up: watch::Receiver<bool>,
}

impl Keys {
    /// Which certificates are believed. It holds nothing secret.
    pub(crate) fn trust(&self) -> &Trust {
        &self.trust
    }

    /// The address, which is no secret.
    pub(crate) fn origin(&self) -> &str {
        &self.session.origin
    }

    fn up(&self) -> Result<(), String> {
        if *self.up.borrow() {
            Ok(())
        } else {
            Err(NOT_CONNECTED.to_owned())
        }
    }

    /// A new connection on which the server has just said that it is the one of this session.
    async fn checked(&self) -> Result<(SendRequest<Full<Bytes>>, Environment), Unopened> {
        let origin = &self.session.origin;
        let failed = |error: &dyn std::fmt::Display| {
            let error = HttpError::Unreachable(origin.clone(), error.to_string());
            Unopened::Failed(error.to_string())
        };
        let url = Url::parse(origin).map_err(|error| failed(&error))?;
        let checking = async {
            let socket = transport::open(&url, &self.trust)
                .await
                .map_err(|error| failed(&error))?;
            let (mut sender, connection) =
                hyper::client::conn::http1::handshake(TokioIo::new(socket))
                    .await
                    .map_err(|error| failed(&error))?;
            // Ends when the sender and the last answer are dropped.
            tokio::spawn(connection.with_upgrades());
            let request = Request::builder()
                .uri("/.well-known/t3/environment")
                .header(header::HOST, url.authority())
                .header(header::USER_AGENT, crate::rpc::AGENT)
                .header("x-t3-orchestration-protocol", PROTOCOL)
                .body(Full::default())
                .map_err(|error| failed(&error))?;
            let answer = sender
                .send_request(request)
                .await
                .map_err(|error| failed(&error))?;
            let status = answer.status();
            if !status.is_success() {
                return Err(Unopened::Failed(HttpError::Status(status).to_string()));
            }
            let body = Limited::new(answer.into_body(), LARGEST_DESCRIPTION)
                .collect()
                .await
                .map_err(|error| failed(&error))?
                .to_bytes();
            let environment: Environment = serde_json::from_slice(&body).map_err(|error| {
                Unopened::Failed(HttpError::Unreadable(error.to_string()).to_string())
            })?;
            if environment.environment_id != self.session.environment_id {
                return Err(Unopened::OtherServer);
            }
            Ok((sender, environment))
        };
        tokio::time::timeout(CHECK_PATIENCE, checking)
            .await
            .unwrap_or_else(|_| Err(Unopened::Failed(HttpError::Silent.to_string())))
    }

    /// Sends on the connection that was checked. `while_up` says whether the client's own connection
    /// must be up, which it cannot be for the one that opens it.
    async fn on_checked(
        &self,
        mut request: Request<Full<Bytes>>,
        version: Option<i64>,
        while_up: bool,
    ) -> Result<(Response<Incoming>, Environment), Unsent> {
        for _ in 0..TRIES {
            if while_up {
                self.up().map_err(Unsent::Words)?;
            }
            let (mut sender, environment) = self.checked().await.map_err(Unsent::Unopened)?;
            if version.is_some() && environment.orchestration_protocol_version != version {
                return Err(Unsent::Unopened(Unopened::OtherVersion));
            }
            // It may have closed after its answer: then it is opened and asked again.
            if sender.ready().await.is_err() {
                continue;
            }
            // It may have been lost while the address was asked.
            if while_up {
                self.up().map_err(Unsent::Words)?;
            }
            match sender.try_send_request(request).await {
                Ok(answer) => return Ok((answer, environment)),
                Err(mut error) => match error.take_message() {
                    Some(unsent) => request = unsent,
                    None => return Err(Unsent::Lost(error.into_error().to_string())),
                },
            }
        }
        Err(Unsent::Words(
            "The server closed the connection before anything was sent.".to_owned(),
        ))
    }

    /// One request, with the token where `signed`. An address that carries what allows it (an
    /// upload, a file's) is not signed, and goes only to the checked server all the same.
    pub(crate) async fn request(
        &self,
        request: Builder,
        body: Bytes,
        signed: bool,
    ) -> Result<Response<Incoming>, Unanswered> {
        let origin = &self.session.origin;
        let not_sent = |error: &dyn std::fmt::Display| {
            let error = HttpError::Unreachable(origin.clone(), error.to_string());
            Unanswered::NotSent(error.to_string())
        };
        let url = Url::parse(origin).map_err(|error| not_sent(&error))?;
        let mut request = request
            .body(Full::new(body))
            .map_err(|error| not_sent(&error))?;
        let headers = request.headers_mut();
        let host = url.authority().parse().map_err(|error| not_sent(&error))?;
        headers.insert(header::HOST, host);
        headers.insert(
            header::USER_AGENT,
            HeaderValue::from_static(crate::rpc::AGENT),
        );
        headers.insert("x-t3-orchestration-protocol", HeaderValue::from(PROTOCOL));
        if signed {
            let token = self.bearer().map_err(|error| not_sent(&error))?;
            headers.insert(header::AUTHORIZATION, token);
        }
        match self.on_checked(request, None, true).await {
            Ok((answer, _)) => Ok(answer),
            Err(Unsent::Words(why)) => Err(Unanswered::NotSent(why)),
            Err(Unsent::Unopened(why)) => Err(Unanswered::NotSent(why.words())),
            Err(Unsent::Lost(why)) => Err(Unanswered::Lost(why)),
        }
    }

    /// [`Keys::request`] with the whole answer, whatever its status. No redirect is followed.
    pub(crate) async fn transfer(
        &self,
        patience: Duration,
        request: Builder,
        body: Bytes,
        signed: bool,
    ) -> Result<(StatusCode, Bytes), HttpError> {
        let exchange = async {
            let answer = self.request(request, body, signed).await;
            let answer = answer.map_err(|error| match error {
                Unanswered::NotSent(why) => HttpError::NotSent(why),
                Unanswered::Lost(why) => HttpError::Unreachable(self.session.origin.clone(), why),
            })?;
            let status = answer.status();
            let body = Limited::new(answer.into_body(), LARGEST_ANSWER)
                .collect()
                .await
                .map_err(|error| HttpError::Unreadable(error.to_string()))?
                .to_bytes();
            Ok((status, body))
        };
        tokio::time::timeout(patience, exchange)
            .await
            .map_err(|_| HttpError::Silent)?
    }

    /// A socket at a path of the server's, with the token where `signed` (a ticket in the path
    /// signs for itself).
    pub(crate) async fn socket(&self, path: &str, signed: bool) -> Result<Socket, Unopened> {
        self.up().map_err(Unopened::Failed)?;
        // `http` to `ws`, `https` to `wss`.
        let address = format!("{}{path}", self.session.origin.replacen("http", "ws", 1));
        let (socket, _) = self.upgrade_while(&address, signed, None, true).await?;
        Ok(socket)
    }

    async fn upgrade(
        &self,
        address: &str,
        signed: bool,
        version: Option<i64>,
    ) -> Result<(Socket, Capabilities), Unopened> {
        self.upgrade_while(address, signed, version, false).await
    }

    async fn upgrade_while(
        &self,
        address: &str,
        signed: bool,
        version: Option<i64>,
        while_up: bool,
    ) -> Result<(Socket, Capabilities), Unopened> {
        let failed = |error: &dyn std::fmt::Display| Unopened::Failed(error.to_string());
        let (mut parts, ()) = address
            .into_client_request()
            .map_err(|error| failed(&error))?
            .into_parts();
        // The connection is the server's already: the request names only the path.
        let path = parts.uri.path_and_query().map_or("/", |path| path.as_str());
        parts.uri = path.parse().map_err(|error| failed(&error))?;
        if signed {
            let token = self.bearer().map_err(|error| failed(&error))?;
            parts.headers.insert(header::AUTHORIZATION, token);
        }
        let key = parts.headers.get(header::SEC_WEBSOCKET_KEY);
        let accept = derive_accept_key(key.map_or(&[][..], HeaderValue::as_bytes));
        let request = Request::from_parts(parts, Full::default());
        let answered = self.on_checked(request, version, while_up).await;
        let (mut answer, environment) = answered.map_err(|error| match error {
            Unsent::Words(why) | Unsent::Lost(why) => Unopened::Failed(why),
            Unsent::Unopened(why) => why,
        })?;
        match answer.status() {
            StatusCode::SWITCHING_PROTOCOLS => {}
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return Err(Unopened::SignIn),
            _ if answer.headers().contains_key(PORT_REFUSED) => return Err(Unopened::NothingThere),
            status => return Err(Unopened::Failed(HttpError::Status(status).to_string())),
        }
        let accepted = answer.headers().get(header::SEC_WEBSOCKET_ACCEPT);
        if accepted.map(HeaderValue::as_bytes) != Some(accept.as_bytes()) {
            return Err(Unopened::Failed("The server opened no socket.".to_owned()));
        }
        let upgraded = hyper::upgrade::on(&mut answer)
            .await
            .map_err(|error| failed(&error))?;
        let stream: Box<dyn transport::Stream> = Box::new(TokioIo::new(upgraded));
        let socket = WebSocketStream::from_raw_socket(stream, Role::Client, None).await;
        Ok((socket, environment.capabilities))
    }

    /// Whether the server can be had now, and is the one of this session. Sends nothing of it.
    pub(crate) async fn reachable(&self) -> bool {
        self.up().is_ok() && self.checked().await.is_ok()
    }

    fn bearer(&self) -> Result<HeaderValue, header::InvalidHeaderValue> {
        let mut token = HeaderValue::from_str(&format!("Bearer {}", self.session.token.0))?;
        token.set_sensitive(true);
        Ok(token)
    }

    /// For a test that has no client. The client's own connection counts as up.
    #[cfg(test)]
    pub(crate) fn of(session: Session) -> Self {
        let gate = Gate::new(session, Trust::default());
        gate.set(true);
        gate.keys()
    }

    /// Waits for the connection.
    pub(crate) async fn connected(&self) -> Result<(), Gone> {
        let mut up = self.up.clone();
        up.wait_for(|up| *up).await.map(drop).map_err(|_| Gone)
    }

    /// Waits until there is no connection, or no client.
    pub(crate) async fn lost(&self) {
        let mut up = self.up.clone();
        // An error says that the client is gone, which is lost too.
        let _ = up.wait_for(|up| !*up).await;
    }

    /// Runs `work` while there is a connection, again after each new one, until the client is gone.
    pub(crate) async fn each_connection<W: Future<Output = ()>>(&self, work: impl Fn() -> W) {
        while self.connected().await.is_ok() {
            tokio::select! {
                () = work() => self.lost().await,
                () = self.lost() => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    /// Who opens a connection itself. Nothing of the session goes over one of these: what is sent
    /// with the token, or to the session's server, asks [`Keys`](super::Keys). The updater's goes to
    /// GitHub alone and says nothing of whoever asks. That of the community themes begins at
    /// open-vsx.org, follows it over `https`, and says no more than "talia" (tests of `web.rs`).
    const OPENS: [&str; 4] = [
        "http.rs",
        "store/keys.rs",
        "themes/open_vsx/web.rs",
        "updater/fetch.rs",
    ];

    #[test]
    fn who_opens_a_connection_is_known() {
        fn walk(folder: &Path, root: &Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(folder).expect("the sources") {
                let path = entry.expect("a source").path();
                if path.is_dir() {
                    walk(&path, root, found);
                    continue;
                }
                let name = path
                    .strip_prefix(root)
                    .expect("below")
                    .display()
                    .to_string();
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                let header = text.contains("AUTHORIZATION") || text.contains("\"authorization\"");
                assert!(
                    !header || name == "store/keys.rs",
                    "{name} writes the header itself"
                );
                if text.contains("transport::open(") {
                    found.push(name);
                }
            }
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        walk(&root, &root, &mut found);
        found.sort();
        assert_eq!(found, OPENS);
    }
}
