//! The few plain requests: the server's description, the exchange of a pairing code, older rows of
//! a thread. HTTP/1.1, over TLS for `https`, one connection each.

use std::time::Duration;

use http_body_util::{BodyExt as _, Full, Limited};
use hyper::body::{Body, Bytes, Incoming};
use hyper::{Method, Request, Response, StatusCode, header};
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use url::Url;
use url::form_urlencoded::Serializer;

use crate::access::{Ask, Reply};
use crate::keys::{Keys, Unanswered};
use crate::pairing::Pairing;
use crate::store::Session;
use crate::transport::{self, Trust};
use crate::wire::{Environment, HistoryPage};

/// As upstream's `CONNECTION_ESTABLISHMENT_TIMEOUT`.
const PATIENCE: Duration = Duration::from_secs(15);
/// As upstream's `THREAD_HISTORY_TIMEOUT_MS` (`threadHistoryHttp.ts`): an older page can be large
/// and the link slow.
const HISTORY_PATIENCE: Duration = Duration::from_secs(60);
/// A page of a thread can hold large command outputs.
const LARGEST_ANSWER: usize = 64 * 1024 * 1024;
/// The version of the orchestration protocol, which every client names.
pub(crate) const PROTOCOL: i64 = 2;

#[derive(Debug, thiserror::Error)]
pub enum HttpError {
    #[error("{0} cannot be reached: {1}")]
    Unreachable(String, String),
    /// The proxy of this computer is away or does not lead there: the words say which.
    #[error("{0}")]
    Proxy(String),
    /// Nothing was sent: the words say why.
    #[error("{0}")]
    NotSent(String),
    #[error("The server did not answer in time.")]
    Silent,
    /// The name that whoever answers there gives itself.
    #[error(
        "That address reaches {0}, a different machine. Add it as its own environment instead."
    )]
    OtherMachine(String),
    /// The pairing code is not good: wrong, used or too old. In the web app's words.
    #[error("The environment credential is invalid.")]
    CodeRefused,
    /// This device's proof was not taken: the words say what may help. The code is still good.
    #[error("{0}")]
    Unproven(String),
    /// The code or the session is not good any more.
    #[error("The server does not accept this sign-in any more.")]
    SignInRefused,
    /// The sign-in is good and may not do this; elsewhere it counts like a refused one.
    #[error("The server does not accept this sign-in any more.")]
    Forbidden,
    /// This device is let in without the account service for now, and what it asked for would last
    /// longer than that.
    #[error("{WITHOUT_CONNECT}")]
    WithoutConnect,
    /// Nothing encrypts the way, and what was asked for lets in whoever reads it first.
    #[error("{UNENCRYPTED}")]
    Unencrypted,
    #[error("{ACCOUNT_ONLY}")]
    AccountOnly,
    /// The same, before a pairing code was sent there.
    #[error(
        "{ACCOUNT_ONLY} The pairing code was not sent and is still good: use it at another address of \
        the machine."
    )]
    CodeKept,
    /// The same, after that.
    #[error(
        "{ACCOUNT_ONLY} The pairing code went there unencrypted and is used up: make a new one, and use \
        it at another address of the machine."
    )]
    CodeSpent,
    #[error("{ANSWERED}{0}.")]
    Status(StatusCode),
    /// It is busy or cannot, and says in words why.
    #[error("{ANSWERED}{0}: {1}")]
    Refused(StatusCode, String),
    #[error("The server's answer cannot be read: {0}")]
    Unreadable(String),
}

/// How the words begin of a server that was reached and gave something else than what was asked for.
pub(crate) const ANSWERED: &str = "The server answered with ";

/// Said of the port that a machine opens at home (`accountOnly`, talia's own).
pub(crate) const ACCOUNT_ONLY: &str = "Only the devices of this machine's Talia Connect account get in at \
    this address.";

/// A request that carries no session: the description and the exchange of a pairing code.
async fn ask(
    origin: &str,
    trust: &Trust,
    request: hyper::http::request::Builder,
    body: impl Into<Bytes>,
) -> Result<Bytes, HttpError> {
    let failed = |error: &dyn std::fmt::Display| {
        HttpError::Unreachable(origin.to_owned(), error.to_string())
    };
    let url = Url::parse(origin).map_err(|error| failed(&error))?;
    let request = request
        .header(header::HOST, url.authority())
        .header(header::USER_AGENT, crate::rpc::AGENT)
        .header("x-t3-orchestration-protocol", PROTOCOL)
        .body(Full::new(body.into()))
        .map_err(|error| failed(&error))?;
    let (status, body) = send_one(PATIENCE, origin, &url, trust, request, LARGEST_ANSWER).await?;
    read_status(status, body)
}

