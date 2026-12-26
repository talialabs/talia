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
//!
//! A machine of a Talia Connect account ([`Machine`]) is one more kind of session ([`Way`]): its
//! token is had from the account when it is needed and is bound to this device's key, so each
//! request also carries a proof made for it alone. Who asks for something is not concerned: files,
//! uploads, pictures and streams go over either kind.

use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt as _, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::client::conn::http1::SendRequest;
use hyper::header::{self, HeaderMap, HeaderValue};
use hyper::http::request::Builder;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use tokio::sync::watch;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;
use url::Url;

use crate::client::NOT_CONNECTED;
use crate::connect::{Kind, Machine, Pass, Refusal};
use crate::connection::WayOut;
use crate::http::{HttpError, PROTOCOL};
use crate::rpc::socket_url;
use crate::store::Session;
use crate::transport::{self, Trust};
use crate::wire::{Capabilities, Environment};

/// Said when something else answers at the saved address.
pub(crate) const OTHER_SERVER: &str = "Another server answers at this address now.";

/// Said when a machine does not take the session the account gave.
const NOT_TAKEN: &str = "The machine does not accept this device's Talia Connect session.";

/// The client's side: it holds the session and says when the connection is up.
pub(crate) struct Gate {
    keys: Keys,
    up: watch::Sender<bool>,
}

impl Gate {
    pub(crate) fn new(session: Session, trust: Trust) -> Self {
        Self::by(Way::Paired(Arc::new(session)), trust)
    }

    /// Over the person's account.
    pub(crate) fn over_connect(machine: Machine, trust: Trust) -> Self {
        Self::by(Way::Connect(machine), trust)
    }

    fn by(way: Way, trust: Trust) -> Self {
        let (up, seen) = watch::channel(false);
        let keys = Keys {
            way,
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
            // Before the time for the socket begins: it may take a word of the account service.
            let pass = keys.pass().await?;
            let address = socket_url(pass.origin());
            let opening = keys.upgrade(&address, true, Some(PROTOCOL));
            let opened = tokio::time::timeout(SOCKET_OPEN_TIMEOUT, opening)
                .await
                .unwrap_or_else(|_| Err(Unopened::Failed("The server did not answer.".to_owned())));
            let Way::Connect(machine) = &keys.way else {
                return opened;
            };
            opened.map_err(|why| {
                // The machine may have another address by now, which the next try asks for.
                let Opens::Connect(pass) = &pass else {
                    return why;
                };
                machine.drop_pass(pass);
                // Pairing it anew is not the way out.
                match why {
                    Unopened::SignIn => Unopened::Blocked(NOT_TAKEN.to_owned(), WayOut::None),
                    Unopened::OtherServer if machine.is_new(pass) => {
                        Unopened::Blocked(OTHER_SERVER.to_owned(), WayOut::None)
                    }
                    Unopened::OtherServer => Unopened::Failed(OTHER_SERVER.to_owned()),
                    why => why,
                }
            })
        }
    }

    /// Keeps the session good while the connection is up. Dropped, it stops.
    pub(crate) fn keep_fresh(&self) -> Fresh {
        let Way::Connect(machine) = &self.keys.way else {
            return Fresh(None);
        };
        let machine = machine.clone();
        let task = tokio::spawn(async move { machine.keep_fresh().await });
        Fresh(Some(task))
    }

    /// See [`Keys::over`].
    pub(crate) async fn over(&self) {
        self.keys.over().await;
    }
}

/// See [`Gate::keep_fresh`].
pub(crate) struct Fresh(Option<tokio::task::JoinHandle<()>>);

