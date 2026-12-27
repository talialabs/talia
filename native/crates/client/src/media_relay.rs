//! A video or a sound of the server's, for the system's own player. That player asks for the parts
//! it wants by itself, and knows neither the session nor which server is the right one. So it is
//! given an address on this machine; what it asks there is asked of the checked server
//! ([`Keys::request`]) and passed on as it comes, a range as a range. Nothing is kept, and what the
//! player gives up is given up at the server too. A player that reads on while it stands still is
//! held back ([`Relay::hold`]): the line belongs to what is looked at.
//!
//! An address holds 128 random bits and names one file. It works until the client is gone, and no
//! longer than the server's own signature on the file does.
//!
//! The system's web engine gets an HTML file the same way, and with it what lies beside the file and
//! below ([`Relay::page`]): the server's token names that folder, and nothing else of the server can
//! be asked for through such an address. The page is given no session either.
//!
//! The document of an MCP app comes the same way, alone: nothing lies beside it.

use std::collections::VecDeque;
use std::convert::Infallible;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures_util::stream;
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt as _, Empty, StreamBody};
use hyper::body::Bytes;
use hyper::header::{self, HeaderName, HeaderValue};
use hyper::service::service_fn;
use hyper::{HeaderMap, Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::file_tools;
use crate::http::HttpError;
use crate::keys::{Keys, Unanswered};
use crate::pictures;

/// The files that can be asked for. Past it the oldest is forgotten, and asked for anew when it is
/// played.
const MOST: usize = 256;
/// How long the server may take to say what the file is.
const PATIENCE: Duration = Duration::from_secs(30);

/// What an answer still brings once its player is held back: the picture of the place it stands at,
/// where somebody moves it to another one too.
const WHILE_HELD: u64 = 1024 * 1024;

const ASKED: [HeaderName; 3] = [header::RANGE, header::IF_RANGE, header::IF_NONE_MATCH];
const TOLD: [HeaderName; 5] = [
    header::CONTENT_LENGTH,
    header::CONTENT_RANGE,
    header::ACCEPT_RANGES,
    header::ETAG,
    header::LAST_MODIFIED,
];
/// And of a page and its files. Not the server's policy, which takes a page's origin away so that
/// it cannot reach the web app it is shown in: here it is in an engine of its own, and without an
/// origin it would get neither its modules nor its data.
const TOLD_OF_PAGE: [HeaderName; 4] = [
    header::CONTENT_TYPE,
    header::CACHE_CONTROL,
    header::X_CONTENT_TYPE_OPTIONS,
    header::VARY,
];

/// What the document of an MCP app is called.
const APP: &str = "app.html";
/// What the frame of the web app allows one (`McpAppFrame`): so it has an origin of its own here
/// too, and is no one to this address or to another app.
const APP_POLICY: &str = "sandbox allow-scripts allow-forms";

type Body = BoxBody<Bytes, hyper::Error>;

/// Where a file is played from, and how many bytes it has where the server says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Played {
    pub address: String,
    pub size: Option<u64>,
}

impl Played {
    /// Out of the bytes that answer [`Source::Played`](crate::attached::Source::Played).
    #[must_use]
    pub fn read(bytes: &[u8]) -> Option<Self> {
        serde_json::from_slice(bytes).ok()
    }
}

/// One file: what its address holds, and the server's path for it.
struct Shared {
    secret: String,
    path: String,
    kind: Kind,
    held: watch::Sender<bool>,
}