/// Said where a device would be paired or let in while Talia Connect is out.
pub const WITHOUT_CONNECT: &str = "Talia Connect cannot be reached, and this machine lets this \
    device in without it for now. Nothing can be paired or approved from here until Talia Connect \
    can be reached again.";

/// Said where a pairing code is asked for over the port that is open at home for the devices of the
/// account.
pub const UNENCRYPTED: &str = "This device reaches the machine over the local network, where nothing \
    encrypts a pairing code. Make it on the machine itself, or move Talia Connect to the top of the \
    machine's routes and try again.";

/// The machine's refusals of these, by their tag (`crates/talia-auth/src/answer.rs`).
fn is_refused_as(tag: &str, refusal: &[u8]) -> bool {
    let refusal: Option<serde_json::Value> = serde_json::from_slice(refusal).ok();
    refusal.is_some_and(|refusal| refusal["_tag"] == tag)
}

impl HttpError {
    /// There is no connection to `origin`.
    pub(crate) fn unopened(origin: &str, error: &std::io::Error) -> Self {
        match crate::proxy::Fault::of(error) {
            Some(fault) => Self::Proxy(fault.to_string()),
            None => Self::Unreachable(origin.to_owned(), error.to_string()),
        }
    }

    /// Nothing came from `address` in the time there was. Asked at once.
    pub(crate) fn late(address: &str, trust: &Trust) -> Self {
        let Ok(url) = Url::parse(address) else {
            return Self::Silent;
        };
        // Of the address only where it is: the rest of it may be a secret.
        let origin = url.origin().ascii_serialization();
        let why = trust.gave_up(&url);
        why.map_or(Self::Silent, |error| Self::unopened(&origin, &error))
    }
}

/// The body of an answer that says yes.
pub(crate) fn read_status(status: StatusCode, body: Bytes) -> Result<Bytes, HttpError> {
    match status {
        _ if status.is_success() => Ok(body),
        StatusCode::UNAUTHORIZED => Err(HttpError::SignInRefused),
        StatusCode::FORBIDDEN if is_refused_as("TaliaConnectOutageError", &body) => {
            Err(HttpError::WithoutConnect)
        }
        StatusCode::FORBIDDEN if is_refused_as("TaliaUnencryptedError", &body) => {
            Err(HttpError::Unencrypted)
        }
        StatusCode::FORBIDDEN if is_refused_as("TaliaAccountOnlyError", &body) => {
            Err(HttpError::AccountOnly)
        }
        StatusCode::FORBIDDEN => Err(HttpError::Forbidden),
        _ => Err(HttpError::Status(status)),
    }
}

/// A `GET` that needs no sign-in and tells nothing of whoever asks: only `agent` goes with it.
/// An answer of more than `largest` bytes is not read, and nobody is followed elsewhere.
pub(crate) async fn public(
    url: &Url,
    trust: &Trust,
    agent: &str,
    largest: usize,
) -> Result<Response<Bytes>, HttpError> {
    let at = url.as_str();
    let request = Request::builder()
        .uri(&url[url::Position::BeforePath..url::Position::AfterQuery])
        .header(header::HOST, url.authority())
        .header(header::USER_AGENT, agent)
        .header(header::ACCEPT, "application/json")
        .body(Full::new(Bytes::new()))
        .map_err(|error| HttpError::Unreachable(at.to_owned(), error.to_string()))?;
    send_whole(PATIENCE, at, url, trust, request, largest).await
}

/// The status and the body of [`send_whole`].
pub(crate) async fn send_one(
    patience: Duration,
    origin: &str,
    url: &Url,
    trust: &Trust,
    request: Request<Full<Bytes>>,
    largest: usize,
) -> Result<(StatusCode, Bytes), HttpError> {
    let answer = send_whole(patience, origin, url, trust, request, largest).await?;
    Ok((answer.status(), answer.into_body()))
}

