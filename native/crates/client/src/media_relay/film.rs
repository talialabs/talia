//! One video or sound of the server's as it is played: what has come of it stays here ([`Kept`]), and
//! the server is asked for what is missing alone.
//!
//! - A player's request is a [`Reader`]. It gets what is here at once, and otherwise waits for a
//!   [`Stream`], a request to the server that fills the parts from one block on to the next that is
//!   here already.
//! - A stream whose player hung up goes on as long as the person has the file open that they started
//!   ([`Film::play`]), and after it the rest is got. It gives way at once to a player that waits for
//!   another part: of several jumps only the last counts.
//! - Of a file that nobody has started no more is got than its player reads.
//! - What is kept is of one state of the file. An answer of another one ends it: nothing of that is
//!   kept or passed on, and the address is good for nothing more.

use std::ops::ControlFlow;
use std::sync::{Arc, Mutex, Weak};

use http_body_util::BodyExt as _;
use hyper::body::{Bytes, Incoming};
use hyper::header::{self, HeaderMap, HeaderValue};
use hyper::{Request, Response, StatusCode};
use tokio::sync::watch;
use tokio::task::AbortHandle;

use super::kept::{BLOCK, Kept, Room};
use super::lock;
use crate::keys::Keys;

/// A stream that is this many blocks before what a player wants is waited for, a tenth of a second at
/// 20 Mbit/s: a new one would need about as long.
const NEAR: u64 = 16;
/// So many blocks before the player a stream of a file runs that nobody has started.
const AHEAD: u64 = 8;
/// Streams at the same time. A player reads the index at the end and the beginning together.
const STREAMS: usize = 6;
/// Blocks that a player is given at once.
const RUN: usize = 16;

/// What talia's server says on each part of a video or sound of its machine: which state of the file
/// it is of. Upstream says neither this nor an `ETag` there.
pub(super) const REVISION: &str = "x-talia-file-revision";

/// What the server says of a file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Facts {
    pub(super) size: Option<u64>,
    /// Any part of it can be asked for.
    pub(super) in_parts: bool,
    pub(super) etag: Option<HeaderValue>,
    pub(super) revision: Option<HeaderValue>,
    pub(super) modified: Option<HeaderValue>,
}

impl Facts {
    /// Two states of the file can be told from one another.
    pub(super) fn names_state(&self) -> bool {
        self.etag.is_some() || self.revision.is_some()
    }

    pub(super) fn of(status: StatusCode, headers: &HeaderMap) -> Self {
        let words = |name| headers.get(name).and_then(|value| value.to_str().ok());
        let in_parts = status == StatusCode::PARTIAL_CONTENT;
        let size = match status {
            StatusCode::PARTIAL_CONTENT => { words(header::CONTENT_RANGE) }
                .and_then(|range| range.rsplit_once('/')?.1.parse().ok()),
            // An empty file has no first byte.
            StatusCode::RANGE_NOT_SATISFIABLE => Some(0),
            _ => words(header::CONTENT_LENGTH).and_then(|length| length.parse().ok()),
        };
        Self {
            size,
            in_parts,
            etag: headers.get(header::ETAG).cloned(),
            revision: headers.get(REVISION).cloned(),
            modified: headers.get(header::LAST_MODIFIED).cloned(),
        }
    }
}

struct Waiting {
    id: u64,
    /// The block it wants next, and the first it does not want.
    at: u64,
    until: u64,
    /// It has nothing to give its player.
    hungry: bool,
    /// The stream it waited for ended so.
    refused: Option<StatusCode>,
}

struct Stream {
    id: u64,
    from: u64,
    /// The block that comes next.
    at: u64,
    until: u64,
    task: AbortHandle,
}

impl Stream {
    fn is_for(&self, reader: &Waiting) -> bool {
        self.from <= reader.at && self.is_near(reader.at)
    }

    fn is_near(&self, block: u64) -> bool {
        block < self.at + NEAR && block < self.until
    }

    fn brings(&self, block: u64) -> bool {
        self.at <= block && self.is_near(block)
    }
}

#[derive(Default)]
struct Desk {
    count: u64,
    readers: Vec<Waiting>,
    streams: Vec<Stream>,
    /// Where a player read last.
    last: u64,
    /// As long as this is there, the rest is got too, and the number of that start ([`Room::start`]).
    open: Option<(Weak<()>, u64)>,
    /// The server's path for it. Another one is given each time the file is asked for.
    path: String,
    /// The file is another one now.
    over: bool,
    /// The disk takes no more.
    full: bool,
    /// The last stream failed: the next one is only for a player that waits.
    stuck: bool,
}

impl Desk {
    fn id(&mut self) -> u64 {
        self.count += 1;
        self.count
    }

