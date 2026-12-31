//! A video or a sound of the server's, for the system's own player. That player asks for the parts
//! it wants by itself, and knows neither the session nor which server is the right one. So it is
//! given an address on this machine; what it asks there is asked of the checked server
//! ([`Keys::request`]) and passed on, a range as a range.
//!
//! What came of a file on another machine stays on this computer's disk as long as the client is there,
//! and is not asked for again ([`film`], [`kept`]). A file that may change is kept only where the
//! server says of each part which state of it that is. Of any other, and of a server on this computer,
//! nothing is kept: it is passed on as it comes, and what the player gives up is given up at the server.
//!
//! An address holds 128 random bits and names one file. It works until the client is gone, and no
//! longer than the server's own signature on the file does: after [`SURE`] the server is asked first,
//! also for what is here.
//!
//! The system's web engine gets an HTML file the same way, and with it what lies beside the file and
//! below ([`Relay::page`]): the server's token names that folder, and nothing else of the server can
//! be asked for through such an address. The page is given no session either.
//!
//! The document of an MCP app comes the same way, alone: nothing lies beside it.

use std::collections::VecDeque;
use std::convert::Infallible;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, SystemTime};

use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt as _, Empty, Limited, StreamBody};
use hyper::body::{Bytes, Frame, Incoming};
use hyper::header::{self, HeaderName, HeaderValue};
use hyper::service::service_fn;
use hyper::{HeaderMap, Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

use crate::file_tools;
use crate::http::HttpError;
use crate::keys::{Keys, Unanswered};
use crate::pictures;

mod film;
mod kept;
#[cfg(test)]
mod tests;

use film::{Facts, Film, Reader};
use kept::BLOCK;
pub(crate) use kept::Room;

/// The files that can be asked for. Past it the oldest is forgotten, and asked for anew when it is
/// played.
const MOST: usize = 256;
/// How long the server may take to say what the file is.
const PATIENCE: Duration = Duration::from_secs(30);
/// The server's signature on a file is good for an hour. By then it has to have been asked again.
const SURE: Duration = Duration::from_secs(50 * 60);

const ASKED: [HeaderName; 3] = [header::RANGE, header::IF_RANGE, header::IF_NONE_MATCH];
const TOLD: [HeaderName; 6] = [
    header::CONTENT_LENGTH,
    header::CONTENT_RANGE,
    header::ACCEPT_RANGES,
    header::ETAG,
    header::LAST_MODIFIED,
    // Who reads a file in parts sees by it that it was written anew meanwhile.
    HeaderName::from_static(film::REVISION),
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

type Broken = Box<dyn std::error::Error + Send + Sync>;
type Body = UnsyncBoxBody<Bytes, Broken>;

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
#[derive(Clone)]
struct Shared {
    secret: String,
    path: String,
    kind: Kind,
    /// What is kept of it.
    film: Option<Arc<Film>>,
    /// When the server said that it may be had.
    since: SystemTime,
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

/// Of one client. The door is shut when it is dropped, and what was kept is gone.
pub(crate) struct Relay {
    open: Mutex<Open>,
    room: Arc<Room>,
    films: Mutex<Vec<Arc<Film>>>,
}

impl Default for Relay {
    fn default() -> Self {
        Self::within(Room::shared())
    }
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Drop for Relay {
    fn drop(&mut self) {
        if let Some((_, listens)) = &lock(&self.open).at {
            listens.abort();
        }
        for film in lock(&self.films).drain(..) {
            film.end();
        }
    }
}

impl Relay {
    pub(crate) fn within(room: Arc<Room>) -> Self {
        Self {
            open: Mutex::default(),
            room,
            films: Mutex::default(),
        }
    }

    /// An address for the file at the server's `path`, once the server has said that it is there.
    /// `of` is what the server was asked for when it gave the path (`assets.createUrl`).
    pub(crate) async fn open(
        &self,
        keys: &Keys,
        path: &str,
        of: &Value,
    ) -> Result<Played, HttpError> {
        let (ending, kind) = kind_of(path);
        // With its ending: a player also goes by that.
        let name = format!("file{ending}");
        self.put(keys, path, &name, Kind::File(kind), None, Some(of))
            .await
    }

    /// The person has started what is at `address`: the rest of it is got ahead, as long as `open`
    /// is there, and of no other, also not of another server.
    pub(crate) fn play(&self, address: &str, open: Weak<()>) {
        let secret = address.rsplit('/').nth(1).unwrap_or_default();
        let files = Arc::clone(&lock(&self.open).files);
        let found = |file: &&Shared| file.secret == secret;
        let file = lock(&files).iter().find(found).cloned();
        let Some((film, path)) = file.and_then(|file| Some((file.film?, file.path))) else {
            return;
        };
        film.play(&path, open);
    }

    /// What is kept of the file `of` as the server has it now.
    fn film(&self, keys: &Keys, of: &Value, facts: Facts) -> Option<Arc<Film>> {
        // What a message carries is written once. Anything else has to say which state it is.
        let is_fixed = of["_tag"] == "attachment";
        let size = facts.size.filter(|size| *size > 0)?;
        if keys.is_here() || !facts.in_parts || !(is_fixed || facts.names_state()) {
            return None;
        }
        let name = of.to_string();
        let mut films = lock(&self.films);
        if let Some(film) = films.iter().find(|film| film.is(&name, &facts)) {
            return Some(Arc::clone(film));
        }
        films.retain(|film| {
            let is_old = film.is_of(&name);
            if is_old {
                film.end();
            }
            !is_old
        });
        if films.len() >= MOST {
            films.remove(0).end();
        }
        let film = Film::new(&self.room, keys, &name, facts, size);
        films.push(Arc::clone(&film));
        Some(film)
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
        self.put(keys, path, name, Kind::Page, at, None).await
    }

    /// An address for the document of an MCP app at the server's `path`.
    pub(crate) async fn app(&self, keys: &Keys, path: &str) -> Result<Played, HttpError> {
        self.put(keys, path, APP, Kind::App, None, None).await
    }

    async fn put(
        &self,
        keys: &Keys,
        path: &str,
        name: &str,
        kind: Kind,
        at: Option<&str>,
        of: Option<&Value>,
    ) -> Result<Played, HttpError> {
        let since = SystemTime::now();
        let first = if of.is_some() && !keys.is_here() {
            BLOCK
        } else {
            1
        };
        let (facts, begins) = tokio::time::timeout(PATIENCE, looked_at(keys, path, first))
            .await
            .map_err(|_| HttpError::Silent)??;
        let size = facts.size;
        let film = of.and_then(|of| self.film(keys, of, facts));
        if let Some(film) = &film {
            film.begins(begins).await;
        }
        let unready = |error: &dyn std::fmt::Display| HttpError::NotSent(error.to_string());
        let mut random = [0_u8; 16];
        getrandom::fill(&mut random).map_err(|error| unready(&error))?;
        let secret: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let port = self.port(keys).await.map_err(|error| unready(&error))?;
        let files = Arc::clone(&lock(&self.open).files);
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
            film,
            since,
        });
        Ok(Played { address, size })
    }

    async fn port(&self, keys: &Keys) -> std::io::Result<u16> {
        if let Some((port, listens)) = &lock(&self.open).at
            && !listens.is_finished()
        {
            return Ok(*port);
        }
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let mut open = lock(&self.open);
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

/// What the server says of the file, which also says that it is there, and its first bytes: `first` at
/// most, and none where it does not give parts.
async fn looked_at(keys: &Keys, path: &str, first: u64) -> Result<(Facts, Vec<u8>), HttpError> {
    let request = Request::builder()
        .uri(path)
        .header(header::RANGE, format!("bytes=0-{}", first - 1));
    let answer = keys.request(request, Bytes::new(), false).await;
    let answer = answer.map_err(|error| match error {
        Unanswered::NotSent(why) | Unanswered::Lost(why) => HttpError::NotSent(why),
    })?;
    let status = answer.status();
    if !status.is_success() && status != StatusCode::RANGE_NOT_SATISFIABLE {
        return Err(HttpError::Status(status));
    }
    let facts = Facts::of(status, answer.headers());
    if !facts.in_parts {
        return Ok((facts, Vec::new()));
    }
    let most = usize::try_from(first).unwrap_or(1);
    let bytes = Limited::new(answer.into_body(), most).collect().await;
    // What broke off is asked for again when it is wanted.
    let bytes = bytes.map_or_else(|_| Vec::new(), |bytes| bytes.to_bytes().to_vec());
    Ok((facts, bytes))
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
    let nothing = Empty::new().map_err(|never| match never {}).boxed_unsync();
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

/// What a player wants of a file of `size` bytes: the first and the last. None where it asks in a way
/// that only the server understands.
fn wanted(headers: &HeaderMap, size: u64) -> Option<Result<(u64, u64), StatusCode>> {
    if [header::IF_RANGE, header::IF_NONE_MATCH]
        .iter()
        .any(|name| headers.contains_key(name))
    {
        return None;
    }
    let Some(range) = headers.get(header::RANGE) else {
        return Some(Ok((0, size - 1)));
    };
    let (first, last) = range
        .to_str()
        .ok()?
        .strip_prefix("bytes=")?
        .split_once('-')?;
    let number = |text: &str| (!text.is_empty()).then(|| text.parse::<u64>().ok());
    let (first, last) = match (number(first), number(last)) {
        (Some(first), last) => (first?, last.unwrap_or(Some(size - 1))?),
        (None, Some(end)) => (size.saturating_sub(end?), size - 1),
        (None, None) => return None,
    };
    if first >= size {
        return Some(Err(StatusCode::RANGE_NOT_SATISFIABLE));
    }
    let last = last.min(size - 1);
    (first <= last).then_some(Ok((first, last)))
}

/// Answers out of what is kept, and with what comes. None where the server has to answer itself.
async fn answer_kept(
    keys: &Keys,
    file: &Shared,
    request: &Request<Incoming>,
) -> Option<Response<Body>> {
    let film = file.film.as_ref()?;
    if request.method() != Method::GET || film.is_full() {
        return None;
    }
    let size = film.facts.size?;
    let wanted = wanted(request.headers(), size)?;
    // A clock that was put back says nothing.
    let is_sure = file.since.elapsed().is_ok_and(|since| since < SURE);
    if !is_sure {
        match looked_at(keys, &file.path, 1).await {
            Ok((facts, _)) if facts == film.facts => {}
            Ok(_) => film.end(),
            Err(HttpError::Status(status)) if status.is_client_error() => {
                return Some(bare(status));
            }
            Err(_) => return Some(bare(StatusCode::BAD_GATEWAY)),
        }
    }
    let (first, last) = match wanted {
        Ok(wanted) => wanted,
        Err(status) => {
            let mut answer = bare(status);
            let range = HeaderValue::from_str(&format!("bytes */{size}")).ok()?;
            answer.headers_mut().insert(header::CONTENT_RANGE, range);
            return Some(answer);
        }
    };
    let mut reader = film.reader(&file.path, first, last);
    // Until then nothing is said: it may be a refusal.
    let begins = match reader.next().await {
        Ok(bytes) => bytes,
        Err(status) => return Some(bare(status)),
    };
    let mut answer = Response::new(read_on(begins, reader));
    let told = answer.headers_mut();
    told.insert(header::CONTENT_LENGTH, HeaderValue::from(last + 1 - first));
    told.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if let Kind::File(kind) = file.kind {
        told.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    }
    for (name, value) in [
        (header::ETAG, &film.facts.etag),
        (header::LAST_MODIFIED, &film.facts.modified),
        (
            HeaderName::from_static(film::REVISION),
            &film.facts.revision,
        ),
    ] {
        if let Some(value) = value {
            told.insert(name, value.clone());
        }
    }
    if request.headers().contains_key(header::RANGE) {
        let range = HeaderValue::from_str(&format!("bytes {first}-{last}/{size}")).ok()?;
        told.insert(header::CONTENT_RANGE, range);
        *answer.status_mut() = StatusCode::PARTIAL_CONTENT;
    }
    Some(answer)
}

fn read_on(begins: Option<Bytes>, reader: Reader) -> Body {
    let next = async |(begins, reader): (Option<Bytes>, Option<Reader>)| {
        let mut reader = reader?;
        let next = match begins {
            Some(bytes) => Ok(Some(bytes)),
            None => reader.next().await,
        };
        match next {
            Ok(bytes) => Some((Ok(Frame::data(bytes?)), (None, Some(reader)))),
            // The connection breaks off, as the server's would.
            Err(status) => Some((Err(Broken::from(status.to_string())), (None, None))),
        }
    };
    let parts = futures_util::stream::unfold((begins, Some(reader)), next);
    StreamBody::new(parts).boxed_unsync()
}

async fn answer(
    keys: &Keys,
    files: &Mutex<VecDeque<Shared>>,
    request: &Request<Incoming>,
) -> Response<Body> {
    if ![Method::GET, Method::HEAD].contains(request.method()) {
        return bare(StatusCode::METHOD_NOT_ALLOWED);
    }
    let asked = request.uri().path().strip_prefix('/').unwrap_or_default();
    let (secret, inside) = asked.split_once('/').unwrap_or((asked, ""));
    let found = {
        let files = lock(files);
        let file = files.iter().find(|file| file.secret == secret);
        file.cloned()
    };
    if let Some(file) = &found
        && let Some(answer) = answer_kept(keys, file, request).await
    {
        return answer;
    }
    let found = found.map(|file| (file.path, file.kind));
    let found = found.and_then(|(path, kind)| match kind {
        Kind::File(_) => Some((path, kind)),
        Kind::App => (inside == APP).then_some((path, kind)),
        Kind::Page if climbs(inside) => None,
        Kind::Page => Some((file_tools::beside(&path, inside)?, kind)),
    });
    let Some((path, kind)) = found else {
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
    let mut answer = Response::new(body.map_err(Broken::from).boxed_unsync());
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