/// One request on a connection of its own, and its whole answer.
async fn send_whole(
    patience: Duration,
    origin: &str,
    url: &Url,
    trust: &Trust,
    request: Request<Full<Bytes>>,
    largest: usize,
) -> Result<Response<Bytes>, HttpError> {
    let failed = |error: &dyn std::fmt::Display| {
        HttpError::Unreachable(origin.to_owned(), error.to_string())
    };
    let answer = async {
        let socket = transport::open(url, trust)
            .await
            .map_err(|error| HttpError::unopened(origin, &error))?;
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(socket))
            .await
            .map_err(|error| failed(&error))?;
        // Ends with the exchange.
        tokio::spawn(connection);
        let answer = sender
            .send_request(request)
            .await
            .map_err(|error| failed(&error))?;
        let (head, body) = answer.into_parts();
        let body = Limited::new(body, largest)
            .collect()
            .await
            .map_err(|error| HttpError::Unreadable(error.to_string()))?
            .to_bytes();
        Ok(Response::from_parts(head, body))
    };
    tokio::time::timeout(patience, answer)
        .await
        .map_err(|_| HttpError::late(url.as_str(), trust))?
}

fn read<T: DeserializeOwned>(body: &[u8]) -> Result<T, HttpError> {
    serde_json::from_slice(body).map_err(|error| HttpError::Unreadable(error.to_string()))
}

/// What the server is. Needs no session.
///
/// # Errors
/// When the server is not there or is no talia server.
pub async fn environment(origin: &str) -> Result<Environment, HttpError> {
    environment_trusting(origin, &Trust::default()).await
}

pub(crate) async fn environment_trusting(
    origin: &str,
    trust: &Trust,
) -> Result<Environment, HttpError> {
    let request = Request::builder().uri("/.well-known/t3/environment");
    read(&ask(origin, trust, request, String::new()).await?)
}

/// The largest picture taken from the web, and how many times it may say "over there".
const LARGEST_FOREIGN: usize = 32 * 1024 * 1024;
const MOST_HOPS: usize = 5;
const FOREIGN_PATIENCE: Duration = Duration::from_secs(30);

/// A picture on the web that an answer names. Nothing of a session or of this app's protocol goes
/// with the request: it is what a browser's `<img>` asks, without cookies.
///
/// # Errors
/// When it is not there, is too large or is not asked for in time.
pub async fn foreign(address: &str, trust: &Trust) -> Result<Vec<u8>, HttpError> {
    from_web(address, trust, LARGEST_FOREIGN, MOST_HOPS, false).await
}

/// [`foreign`] for a pull request's picture; with `kind`, one byte is asked and the answer's
/// type is returned (`makePullRequestMediaKindAtom`).
///
/// # Errors
/// As [`foreign`].
pub(crate) async fn foreign_media(
    address: &str,
    trust: &Trust,
    kind: bool,
) -> Result<Vec<u8>, HttpError> {
    from_web(address, trust, LARGEST_FOREIGN, MOST_HOPS, kind).await
}

/// The same from the server, by the path it gave, which says who may have it: no token. No
/// redirect is followed.
///
/// # Errors
/// As [`file`]; a redirect is a [`HttpError::Status`].
pub(crate) async fn served_media(
    keys: &Keys,
    path: &str,
    kind: bool,
) -> Result<Vec<u8>, HttpError> {
    let mut request = Request::builder().uri(path);
    if kind {
        request = request.header(header::RANGE, "bytes=0-0");
    }
    let asked = async {
        let answer = keys.request(request, Bytes::new(), false).await;
        let answer = answer.map_err(|_| HttpError::Silent)?;
        let status = answer.status();
        if !status.is_success() {
            return Err(HttpError::Status(status));
        }
        if kind {
            return Ok(content_type(answer.headers()));
        }
        let body = Limited::new(answer.into_body(), LARGEST_FOREIGN)
            .collect()
            .await
            .map_err(|error| HttpError::Unreadable(error.to_string()))?;
        Ok(body.to_bytes().to_vec())
    };
    tokio::time::timeout(FOREIGN_PATIENCE, asked)
        .await
        .map_err(|_| keys.late())?
}

/// Whether the server says to get a picture where the host has it: it has no login there.
pub(crate) fn moved(served: bool, error: &HttpError) -> bool {
    matches!(error, HttpError::Status(status) if served && status.is_redirection())
}