    fn is_open(&self, room: &Room) -> bool {
        { self.open.as_ref() }
            .is_some_and(|(open, start)| open.strong_count() > 0 && room.is_last(*start))
    }

    /// Ends the streams that no player waits for, or soon will.
    fn give_way(&mut self) {
        let readers = &self.readers;
        self.streams.retain(|stream| {
            let wanted = { readers.iter() }.any(|reader| {
                stream.is_for(reader) && (reader.hungry || stream.at < reader.at + NEAR)
            });
            if !wanted {
                stream.task.abort();
            }
            wanted
        });
    }
}

pub(super) struct Film {
    /// Which file it is, whatever path the server gives for it.
    of: String,
    pub(super) facts: Facts,
    size: u64,
    kept: Arc<Kept>,
    keys: Keys,
    desk: Mutex<Desk>,
    news: watch::Sender<()>,
}

impl Film {
    pub(super) fn new(
        room: &Arc<Room>,
        keys: &Keys,
        of: &str,
        facts: Facts,
        size: u64,
    ) -> Arc<Self> {
        Arc::new(Self {
            of: of.to_owned(),
            facts,
            size,
            kept: Kept::new(room, size),
            keys: keys.clone(),
            desk: Mutex::default(),
            news: watch::Sender::new(()),
        })
    }

    /// Whether it is this file, as it was then.
    pub(super) fn is(&self, of: &str, facts: &Facts) -> bool {
        self.of == of && self.facts == *facts && !self.is_over()
    }

    /// Its beginning, which came with what the server said of it.
    pub(super) async fn begins(&self, bytes: Vec<u8>) {
        let kept = Arc::clone(&self.kept);
        let written = tokio::task::spawn_blocking(move || kept.write(0, &bytes)).await;
        if !written.is_ok_and(|written| written.is_ok()) {
            lock(&self.desk).full = true;
        }
    }

    #[cfg(test)]
    pub(super) fn streams(&self) -> usize {
        lock(&self.desk).streams.len()
    }

    pub(super) fn is_of(&self, of: &str) -> bool {
        self.of == of
    }

    pub(super) fn is_over(&self) -> bool {
        lock(&self.desk).over
    }

    /// Nothing can be kept: it is passed on as it comes.
    pub(super) fn is_full(&self) -> bool {
        lock(&self.desk).full
    }

    pub(super) fn end(&self) {
        let mut desk = lock(&self.desk);
        desk.over = true;
        for stream in desk.streams.drain(..) {
            stream.task.abort();
        }
        drop(desk);
        self.news.send_replace(());
    }

    /// The person has started it. The rest of it is got as well, as long as `open` is there.
    pub(super) fn play(self: &Arc<Self>, path: &str, open: Weak<()>) {
        {
            let mut desk = lock(&self.desk);
            path.clone_into(&mut desk.path);
            desk.open = Some((open, self.kept.room().start()));
        }
        self.news.send_replace(());
        self.go_on();
    }

    /// Gets the next part that is missing, if nothing else is under way.
    fn go_on(self: &Arc<Self>) {
        let mut desk = lock(&self.desk);
        let busy = !desk.streams.is_empty() || desk.readers.iter().any(|reader| reader.hungry);
        let ended = desk.over || desk.full || desk.stuck || !desk.is_open(self.kept.room());
        if busy || ended || self.kept.is_whole() || !self.kept.room().holds(self.size) {
            return;
        }
        let hole = { self.kept.hole(desk.last) }.or_else(|| self.kept.hole(0));
        if let Some((from, until)) = hole {
            self.ask(&mut desk, from, until);
        }
    }

    fn ask(self: &Arc<Self>, desk: &mut Desk, from: u64, until: u64) {
        // None is left when the app ends.
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let id = desk.id();
        let film = Arc::clone(self);
        let path = desk.path.clone();
        let task = runtime.spawn(async move {
            let ended = film.stream(id, &path, from, until).await;
            film.ended(id, ended.err());
        });
        desk.streams.push(Stream {
            id,
            from,
            at: from,
            until,
            task: task.abort_handle(),
        });
        if desk.is_open(self.kept.room()) {
            // For the next jump to a part that is not here.
            self.keys.connect_ahead();
        }
    }

    fn ended(self: &Arc<Self>, id: u64, refused: Option<StatusCode>) {
        {
            let mut desk = lock(&self.desk);
            let Some(at) = desk.streams.iter().position(|stream| stream.id == id) else {
                return;
            };
            let stream = desk.streams.remove(at);
            if let Some(status) = refused {
                desk.stuck = true;
                let waited = { desk.readers.iter_mut() }.filter(|reader| stream.is_for(reader));
                for reader in waited.filter(|reader| reader.hungry) {
                    reader.refused = Some(status);
                }
            }
        }
        self.news.send_replace(());
        self.go_on();
    }