impl Drop for Fresh {
    fn drop(&mut self) {
        if let Some(task) = &self.0 {
            task.abort();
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
    /// The port that the tunnel names is the server's own.
    OwnPort,
    /// The server's tunnel is switched off.
    TunnelOff,
    /// Trying again would fail again: why, in words, and what helps.
    Blocked(String, WayOut),
    /// Its owner has to approve this device: what to do, in words.
    Unapproved(String),
}

impl From<Refusal> for Unopened {
    fn from(refusal: Refusal) -> Self {
        match refusal.kind() {
            Kind::Later => Self::Failed(refusal.to_string()),
            Kind::Blocked => Self::Blocked(refusal.to_string(), WayOut::None),
            Kind::SignedOut => Self::Blocked(refusal.to_string(), WayOut::SignIn),
            Kind::Unlinked => Self::Blocked(refusal.to_string(), WayOut::Link),
            Kind::Unapproved => Self::Unapproved(refusal.to_string()),
        }
    }
}

impl Unopened {
    pub(crate) fn words(self) -> String {
        match self {
            Self::Failed(why) | Self::Blocked(why, _) | Self::Unapproved(why) => why,
            Self::SignIn => "The server does not accept this sign-in any more.".to_owned(),
            Self::OtherServer => OTHER_SERVER.to_owned(),
            Self::OtherVersion => "This server speaks another version.".to_owned(),
            Self::NothingThere => "Nothing listens on that port there.".to_owned(),
            Self::OwnPort => "That port is the server's own.".to_owned(),
            Self::TunnelOff => "The preview tunnel is switched off there.".to_owned(),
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

/// Set by the server's tunnel when it reached the port and nothing listens, and for its own port.
const PORT_REFUSED: &str = "x-t3-tunnel-port-refused";
const TUNNEL_DISABLED: &str = "x-t3-tunnel-disabled";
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

/// Which kind of session it is.
#[derive(Clone)]
enum Way {
    /// A token that pairing gave.
    Paired(Arc<Session>),
    /// Whatever the account gives for its machine now.
    Connect(Machine),
}

/// A header that nothing logs.
fn secret(text: &str) -> Result<HeaderValue, String> {
    let value = HeaderValue::from_str(text);
    let mut value = value.map_err(|_| "The session cannot be sent.".to_owned())?;
    value.set_sensitive(true);
    Ok(value)
}

/// The session as it is good for one request.
enum Opens {
    Paired(Arc<Session>),
    Connect(Pass),
}

impl Opens {
    fn origin(&self) -> &str {
        match self {
            Self::Paired(session) => &session.origin,
            Self::Connect(pass) => &pass.origin,
        }
    }

    /// Signs a request to `path` of this session's address.
    fn sign(&self, headers: &mut HeaderMap, method: &Method, path: &str) -> Result<(), String> {
        let token = match self {
            Self::Paired(session) => format!("Bearer {}", session.token.0),
            Self::Connect(pass) => {
                let token = &pass.token.0;
                let proof = pass.prove(method.as_str(), path, token);
                headers.insert("dpop", secret(&proof.map_err(|bad| bad.to_string())?)?);
                format!("DPoP {token}")
            }
        };
        headers.insert(header::AUTHORIZATION, secret(&token)?);
        Ok(())
    }

    /// Proves a ticket in `path`: one that a session bound to a key was given is bound as well.
    fn prove_ticket(&self, headers: &mut HeaderMap, path: &str) -> Result<(), String> {
        let Self::Connect(pass) = self else {
            return Ok(());
        };
        let query = path.split_once('?').map_or("", |(_, query)| query);
        let mut pairs = url::form_urlencoded::parse(query.as_bytes());
        if let Some((_, ticket)) = pairs.find(|(name, _)| name == "wsTicket") {
            let proof = pass.prove("GET", path, &ticket);
            headers.insert("dpop", secret(&proof.map_err(|bad| bad.to_string())?)?);
        }
        Ok(())
    }
}

/// What a task beside the client's connection has of the session.
#[derive(Clone)]
pub(crate) struct Keys {
    way: Way,
    trust: Trust,
    up: watch::Receiver<bool>,
}

impl Keys {
    /// Which certificates are believed. It holds nothing secret.
    pub(crate) fn trust(&self) -> &Trust {
        &self.trust
    }

    /// The address, which is no secret.
    pub(crate) fn origin(&self) -> String {
        match &self.way {
            Way::Paired(session) => session.origin.clone(),
            Way::Connect(machine) => machine.origin(),
        }
    }

    /// Which server it is. No secret either.
    pub(crate) fn environment_id(&self) -> &str {
        match &self.way {
            Way::Paired(session) => &session.environment_id,
            Way::Connect(machine) => machine.environment_id(),
        }
    }

    /// The session as it is good now.
    async fn pass(&self) -> Result<Opens, Unopened> {
        match &self.way {
            Way::Paired(session) => Ok(Opens::Paired(Arc::clone(session))),
            Way::Connect(machine) => Ok(Opens::Connect(machine.pass().await?)),
        }
    }

    /// Another session after the server turned this one down. None where there is no other: then
    /// the refusal stands.
    async fn another(&self, refused: &Opens) -> Option<Result<Opens, Unopened>> {
        let (Way::Connect(machine), Opens::Connect(pass)) = (&self.way, refused) else {
            return None;
        };
        let another = machine.another(pass).await?;
        Some(another.map(Opens::Connect).map_err(Unopened::from))
    }

    fn up(&self) -> Result<(), String> {
        if *self.up.borrow() {
            Ok(())
        } else {
            Err(NOT_CONNECTED.to_owned())
        }
    }

    /// A new connection on which the server has just said that it is the one of this session.
    async fn checked(
        &self,
        origin: &str,
    ) -> Result<(SendRequest<Full<Bytes>>, Environment), Unopened> {
        let failed = |error: &dyn std::fmt::Display| {
            let error = HttpError::Unreachable(origin.to_owned(), error.to_string());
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
            if environment.environment_id != self.environment_id() {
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
        origin: &str,
        mut request: Request<Full<Bytes>>,
        version: Option<i64>,
        while_up: bool,
    ) -> Result<(Response<Incoming>, Environment), Unsent> {
        for _ in 0..TRIES {
            if while_up {
                self.up().map_err(Unsent::Words)?;
            }
            let (mut sender, environment) = self.checked(origin).await.map_err(Unsent::Unopened)?;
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
        // Before a session is asked for.
        self.up().map_err(Unanswered::NotSent)?;
        let mut request = request
            .body(Full::new(body))
            .map_err(|error| Unanswered::NotSent(error.to_string()))?;
        let mut pass = self.pass().await;
        let mut again = matches!(self.way, Way::Connect(_)) && signed;
        loop {
            let opens = pass.map_err(|why| Unanswered::NotSent(why.words()))?;
            self.address(&opens, &mut request, signed)?;
            // Kept only where there may be another session to send it with, once.
            let kept = std::mem::take(&mut again).then(|| request.clone());
            let answer = match self.on_checked(opens.origin(), request, None, true).await {
                Ok((answer, _)) => answer,
                Err(Unsent::Words(why)) => return Err(Unanswered::NotSent(why)),
                Err(Unsent::Unopened(why)) => return Err(Unanswered::NotSent(why.words())),
                Err(Unsent::Lost(why)) => return Err(Unanswered::Lost(why)),
            };
            let Some(same) = kept.filter(|_| answer.status() == StatusCode::UNAUTHORIZED) else {
                return Ok(answer);
            };
            // Turned down before anything was done.
            let Some(Ok(another)) = self.another(&opens).await else {
                return Ok(answer);
            };
            (pass, request) = (Ok(another), same);
        }
    }

    /// Writes on a request where it goes and who sends it.
    fn address(
        &self,
        opens: &Opens,
        request: &mut Request<Full<Bytes>>,
        signed: bool,
    ) -> Result<(), Unanswered> {
        let origin = opens.origin();
        let not_sent = |error: &dyn std::fmt::Display| {
            let error = HttpError::Unreachable(origin.to_owned(), error.to_string());
            Unanswered::NotSent(error.to_string())
        };
        let url = Url::parse(origin).map_err(|error| not_sent(&error))?;
        let host = url.authority().parse().map_err(|error| not_sent(&error))?;
        let (method, path) = (request.method().clone(), request.uri().to_string());
        let headers = request.headers_mut();
        headers.insert(header::HOST, host);
        headers.insert(
            header::USER_AGENT,
            HeaderValue::from_static(crate::rpc::AGENT),
        );
        headers.insert("x-t3-orchestration-protocol", HeaderValue::from(PROTOCOL));
        if signed {
            let signing = opens.sign(headers, &method, &path);
            signing.map_err(|error| not_sent(&error))?;
        }
        Ok(())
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
                Unanswered::Lost(why) => HttpError::Unreachable(self.origin(), why),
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
        let address = format!("{}{path}", self.origin().replacen("http", "ws", 1));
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
        let key = parts.headers.get(header::SEC_WEBSOCKET_KEY);
        let accept = derive_accept_key(key.map_or(&[][..], HeaderValue::as_bytes));
        let path = parts.uri.to_string();
        let request = Request::from_parts(parts, Full::<Bytes>::default());
        let mut opens = self.pass().await?;
        let mut again = signed;
        let (mut answer, environment) = loop {
            let mut request = request.clone();
            let headers = request.headers_mut();
            // The session may have another address than when `address` was written.
            let host = Url::parse(opens.origin()).map_err(|error| failed(&error))?;
            let host = host.authority().parse().map_err(|error| failed(&error))?;
            headers.insert(header::HOST, host);
            let signing = if signed {
                opens.sign(headers, &Method::GET, &path)
            } else {
                opens.prove_ticket(headers, &path)
            };
            signing.map_err(Unopened::Failed)?;
            let origin = opens.origin();
            let answered = self.on_checked(origin, request, version, while_up).await;
            let (answer, environment) = answered.map_err(|error| match error {
                Unsent::Words(why) | Unsent::Lost(why) => Unopened::Failed(why),
                Unsent::Unopened(why) => why,
            })?;
            if answer.status() == StatusCode::UNAUTHORIZED
                && std::mem::take(&mut again)
                && let Some(another) = self.another(&opens).await
            {
                opens = another?;
                continue;
            }
            break (answer, environment);
        };
        let says = |name| answer.headers().contains_key(name);
        match answer.status() {
            StatusCode::SWITCHING_PROTOCOLS => {}
            StatusCode::FORBIDDEN if says(TUNNEL_DISABLED) => return Err(Unopened::TunnelOff),
            StatusCode::FORBIDDEN if says(PORT_REFUSED) => return Err(Unopened::OwnPort),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return Err(Unopened::SignIn),
            _ if says(PORT_REFUSED) => return Err(Unopened::NothingThere),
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
        self.up().is_ok() && self.checked(&self.origin()).await.is_ok()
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

    /// Waits until what the session came from is over: the person has signed out of the account.
    /// Never, for a server that was paired.
    pub(crate) async fn over(&self) {
        match &self.way {
            Way::Paired(_) => std::future::pending().await,
            Way::Connect(machine) => machine.over().await,
        }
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

    /// Who may name the header that opens something. `connect/web.rs` asks the account service with
    /// the account's own token, and opens no connection itself. The stand-in is a server of the
    /// tests, which reads it.
    const NAMES_IT: [&str; 3] = [
        "connect/tests/stand_in.rs",
        "connect/web.rs",
        "store/keys.rs",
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
                    !header || NAMES_IT.contains(&name.as_str()),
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