#[derive(Clone, Copy)]
enum Kind {
    /// One file of this type.
    File(&'static str),
    /// A page, with what lies in its folder.
    Page,
    /// The document of an MCP app.
    App,
}

#[derive(Default)]
struct Open {
    /// This machine's port and what listens there, from the first file on.
    at: Option<(u16, JoinHandle<()>)>,
    files: Arc<Mutex<VecDeque<Shared>>>,
}

/// Of one client. The door is shut when it is dropped.
#[derive(Default)]
pub(crate) struct Relay(Mutex<Open>);

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Drop for Relay {
    fn drop(&mut self) {
        if let Some((_, listens)) = &lock(&self.0).at {
            listens.abort();
        }
    }
}

impl Relay {
    /// An address for the file at the server's `path`, once the server has said that it is there.
    pub(crate) async fn open(&self, keys: &Keys, path: &str) -> Result<Played, HttpError> {
        let (ending, kind) = kind_of(path);
        // With its ending: a player also goes by that.
        self.put(keys, path, &format!("file{ending}"), Kind::File(kind), None)
            .await
    }

    /// An address for the HTML file at the server's `path`, once the server has said that it is
    /// there. What the page asks for by an address in its folder is got from there. An address `at`
    /// that this gave before for the same file goes on, with the server's new path behind it.
    pub(crate) async fn page(
        &self,
        keys: &Keys,
        path: &str,
        at: Option<&str>,
    ) -> Result<Played, HttpError> {
        let name = path.split(['?', '#']).next().unwrap_or_default();
        let name = name.rsplit('/').next().unwrap_or_default();
        self.put(keys, path, name, Kind::Page, at).await
    }

    /// An address for the document of an MCP app at the server's `path`.
    pub(crate) async fn app(&self, keys: &Keys, path: &str) -> Result<Played, HttpError> {
        self.put(keys, path, APP, Kind::App, None).await
    }

    async fn put(
        &self,
        keys: &Keys,
        path: &str,
        name: &str,
        kind: Kind,
        at: Option<&str>,
    ) -> Result<Played, HttpError> {
        let size = tokio::time::timeout(PATIENCE, size_of(keys, path))
            .await
            .map_err(|_| HttpError::Silent)??;
        let unready = |error: &dyn std::fmt::Display| HttpError::NotSent(error.to_string());
        let mut random = [0_u8; 16];
        getrandom::fill(&mut random).map_err(|error| unready(&error))?;
        let secret: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let port = self.port(keys).await.map_err(|error| unready(&error))?;
        let files = Arc::clone(&lock(&self.0).files);
        let mut files = lock(&files);
        let address = |secret: &str| format!("http://127.0.0.1:{port}/{secret}/{name}");
        if let Some(at) = at
            && let Some(one) = files.iter_mut().find(|one| address(&one.secret) == at)
        {
            path.clone_into(&mut one.path);
            return Ok(Played {
                address: at.to_owned(),
                size,
            });
        }
        if files.len() >= MOST {
            files.pop_front();
        }
        let address = address(&secret);
        files.push_back(Shared {
            secret,
            path: path.to_owned(),
            kind,
            held: watch::Sender::new(false),
        });
        Ok(Played { address, size })
    }

    /// The player of the file at an address that [`Relay::open`] gave stands still, and gets no more
    /// than [`WHILE_HELD`] of each answer until it is let go again. Its requests stay open, so it goes
    /// on where it was.
    pub(crate) fn hold(&self, address: &str, held: bool) {
        let files = Arc::clone(&lock(&self.0).files);
        let secret = address.split('/').nth(3).unwrap_or_default();
        if let Some(file) = lock(&files).iter().find(|file| file.secret == secret) {
            file.held.send_replace(held);
        }
    }

    async fn port(&self, keys: &Keys) -> std::io::Result<u16> {
        if let Some((port, listens)) = &lock(&self.0).at
            && !listens.is_finished()
        {
            return Ok(*port);
        }
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let mut open = lock(&self.0);
        // Two files at once: the first door stays.
        if let Some((port, listens)) = &open.at
            && !listens.is_finished()
        {
            return Ok(*port);
        }
        let (keys, files) = (keys.clone(), Arc::clone(&open.files));
        let listens = tokio::spawn(async move {
            // Ends with this task, and every connection with it.
            let mut open = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    came = listener.accept() => {
                        if let Ok((socket, _)) = came {
                            open.spawn(serve(socket, keys.clone(), Arc::clone(&files)));
                        } else {
                            tokio::time::sleep(Duration::from_millis(100)).await;
                        }
                    }
                    Some(_) = open.join_next() => {}
                }
            }
        });
        open.at = Some((port, listens));
        Ok(port)
    }
}