    async fn stream(&self, id: u64, path: &str, from: u64, until: u64) -> Result<(), StatusCode> {
        let (first, last) = (from * BLOCK, (until * BLOCK).min(self.size) - 1);
        let request = Request::builder()
            .uri(path)
            .header(header::RANGE, format!("bytes={first}-{last}"));
        let answer = self.keys.request(request, Bytes::new(), false).await;
        let answer = answer.map_err(|_| StatusCode::BAD_GATEWAY)?;
        self.is_the_same(&answer, first, last)?;
        let mut body = answer.into_body();
        let mut at = from;
        let mut waits: Vec<u8> = Vec::new();
        while at < until {
            let Some(frame) = body.frame().await else {
                return Err(StatusCode::BAD_GATEWAY);
            };
            let frame = frame.map_err(|_| StatusCode::BAD_GATEWAY)?;
            waits.extend_from_slice(frame.data_ref().map_or(&[], |bytes| bytes));
            let ends = at * BLOCK + waits.len() as u64;
            let whole = if ends > last { until } else { ends / BLOCK };
            if whole == at {
                continue;
            }
            let length = usize::try_from((whole * BLOCK).min(self.size) - at * BLOCK).unwrap_or(0);
            let rest = waits.split_off(length.min(waits.len()));
            let bytes = std::mem::replace(&mut waits, rest);
            let kept = Arc::clone(&self.kept);
            let written = tokio::task::spawn_blocking(move || kept.write(at, &bytes)).await;
            if !written.is_ok_and(|written| written.is_ok()) {
                lock(&self.desk).full = true;
                return Err(StatusCode::BAD_GATEWAY);
            }
            at = whole;
            if self.came(id, at).await.is_break() {
                break;
            }
        }
        Ok(())
    }

    fn is_the_same(
        &self,
        answer: &Response<Incoming>,
        first: u64,
        last: u64,
    ) -> Result<(), StatusCode> {
        let (status, headers) = (answer.status(), answer.headers());
        if status.is_client_error() && status != StatusCode::RANGE_NOT_SATISFIABLE {
            return Err(status);
        }
        if status.is_server_error() || status.is_redirection() {
            return Err(StatusCode::BAD_GATEWAY);
        }
        let range = format!("bytes {first}-{last}/{}", self.size);
        let given = headers.get(header::CONTENT_RANGE);
        let same = status == StatusCode::PARTIAL_CONTENT
            && given.is_some_and(|given| given.as_bytes() == range.as_bytes())
            && Facts::of(status, headers) == self.facts;
        if !same {
            let mut desk = lock(&self.desk);
            desk.over = true;
            for reader in &mut desk.readers {
                reader.refused = Some(StatusCode::GONE);
            }
            return Err(StatusCode::GONE);
        }
        Ok(())
    }

    /// The blocks before `at` are here. Waits while the player has enough, and says whether the stream
    /// goes on.
    async fn came(&self, id: u64, at: u64) -> ControlFlow<()> {
        let mut news = self.news.subscribe();
        {
            let mut desk = lock(&self.desk);
            desk.stuck = false;
            if let Some(stream) = desk.streams.iter_mut().find(|stream| stream.id == id) {
                stream.at = at;
            }
        }
        self.news.send_replace(());
        loop {
            news.borrow_and_update();
            match self.next(id, at) {
                Next::Read => return ControlFlow::Continue(()),
                Next::Stop => return ControlFlow::Break(()),
                Next::Wait => {}
            }
            if news.changed().await.is_err() {
                return ControlFlow::Break(());
            }
        }
    }

    fn next(&self, id: u64, at: u64) -> Next {
        let desk = lock(&self.desk);
        let stream = desk.streams.iter().find(|stream| stream.id == id);
        let Some(stream) = stream.filter(|_| !desk.over) else {
            return Next::Stop;
        };
        let reader = { desk.readers.iter() }
            .filter(|reader| stream.is_for(reader))
            .map(|reader| reader.at)
            .max();
        let is_open = desk.is_open(self.kept.room());
        drop(desk);
        let whole = self.kept.room().holds(self.size);
        if self.kept.has(at) {
            return Next::Stop;
        }
        match reader {
            _ if is_open && whole => Next::Read,
            None => Next::Stop,
            // Too large to be kept whole: no more than a quarter of the room before the player.
            Some(reader) if is_open && at < reader + self.kept.room().quarter() => Next::Read,
            Some(reader) if at < reader + AHEAD => Next::Read,
            Some(_) => Next::Wait,
        }
    }