/// The type an answer names, in small letters.
fn content_type(headers: &hyper::HeaderMap) -> Vec<u8> {
    let named = headers.get(header::CONTENT_TYPE);
    let named = named.and_then(|named| named.to_str().ok()).unwrap_or("");
    named.trim().to_ascii_lowercase().into_bytes()
}

/// As the web app's `MAX_ICON_BYTES`.
const LARGEST_AGENT_ICON: usize = 512 * 1024;

/// An agent's icon of the ACP registry: from the registry's own host over TLS, not from where it
/// says to go instead, and no larger than the web app takes (`AcpRegistryIcon`).
///
/// # Errors
/// As [`foreign`], and for any other address.
pub async fn agent_icon(address: &str, trust: &Trust) -> Result<Vec<u8>, HttpError> {
    let Some(address) = crate::acp_registry::official_icon(address) else {
        return Err(HttpError::Unreadable(
            "Not an icon of the registry.".to_owned(),
        ));
    };
    from_web(&address, trust, LARGEST_AGENT_ICON, 0, false).await
}

async fn from_web(
    address: &str,
    trust: &Trust,
    largest: usize,
    hops: usize,
    kind: bool,
) -> Result<Vec<u8>, HttpError> {
    let asked = async {
        let accept = "image/*,*/*;q=0.8";
        let answer = web_answer(address, trust, accept, hops, kind).await?;
        if kind {
            return Ok(content_type(answer.headers()));
        }
        let body = Limited::new(answer.into_body(), largest)
            .collect()
            .await
            .map_err(|error| HttpError::Unreadable(error.to_string()))?;
        Ok(body.to_bytes().to_vec())
    };
    tokio::time::timeout(FOREIGN_PATIENCE, asked)
        .await
        .map_err(|_| HttpError::late(address, trust))?
}

/// A video or a sound on the web that an answer names, to be read as it comes: asked for and
/// followed as [`foreign`] does, and as large as it is.
pub(crate) async fn foreign_file(
    address: &str,
    trust: &Trust,
) -> Result<Response<Incoming>, HttpError> {
    let asked = web_answer(address, trust, "*/*", MOST_HOPS, false);
    tokio::time::timeout(FOREIGN_PATIENCE, asked)
        .await
        .map_err(|_| HttpError::late(address, trust))?
}

/// The head of an answer of the web that says yes, after at most so many `hops`; its body is still
/// to come.
async fn web_answer(
    address: &str,
    trust: &Trust,
    accept: &str,
    hops: usize,
    kind: bool,
) -> Result<Response<Incoming>, HttpError> {
    let mut url = Url::parse(address)
        .map_err(|error| HttpError::Unreachable("The address".to_owned(), error.to_string()))?;
    for _ in 0..=hops {
        let origin = url.origin().ascii_serialization();
        let failed = |error: &dyn std::fmt::Display| {
            HttpError::Unreachable(origin.clone(), error.to_string())
        };
        let path = &url[url::Position::BeforePath..url::Position::AfterQuery];
        let mut request = Request::builder()
            .uri(path)
            .header(header::HOST, url.authority())
            .header(header::USER_AGENT, crate::rpc::AGENT)
            .header(header::ACCEPT, accept);
        if kind {
            request = request.header(header::RANGE, "bytes=0-0");
        }
        let request = request
            .body(Full::new(Bytes::new()))
            .map_err(|error| failed(&error))?;
        // A name and password in the address are not sent.
        let socket = transport::open(&url, trust)
            .await
            .map_err(|error| HttpError::unopened(&origin, &error))?;
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(socket))
            .await
            .map_err(|error| failed(&error))?;
        tokio::spawn(connection);
        let answer = sender
            .send_request(request)
            .await
            .map_err(|error| failed(&error))?;
        let status = answer.status();
        if status.is_redirection() {
            let to = answer.headers().get(header::LOCATION);
            let to = to.and_then(|to| to.to_str().ok());
            url = to
                .and_then(|to| url.join(to).ok())
                .ok_or(HttpError::Status(status))?;
            continue;
        }
        if !status.is_success() {
            return Err(HttpError::Status(status));
        }
        return Ok(answer);
    }
    Err(HttpError::Unreadable("Too many redirects.".to_owned()))
}