/// The ending with its dot, and the type, by what the path is called.
fn kind_of(path: &str) -> (String, &'static str) {
    let name = path.split(['?', '#']).next().unwrap_or_default();
    let name = name.rsplit('/').next().unwrap_or_default();
    let ending = name.rsplit_once('.').map(|(_, ending)| ending);
    let ending = ending.unwrap_or_default().to_ascii_lowercase();
    let kind = pictures::played_type(&ending);
    match kind {
        Some(kind) => (format!(".{ending}"), kind),
        None => (String::new(), "application/octet-stream"),
    }
}

/// How large the file is: one byte of it is asked, which also says that it is there.
async fn size_of(keys: &Keys, path: &str) -> Result<Option<u64>, HttpError> {
    let request = Request::builder()
        .uri(path)
        .header(header::RANGE, "bytes=0-0");
    let answer = keys.request(request, Bytes::new(), false).await;
    let answer = answer.map_err(|error| match error {
        Unanswered::NotSent(why) | Unanswered::Lost(why) => HttpError::NotSent(why),
    })?;
    match answer.status() {
        StatusCode::PARTIAL_CONTENT => {
            let range = answer.headers().get(header::CONTENT_RANGE);
            let range = range.and_then(|range| range.to_str().ok());
            Ok(range.and_then(|range| range.rsplit_once('/')?.1.parse().ok()))
        }
        // An empty file has no first byte.
        StatusCode::RANGE_NOT_SATISFIABLE => Ok(Some(0)),
        status if status.is_success() => {
            let length = answer.headers().get(header::CONTENT_LENGTH);
            let length = length.and_then(|length| length.to_str().ok());
            Ok(length.and_then(|length| length.parse().ok()))
        }
        status => Err(HttpError::Status(status)),
    }
}

async fn serve(socket: TcpStream, keys: Keys, files: Arc<Mutex<VecDeque<Shared>>>) {
    let answers = service_fn(move |request| {
        let (keys, files) = (keys.clone(), Arc::clone(&files));
        async move { Ok::<_, Infallible>(answer(&keys, &files, &request).await) }
    });
    // A player that hangs up in the middle is no fault.
    let _ = hyper::server::conn::http1::Builder::new()
        .serve_connection(TokioIo::new(socket), answers)
        .await;
}

fn bare(status: StatusCode) -> Response<Body> {
    let nothing = Empty::new().map_err(|never| match never {}).boxed();
    let mut answer = Response::new(nothing);
    *answer.status_mut() = status;
    answer
}

/// Whether an address hides a way up in what is written as `%2F` or `%5C`. One in the open is
/// resolved like any other, and then has to end in the page's folder.
fn climbs(address: &str) -> bool {
    let address = address.to_ascii_lowercase();
    let hides = address.contains("%2f") || address.contains("%5c");
    let plain = address
        .replace("%2e", ".")
        .replace("%2f", "/")
        .replace("%5c", "/");
    hides && plain.split('/').any(|part| part == "..")
}

/// Those of `names` that `from` has.
fn passed<'a>(
    from: &'a HeaderMap,
    names: &'a [HeaderName],
) -> impl Iterator<Item = (&'a HeaderName, &'a HeaderValue)> {
    names
        .iter()
        .filter_map(|name| Some((name, from.get(name)?)))
}