    /// A player asks for the bytes from `first` to `last`.
    pub(super) fn reader(self: &Arc<Self>, path: &str, first: u64, last: u64) -> Reader {
        let mut desk = lock(&self.desk);
        path.clone_into(&mut desk.path);
        let id = desk.id();
        desk.readers.push(Waiting {
            id,
            at: first / BLOCK,
            until: last / BLOCK + 1,
            hungry: false,
            refused: None,
        });
        drop(desk);
        // A stream that waits for another player may have to go on for this one.
        self.news.send_replace(());
        Reader {
            film: Arc::clone(self),
            id,
            at: first,
            last,
        }
    }

    /// The player at `block` has to wait: somebody has to be getting it.
    fn want(self: &Arc<Self>, id: u64, block: u64) -> Result<(), StatusCode> {
        let mut desk = lock(&self.desk);
        if desk.over {
            return Err(StatusCode::GONE);
        }
        let Some(reader) = desk.readers.iter_mut().find(|reader| reader.id == id) else {
            return Err(StatusCode::GONE);
        };
        if let Some(status) = reader.refused.take() {
            return Err(status);
        }
        reader.at = block;
        reader.hungry = true;
        let enough = reader.until;
        desk.last = block;
        if desk.streams.iter().any(|stream| stream.brings(block)) {
            return Ok(());
        }
        desk.give_way();
        if desk.streams.len() >= STREAMS {
            return Ok(());
        }
        // It may have come since it was looked for.
        if let Some((from, until)) = self.kept.hole(block)
            && from == block
        {
            // One that is read to its end leaves its connection for the next. After a jump a Mac's player
            // reads two places to the end and a third in pieces of 64 KiB: what went on after a piece
            // would be broken off for the others, and each piece need a new connection.
            let alone = desk.readers.iter().all(|reader| reader.id == id);
            let until = if alone && desk.is_open(self.kept.room()) {
                until
            } else {
                until.min(enough)
            };
            self.ask(&mut desk, from, until);
        }
        Ok(())
    }

    fn moved(self: &Arc<Self>, id: u64, block: u64) {
        let mut desk = lock(&self.desk);
        desk.last = block;
        if let Some(reader) = desk.readers.iter_mut().find(|reader| reader.id == id) {
            reader.at = block;
            reader.hungry = false;
        }
        drop(desk);
        self.news.send_replace(());
        self.go_on();
    }
}

enum Next {
    Read,
    Wait,
    Stop,
}

/// What one request of a player's still wants.
pub(super) struct Reader {
    film: Arc<Film>,
    id: u64,
    /// The next byte, and the last.
    at: u64,
    last: u64,
}

impl Reader {
    /// The next bytes, as soon as there are any. None at the end.
    pub(super) async fn next(&mut self) -> Result<Option<Bytes>, StatusCode> {
        if self.at > self.last {
            return Ok(None);
        }
        let block = self.at / BLOCK;
        let mut news = self.film.news.subscribe();
        let mut unread = 0;
        loop {
            news.borrow_and_update();
            if self.film.is_over() {
                return Err(StatusCode::GONE);
            }
            if self.film.kept.has(block) {
                let kept = Arc::clone(&self.film.kept);
                let most = usize::try_from(self.last / BLOCK - block + 1).unwrap_or(RUN);
                let read = move || kept.read(block, most.min(RUN));
                if let Ok(Some(bytes)) = tokio::task::spawn_blocking(read).await {
                    let bytes = Bytes::from(bytes);
                    let start = self.at - block * BLOCK;
                    let end = (self.last + 1 - block * BLOCK).min(bytes.len() as u64);
                    let [from, to] = [start, end].map(|at| usize::try_from(at).unwrap_or(0));
                    self.at = block * BLOCK + end;
                    self.film.moved(self.id, self.at / BLOCK);
                    return Ok(Some(bytes.slice(from..to)));
                }
                // It went just now, or the disk does not give it back.
                unread += 1;
                if unread > 3 {
                    // Asked for again, it comes from the server.
                    lock(&self.film.desk).full = true;
                    return Err(StatusCode::BAD_GATEWAY);
                }
            }
            self.film.want(self.id, block)?;
            if self.film.kept.has(block) {
                continue;
            }
            if news.changed().await.is_err() {
                return Err(StatusCode::GONE);
            }
        }
    }
}

/// The player hung up, or has all it asked for.
impl Drop for Reader {
    fn drop(&mut self) {
        let mut desk = lock(&self.film.desk);
        desk.readers.retain(|reader| reader.id != self.id);
        if desk.readers.iter().any(|reader| reader.hungry) {
            desk.give_way();
        }
        drop(desk);
        self.film.news.send_replace(());
        self.film.go_on();
    }
}