/// A file of the server's by the path it gave for it, which says who may have it: no token.
pub(crate) async fn file(keys: &Keys, path: &str) -> Result<Vec<u8>, HttpError> {
    file_up_to(keys, path, LARGEST_ANSWER).await
}

/// [`file`] with a limit of its own.
pub(crate) async fn file_up_to(
    keys: &Keys,
    path: &str,
    largest: usize,
) -> Result<Vec<u8>, HttpError> {
    let request = Request::builder().uri(path);
    let answer = tokio::time::timeout(PATIENCE, keys.request(request, Bytes::new(), false))
        .await
        .map_err(|_| keys.late())?
        .map_err(|error| match error {
            Unanswered::NotSent(why) => HttpError::NotSent(why),
            Unanswered::Lost(why) => HttpError::Unreachable(keys.origin(), why),
        })?;
    let status = answer.status();
    let body = as_long_as_it_comes(answer.into_body(), PATIENCE, largest).await?;
    Ok(read_status(status, body)?.to_vec())
}

/// All of a body, however long that takes over a slow line, as in a browser: it is given up only when
/// nothing of it has come for `quiet`. With a limit for the whole, large pictures that came side by
/// side were thrown away unfinished and got again from their beginning.
async fn as_long_as_it_comes<B>(
    body: B,
    quiet: Duration,
    largest: usize,
) -> Result<Bytes, HttpError>
where
    B: Body<Data = Bytes> + Unpin,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let mut body = Limited::new(body, largest);
    let mut all = Vec::new();
    loop {
        let piece = tokio::time::timeout(quiet, body.frame()).await;
        let Some(piece) = piece.map_err(|_| HttpError::Silent)? else {
            return Ok(all.into());
        };
        let piece = piece.map_err(|error| HttpError::Unreadable(error.to_string()))?;
        if let Some(piece) = piece.data_ref() {
            all.extend_from_slice(piece);
        }
    }
}

/// What the server answers to this session.
///
/// # Errors
/// As [`file`].
pub(crate) async fn own_file(keys: &Keys, path: &str) -> Result<Vec<u8>, HttpError> {
    let request = Request::builder().uri(path);
    // A whole thread, which the web app waits a minute for.
    let transcript = path.ends_with("/transcript");
    let patience = if transcript {
        HISTORY_PATIENCE
    } else {
        PATIENCE
    };
    let (status, body) = keys.transfer(patience, request, Bytes::new(), true).await?;
    let too_large = |body: &Bytes| {
        let said = serde_json::from_slice::<serde_json::Value>(body);
        said.is_ok_and(|said| said["reason"] == crate::thread_file::TOO_LARGE)
    };
    if transcript && status == StatusCode::BAD_REQUEST && too_large(&body) {
        let reason = crate::thread_file::TOO_LARGE.to_owned();
        return Err(HttpError::Refused(status, reason));
    }
    Ok(read_status(status, body)?.to_vec())
}

/// A request of the server's API with this session: a `GET`, or a `POST` of a JSON body.
pub(crate) async fn own_json(
    keys: &Keys,
    path: &str,
    body: Option<serde_json::Value>,
) -> Result<Bytes, HttpError> {
    let (status, body) = own_answer(keys, path, body).await?;
    read_status(status, body)
}

/// The same with the answer as it is, whatever its status: a refusal says there why.
pub(crate) async fn own_answer(
    keys: &Keys,
    path: &str,
    body: Option<serde_json::Value>,
) -> Result<(StatusCode, Bytes), HttpError> {
    let request = Request::builder().uri(path);
    let (request, body) = match body {
        Some(body) => (
            request
                .method(Method::POST)
                .header(header::CONTENT_TYPE, "application/json"),
            body.to_string(),
        ),
        None => (request, String::new()),
    };
    // With the length even of nothing: a `POST` without one is waited for.
    let request = request.header(header::CONTENT_LENGTH, body.len());
    keys.transfer(PATIENCE, request, body.into(), true).await
}

/// As long as a large attachment may take over a slow link.
const UPLOAD_PATIENCE: Duration = Duration::from_secs(10 * 60);