/// `body` as it comes, but no more than [`WHILE_HELD`] of it while its player is `held`.
fn held_back(body: hyper::body::Incoming, held: watch::Receiver<bool>) -> Body {
    let parts = stream::unfold(
        (body, held, WHILE_HELD),
        |(mut body, mut held, mut left)| async move {
            let is_held = *held.borrow();
            if is_held && left == 0 {
                // A file that is forgotten holds nobody back.
                let _ = held.wait_for(|held| !held).await;
            }
            if !is_held || left == 0 {
                left = WHILE_HELD;
            }
            let part = body.frame().await?;
            if let Some(bytes) = part.as_ref().ok().and_then(|part| part.data_ref()) {
                left = left.saturating_sub(bytes.len() as u64);
            }
            Some((part, (body, held, left)))
        },
    );
    StreamBody::new(parts).boxed()
}

async fn answer(
    keys: &Keys,
    files: &Mutex<VecDeque<Shared>>,
    request: &Request<hyper::body::Incoming>,
) -> Response<Body> {
    if ![Method::GET, Method::HEAD].contains(request.method()) {
        return bare(StatusCode::METHOD_NOT_ALLOWED);
    }
    let asked = request.uri().path().strip_prefix('/').unwrap_or_default();
    let (secret, inside) = asked.split_once('/').unwrap_or((asked, ""));
    let found = {
        let files = lock(files);
        let file = files.iter().find(|file| file.secret == secret);
        file.map(|file| (file.path.clone(), file.kind, file.held.subscribe()))
    };
    let found = found.and_then(|(path, kind, held)| match kind {
        Kind::File(_) => Some((path, kind, held)),
        Kind::App => (inside == APP).then_some((path, kind, held)),
        Kind::Page if climbs(inside) => None,
        Kind::Page => Some((file_tools::beside(&path, inside)?, kind, held)),
    });
    let Some((path, kind, held)) = found else {
        return bare(StatusCode::NOT_FOUND);
    };
    let mut asked = Request::builder().method(request.method()).uri(path);
    for (name, value) in passed(request.headers(), &ASKED) {
        asked = asked.header(name, value);
    }
    let Ok(got) = keys.request(asked, Bytes::new(), false).await else {
        return bare(StatusCode::BAD_GATEWAY);
    };
    let (parts, body) = got.into_parts();
    // No one is sent elsewhere, and no words of a refusal are passed on.
    let is_told = [StatusCode::RANGE_NOT_SATISFIABLE, StatusCode::NOT_MODIFIED];
    if !parts.status.is_success() && !is_told.contains(&parts.status) {
        return bare(if parts.status.is_client_error() {
            parts.status
        } else {
            StatusCode::BAD_GATEWAY
        });
    }
    let mut answer = Response::new(match kind {
        Kind::File(_) => held_back(body, held),
        Kind::Page | Kind::App => body.boxed(),
    });
    *answer.status_mut() = parts.status;
    let told = answer.headers_mut();
    for (name, value) in passed(&parts.headers, &TOLD) {
        told.insert(name, value.clone());
    }
    match kind {
        Kind::File(kind) => {
            told.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
        }
        Kind::App => {
            for (name, value) in [
                (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                (header::CONTENT_SECURITY_POLICY, APP_POLICY),
                (header::CACHE_CONTROL, "no-store"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                (header::REFERRER_POLICY, "no-referrer"),
            ] {
                told.insert(name, HeaderValue::from_static(value));
            }
        }
        Kind::Page => {
            for (name, value) in passed(&parts.headers, &TOLD_OF_PAGE) {
                told.insert(name, value.clone());
            }
            // The address is the page's own secret: no other site is told it.
            let quiet = HeaderValue::from_static("same-origin");
            told.insert(header::REFERRER_POLICY, quiet);
        }
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_told_by_its_ending() {
        let of = |path| kind_of(path);
        assert_eq!(
            of("/api/assets/t.s/Clip%201.MP4?x=.mp3"),
            (".mp4".to_owned(), "video/mp4")
        );
        assert_eq!(of("/a/b.m4a").1, "audio/mp4");
        assert_eq!(of("/a/b.exe"), (String::new(), "application/octet-stream"));
        assert_eq!(of("/a.mp4/b").0, "");
    }
}