/// Sends a file to the path the server gave for it, which carries what allows that.
pub(crate) async fn send_file(
    keys: &Keys,
    path: &str,
    mime: &str,
    bytes: &[u8],
) -> Result<(), HttpError> {
    let request = Request::builder()
        .method(Method::POST)
        .uri(path)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_LENGTH, bytes.len());
    let body = Bytes::copy_from_slice(bytes);
    let (status, answer) = keys.transfer(UPLOAD_PATIENCE, request, body, false).await?;
    read_status(status, answer)?;
    Ok(())
}

#[derive(Deserialize)]
struct Token {
    access_token: String,
}

/// Exchanges the code of a pairing link for a session (RFC 8693), which lasts 30 days.
///
/// # Errors
/// When the server is not there, or the code was used or is too old.
pub async fn pair(pairing: &Pairing) -> Result<Session, HttpError> {
    exchange(pairing, &Trust::default(), None).await
}

/// [`pair`] with a certificate of a test's own.
///
/// # Errors
/// As [`pair`].
#[cfg(feature = "testing")]
pub async fn pair_trusting(pairing: &Pairing, trust: &Trust) -> Result<Session, HttpError> {
    exchange(pairing, trust, None).await
}

async fn exchange(
    pairing: &Pairing,
    trust: &Trust,
    expected: Option<&str>,
) -> Result<Session, HttpError> {
    let environment = environment_expecting(pairing, trust, expected).await?;
    redeem(pairing, trust, environment).await
}

/// Who is there. Where that is not the `expected` one it is an error.
pub(crate) async fn environment_expecting(
    pairing: &Pairing,
    trust: &Trust,
    expected: Option<&str>,
) -> Result<Environment, HttpError> {
    let environment = environment_trusting(&pairing.origin, trust).await?;
    if environment.account_only {
        return Err(HttpError::CodeKept);
    }
    // The code is not given to a server that is not the one it is for.
    if expected.is_some_and(|expected| expected != environment.environment_id) {
        return Err(HttpError::OtherMachine(crate::one_line(&environment.label)));
    }
    Ok(environment)
}

/// Why no session was given for a code.
pub(crate) fn of_a_code(error: HttpError) -> HttpError {
    match error {
        HttpError::SignInRefused => HttpError::CodeRefused,
        HttpError::AccountOnly => HttpError::CodeSpent,
        other => other,
    }
}

/// What a server is sent for a session, with what lets this device in once.
pub(crate) fn redeeming(code: &str) -> [(&'static str, &str); 6] {
    [
        (
            "grant_type",
            "urn:ietf:params:oauth:grant-type:token-exchange",
        ),
        ("subject_token", code),
        (
            "subject_token_type",
            "urn:t3:params:oauth:token-type:environment-bootstrap",
        ),
        (
            "requested_token_type",
            "urn:ietf:params:oauth:token-type:access_token",
        ),
        ("client_label", "talia desktop"),
        ("client_device_type", "desktop"),
    ]
}

/// A session that is good for whoever has its token, at the server that has just said it is
/// `environment`.
pub(crate) async fn redeem(
    pairing: &Pairing,
    trust: &Trust,
    environment: Environment,
) -> Result<Session, HttpError> {
    let body = Serializer::new(String::new())
        .extend_pairs(redeeming(&pairing.code))
        .finish();
    let request = Request::builder()
        .method(Method::POST)
        .uri("/oauth/token")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
    let answer = ask(&pairing.origin, trust, request, body).await;
    // Here there is no sign-in yet: it is the code that was turned down.
    let answer = answer.map_err(of_a_code)?;
    let token: Token = read(&answer)?;
    Ok(Session {
        origin: pairing.origin.clone(),
        environment_id: environment.environment_id,
        label: environment.label,
        token: token.access_token.into(),
    })
}

/// Which session this is on the server, by its id, and what it may do.
///
/// # Errors
/// When the server is not there, or does not accept the session any more.
pub async fn own_session(session: &Session) -> Result<(String, Vec<String>), HttpError> {
    let keys = Keys::of(session.clone());
    let answer = own_json(&keys, Ask::Own.path(), None).await?;
    let answer: serde_json::Value = read(&answer)?;
    match Ask::Own.read(&answer) {
        Some(Reply::Own {
            session_id, scopes, ..
        }) => Ok((session_id, scopes)),
        // It tells whoever has no session that there is none, with a yes.
        _ => Err(HttpError::SignInRefused),
    }
}

/// [`pair`] for a caller without a runtime. Waits for the server: not for the thread that draws.
///
/// # Errors
/// As [`pair`], and when the system gives no runtime.
pub fn pair_blocking(pairing: &Pairing) -> Result<Session, HttpError> {
    blocking(pairing, None)
}

/// [`pair_blocking`] with one machine only: whoever else answers at the address gets no code.
///
/// # Errors
/// As [`pair_blocking`], and when the server there is another one.
pub fn pair_blocking_expecting(pairing: &Pairing, machine: &str) -> Result<Session, HttpError> {
    blocking(pairing, Some(machine))
}

fn blocking(pairing: &Pairing, expected: Option<&str>) -> Result<Session, HttpError> {
    waits_for(pairing, exchange(pairing, &Trust::default(), expected))
}

/// Pairs on a runtime of its own.
pub(crate) fn waits_for(
    pairing: &Pairing,
    paired: impl Future<Output = Result<Session, HttpError>>,
) -> Result<Session, HttpError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let runtime = runtime
        .map_err(|error| HttpError::Unreachable(pairing.origin.clone(), error.to_string()))?;
    let session = runtime.block_on(paired);
    // Dropping the runtime would wait for a name lookup that is still under way.
    runtime.shutdown_background();
    session
}

/// The rows of a thread before a cursor, in the short form in which the thread itself is asked for
/// (`client::opened::subscription`). A server that does not know it sends them whole.
pub(crate) async fn history(
    keys: &Keys,
    thread: &str,
    cursor: &str,
) -> Result<HistoryPage, HttpError> {
    let origin = keys.origin();
    let mut url = Url::parse(&origin)
        .map_err(|error| HttpError::Unreachable(origin.clone(), error.to_string()))?;
    if let Ok(mut path) = url.path_segments_mut() {
        path.clear()
            .extend(["api", "orchestration", "threads", thread, "history"]);
    }
    let query = Serializer::new(String::new())
        .append_pair("cursor", cursor)
        .append_pair("compactItemBodies", "1")
        .finish();
    let request = Request::builder().uri(format!("{}?{query}", url.path()));
    let answer = keys.transfer(HISTORY_PATIENCE, request, Bytes::new(), true);
    let (status, body) = answer.await?;
    read(&read_status(status, body)?)
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader, Write as _};

    use super::*;

    /// A stand-in for a host: gives `answer` to one request.
    fn serve(answer: Vec<u8>) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            for line in BufReader::new(&socket).lines() {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            // Whoever reads may stop early.
            let _ = socket.write_all(&answer);
        });
        format!("http://{address}/a.svg")
    }

    #[tokio::test]
    async fn a_page_of_earlier_messages_is_asked_for_in_the_short_form() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let served = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let read = BufReader::new(socket.try_clone().unwrap());
            let mut lines = read.lines().map(Result::unwrap);
            loop {
                let request = lines.by_ref().take_while(|line| !line.is_empty());
                let asked: Vec<String> = request.collect();
                // The server says first who it is, before it is given the token.
                let first = asked[0].contains("/.well-known/");
                let answer = match first {
                    true => r#"{"environmentId":"desk","label":"Desk"}"#,
                    // A server that does not know the form sends the page whole.
                    false => r#"{"items":[],"nextCursor":null,"hasMoreHistory":false}"#,
                };
                let answer = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\n\r\n{answer}",
                    answer.len()
                );
                socket.write_all(answer.as_bytes()).unwrap();
                if !first {
                    return asked[0].clone();
                }
            }
        });
        let session = Session {
            origin,
            environment_id: "desk".to_owned(),
            label: String::new(),
            token: "".into(),
        };
        let page = history(&Keys::of(session), "t 1", "c+1").await.unwrap();
        assert!(page.items.is_empty());
        assert_eq!(
            served.join().unwrap(),
            "GET /api/orchestration/threads/t%201/history?cursor=c%2B1&compactItemBodies=1 HTTP/1.1"
        );
    }

    /// A body of `pieces` of one byte, each `every` after the one before.
    struct Slow {
        pieces: usize,
        every: Duration,
        next: std::pin::Pin<Box<tokio::time::Sleep>>,
    }

    impl Slow {
        fn new(pieces: usize, every: Duration) -> Self {
            Self {
                pieces,
                every,
                next: Box::pin(tokio::time::sleep(every)),
            }
        }
    }

    impl Body for Slow {
        type Data = Bytes;
        type Error = std::io::Error;

        fn poll_frame(
            mut self: std::pin::Pin<&mut Self>,
            context: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Result<hyper::body::Frame<Bytes>, Self::Error>>> {
            if self.pieces == 0 {
                return std::task::Poll::Ready(None);
            }
            std::task::ready!(self.next.as_mut().poll(context));
            self.pieces -= 1;
            self.next = Box::pin(tokio::time::sleep(self.every));
            let piece = hyper::body::Frame::data(Bytes::from_static(b"x"));
            std::task::Poll::Ready(Some(Ok(piece)))
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_file_may_take_long_and_only_a_silent_server_is_given_up() {
        // Ten times as long as the server may be silent.
        let slow = Slow::new(20, PATIENCE / 2);
        let got = as_long_as_it_comes(slow, PATIENCE, LARGEST_ANSWER)
            .await
            .unwrap();
        assert_eq!(got.len(), 20);
        let silent = Slow::new(1, PATIENCE * 2);
        let got = as_long_as_it_comes(silent, PATIENCE, LARGEST_ANSWER).await;
        assert!(matches!(got, Err(HttpError::Silent)));
    }

    /// A host that says `answer`, and the request's head as it was asked.
    fn heard(answer: &'static str) -> (String, std::sync::mpsc::Receiver<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (tell, told) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let lines = BufReader::new(&socket).lines().map(Result::unwrap);
            let head: Vec<String> = lines.take_while(|line| !line.is_empty()).collect();
            tell.send(head.join("\n").to_ascii_lowercase()).unwrap();
            let _ = socket.write_all(answer.as_bytes());
        });
        (format!("http://{address}/a"), told)
    }

    #[tokio::test]
    async fn pull_media_a_type_is_asked_by_one_byte_and_failures_are_told() {
        let trust = Trust::default();
        let (address, told) = heard(
            "HTTP/1.1 206 Partial Content\r\ncontent-type: Video/MP4\r\ncontent-length: 1\r\n\r\nx",
        );
        let got = foreign_media(&address, &trust, true).await.unwrap();
        assert_eq!(got, b"video/mp4");
        let asked = told.recv().unwrap();
        assert!(asked.contains("\nrange: bytes=0-0"), "{asked}");
        assert!(!asked.contains("\nauthorization:"), "{asked}");
        let (address, told) = heard("HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\n\r\n");
        let got = foreign_media(&address, &trust, false).await.unwrap_err();
        assert!(
            matches!(got, HttpError::Status(status) if status == 502),
            "{got}"
        );
        assert!(!told.recv().unwrap().contains("range:"));
        assert!(!moved(true, &got));
        let found = HttpError::Status(hyper::StatusCode::FOUND);
        assert!(moved(true, &found));
        // An address of the web that only sends on is no word of the server's.
        assert!(!moved(false, &found));
    }

    #[tokio::test]
    async fn an_agents_icon_is_taken_from_nowhere_else_and_only_small() {
        let trust = Trust::default();
        for other in [
            "http://cdn.agentclientprotocol.com/a.svg",
            "https://cdn.agentclientprotocol.com.example.com/a.svg",
            "https://127.0.0.1/a.svg",
        ] {
            let got = agent_icon(other, &trust).await;
            assert!(matches!(got, Err(HttpError::Unreadable(_))), "{other}");
        }
        // One that says "over there" is not followed where no hop is taken.
        let moved = "HTTP/1.1 302 Found\r\nlocation: /b.svg\r\ncontent-length: 0\r\n\r\n";
        let got = from_web(&serve(moved.into()), &trust, LARGEST_AGENT_ICON, 0, false).await;
        assert!(got.is_err());
        for (size, taken) in [(LARGEST_AGENT_ICON, true), (LARGEST_AGENT_ICON + 1, false)] {
            let head = format!("HTTP/1.1 200 OK\r\ncontent-length: {size}\r\n\r\n");
            let answer = [head.into_bytes(), vec![b'a'; size]].concat();
            let got = from_web(&serve(answer), &trust, LARGEST_AGENT_ICON, 0, false).await;
            assert_eq!(got.is_ok(), taken, "{size}");
        }
    }
}
