//! A file behind an address of the relay (`media_relay.rs`), of which only those parts are asked for
//! that somebody reads. For the first picture of a video, and then for its player: a server may be
//! far away, where every question costs a way there and back, so the index is got beside the
//! beginning, and the player finds both here.

use std::io::{self, Read as _, Write as _};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rune::media::ByteStream;

/// The parts begin where the relay's do (`media_relay/kept.rs`), which has the first already.
const BLOCK: u64 = 16 * 1024;
/// The least that is asked for after that.
const LEAST: u64 = 4 * BLOCK;
/// One that goes on after another part is twice as long as that, up to this.
const LONGEST: u64 = 16 * BLOCK;
/// Of a video that plays so much comes in one answer. With each its server says the state of the
/// file again, which one that is written while it plays may have changed.
const ANSWER: u64 = 8 * 1024 * 1024;
/// Where somebody reads on so far behind the place an answer has come to, it is read on until there:
/// that takes no longer than another question. Sound lies between the pictures, and is here already.
const NEAR: u64 = LONGEST;
/// So much is held of what is read after the first parts, the latest. What was read before that is
/// asked for again. The relay has a file of this machine near, and what it keeps of another one; of one
/// that it cannot keep, as its server does not say which state the file is in, that costs the way there.
const HELD: u64 = 4 * 1024 * 1024;
/// How often one that waits for bytes looks whether anybody still wants them.
const LOOKS: Duration = Duration::from_millis(250);
/// And for how long it waits: as the relay waits for the server.
const PATIENCE: u32 = 120;

/// No head of an answer is longer.
const MOST_SAID: usize = 64 * 1024;

/// Where a part begins, and its bytes.
type Part = (u64, Vec<u8>);

/// What the server says of the file with each part. Two parts belong together only where it says the
/// same.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Told {
    size: u64,
    /// Another one whenever the file was written: talia's server says it, others may not.
    state: Option<String>,
    /// To the second only.
    modified: Option<String>,
}

/// What reads the file here, and whoever waits for it.
pub(super) struct Wish {
    pub(super) wanted: AtomicBool,
    /// Somebody has started it. Until then no more comes than is read.
    pub(super) started: AtomicBool,
    /// So many bytes came in all.
    pub(super) came: AtomicU64,
}

impl Default for Wish {
    fn default() -> Self {
        Self {
            wanted: AtomicBool::new(true),
            started: AtomicBool::new(false),
            came: AtomicU64::new(0),
        }
    }
}

pub(super) struct Parts {
    from: Relayed,
    ending: String,
    /// With the first part.
    told: Told,
    got: Mutex<Got>,
    /// So many parts stay.
    stays: usize,
    read: AtomicU64,
    broke: AtomicBool,
    changed: AtomicBool,
}

#[derive(Default)]
struct Got {
    /// The first parts, which stay, and then the latest.
    parts: Vec<Part>,
    /// Where one is read on and on, more of it comes in one answer: a server far away would else be
    /// waited for before each part. With the place of its next byte, also once it has ended.
    goes_on: Option<(u64, Option<Answer>)>,
}

struct Relayed {
    host: String,
    path: String,
    wish: Arc<Wish>,
}

/// One that has begun. Its bytes come as they are taken.
struct Answer {
    socket: TcpStream,
    wish: Arc<Wish>,
    told: Told,
    /// Came already.
    came: Vec<u8>,
    /// How many there are, with those.
    left: u64,
}

/// Of the file at this path, as `mp4`. Empty where its name has none.
pub(super) fn ending(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or_default();
    name.rsplit_once('.').map_or("", |(_, ending)| ending)
}

fn end((first, bytes): &Part) -> u64 {
    first + bytes.len() as u64
}

fn holding(got: &[Part], at: u64) -> Option<&Part> {
    got.iter().find(|part| (part.0..end(part)).contains(&at))
}

/// How much is here without a gap up to `at`, as far as it matters.
fn run_before(got: &[Part], at: u64) -> u64 {
    let mut from = at;
    while at - from < LONGEST
        && let Some(part) = from.checked_sub(1).and_then(|last| holding(got, last))
    {
        from = part.0;
    }
    at - from
}

impl Parts {
    pub(super) fn open(host: String, path: String, wish: Arc<Wish>) -> io::Result<Self> {
        let from = Relayed { host, path, wish };
        let (told, begins) = from.part(0, BLOCK - 1)?;
        let size = told.size;
        let index = index_after_the_film(&begins, size);
        let mut got = vec![(0, begins)];
        if size > BLOCK {
            // What does not come here, or is of another state of the file, is asked for again when it
            // is read.
            let get = |first: u64| {
                let (now, bytes) = from.part(first, first + LEAST - 1).ok()?;
                (now == told).then_some((first, bytes))
            };
            let both = std::thread::scope(|scope| {
                let index = index.map(|at| (at / BLOCK * BLOCK).max(BLOCK + LEAST));
                let index = index.filter(|at| *at < size).map(|at| {
                    let asks = move || get(at);
                    scope.spawn(asks)
                });
                let goes_on = get(BLOCK);
                [goes_on, index.and_then(|index| index.join().ok()?)]
            });
            got.extend(both.into_iter().flatten());
        }
        let ending = ending(&from.path).to_owned();
        Ok(Self {
            from,
            ending,
            told,
            stays: got.len(),
            read: AtomicU64::new(got.iter().map(|part| part.1.len() as u64).sum()),
            got: Mutex::new(Got {
                parts: got,
                goes_on: None,
            }),
            broke: AtomicBool::new(false),
            changed: AtomicBool::new(false),
        })
    }

    /// How many bytes were asked for in all.
    pub(super) fn read_so_far(&self) -> u64 {
        self.read.load(Ordering::Relaxed)
    }

    /// A part could not be had. `GStreamer` takes that for the end of the file and says nothing.
    pub(super) fn broke(&self) -> bool {
        self.broke.load(Ordering::Relaxed)
    }

    /// Somebody tries once more.
    pub(super) fn mend(&self) {
        self.broke.store(false, Ordering::Relaxed);
    }

    /// The file was written anew since its first part was read: what is here does not belong to what
    /// would come.
    pub(super) fn changed(&self) -> bool {
        self.changed.load(Ordering::Relaxed)
    }

    pub(super) fn is_another(&self) {
        self.changed.store(true, Ordering::Relaxed);
        self.broke.store(true, Ordering::Relaxed);
    }

    /// Asks whether the file is still the one that was read. Where its server does not say which
    /// state it is in, its beginning is read again, and its end where that is here: one of the
    /// same size with both alike is taken for the same. One that cannot be asked now says nothing.
    pub(super) fn look_again(&self) {
        if let Ok(false) = self.is_the_same() {
            self.is_another();
        }
    }

    fn is_the_same(&self) -> io::Result<bool> {
        let size = self.told.size;
        // The first of these parts is always here.
        for first in [0, size.saturating_sub(1) / BLOCK * BLOCK] {
            let last = (first + BLOCK).min(size).max(1) - 1;
            let Some(held) = self.holds(first, last) else {
                break;
            };
            let mut answer = match self.from.asked(first, last) {
                Err(error) if is_stale(&error) => return Ok(false),
                answer => answer?,
            };
            if answer.told != self.told {
                return Ok(false);
            }
            if answer.told.state.is_some() {
                break;
            }
            if answer.take(last + 1 - first)? != held {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn holds(&self, first: u64, last: u64) -> Option<Vec<u8>> {
        let got = self.got.lock().unwrap_or_else(PoisonError::into_inner);
        let part = holding(&got.parts, first).filter(|part| end(part) > last)?;
        let from = usize::try_from(first - part.0).ok()?;
        let until = usize::try_from(last + 1 - part.0).ok()?;
        Some(part.1[from..until].to_vec())
    }

    /// The bytes from `first` to `last`. Some before may come too, and the last may not, but `offset` is
    /// always there. With `on` the ones after them are asked for as well.
    fn part(
        &self,
        (first, offset): (u64, u64),
        last: u64,
        on: bool,
        goes_on: &mut Option<(u64, Option<Answer>)>,
    ) -> io::Result<Part> {
        let part = self.had((first, offset), last, on, goes_on);
        match &part {
            Ok((_, bytes)) => {
                (self.read).fetch_add(bytes.len() as u64, Ordering::Relaxed);
                self.broke.store(false, Ordering::Relaxed);
            }
            Err(error) if is_stale(error) => self.is_another(),
            Err(_) => self.broke.store(true, Ordering::Relaxed),
        }
        part
    }

    fn had(
        &self,
        (first, offset): (u64, u64),
        last: u64,
        on: bool,
        goes_on: &mut Option<(u64, Option<Answer>)>,
    ) -> io::Result<Part> {
        let near = goes_on.take_if(|(at, _)| (*at..=*at + NEAR).contains(&first));
        // The next answer begins where that one ended, or what lies between would be asked for alone.
        let start = near.as_ref().map_or(first, |(at, _)| *at);
        let on = on || near.is_some();
        if let Some((at, Some(mut answer))) = near
            && at + answer.left > offset
            && let Ok(bytes) = answer.take((last + 1 - at).min(answer.left))
        {
            let answer = Some(answer).filter(|answer| answer.left > 0);
            *goes_on = Some((at + bytes.len() as u64, answer));
            return Ok((at, bytes));
        }
        // Also where that one broke off.
        let until = if on {
            last.max(start + ANSWER - 1).min(self.told.size - 1)
        } else {
            last
        };
        let mut answer = self.from.asked(start, until)?;
        if answer.told != self.told {
            return Err(stale());
        }
        let bytes = answer.take(last + 1 - start)?;
        if on {
            let answer = Some(answer).filter(|answer| answer.left > 0);
            *goes_on = Some((last + 1, answer));
        }
        Ok((start, bytes))
    }
}

#[cfg(test)]
impl Parts {
    /// Of a file that nobody has.
    pub(super) fn of_nothing() -> Self {
        Self {
            from: Relayed {
                host: "127.0.0.1:1".into(),
                path: "/secret/file.mp4".into(),
                wish: Arc::default(),
            },
            ending: "mp4".into(),
            told: Told {
                size: 1_000,
                state: None,
                modified: None,
            },
            got: Mutex::default(),
            stays: 0,
            read: AtomicU64::new(0),
            broke: AtomicBool::new(false),
            changed: AtomicBool::new(false),
        }
    }
}

impl ByteStream for Parts {
    fn len(&self) -> u64 {
        self.told.size
    }

    /// `GStreamer` looks for itself what it is, and first for what its ending says.
    fn mime(&self) -> &str {
        ""
    }

    fn ext(&self) -> &str {
        &self.ending
    }

    fn read_at(&self, offset: u64, into: &mut [u8]) -> io::Result<usize> {
        let size = self.told.size;
        if offset >= size || into.is_empty() {
            return Ok(0);
        }
        let mut got = self.got.lock().unwrap_or_else(PoisonError::into_inner);
        let Got {
            parts: got,
            goes_on,
        } = &mut *got;
        if holding(got, offset).is_none() {
            let block = offset / BLOCK * BLOCK;
            let first = holding(got, block).map_or(block, end);
            let before = first.checked_sub(1).and_then(|at| holding(got, at));
            let before = before.map_or(0, |part| part.1.len() as u64);
            let next = got.iter().map(|part| part.0).filter(|at| *at > offset);
            let until = (offset + into.len() as u64)
                .max(first + (2 * before).clamp(LEAST, LONGEST))
                .min(next.min().unwrap_or(size));
            let on =
                run_before(got, first) >= LONGEST && self.from.wish.started.load(Ordering::Relaxed);
            got.push(self.part((first, offset), until - 1, on, goes_on)?);
            let held = |got: &[Part]| got.iter().map(|part| part.1.len() as u64).sum::<u64>();
            while got.len() > self.stays + 1 && held(&got[self.stays..]) > HELD {
                got.remove(self.stays);
            }
        }
        let Some((first, bytes)) = holding(got, offset) else {
            return Err(io::Error::other("no such part"));
        };
        let from = usize::try_from(offset - first).map_err(io::Error::other)?;
        let count = into.len().min(bytes.len() - from);
        into[..count].copy_from_slice(&bytes[from..from + count]);
        Ok(count)
    }
}

/// Where the index of an MP4 or a QuickTime file is, when it comes after pictures and sound that go
/// on past `begins`, as in most recordings.
fn index_after_the_film(begins: &[u8], size: u64) -> Option<u64> {
    let mut at = 0_u64;
    // A box has its length and its name first.
    loop {
        let start = usize::try_from(at).ok()?;
        let head = begins.get(start..start.checked_add(8)?)?;
        let (length, name) = head.split_at(4);
        if name == b"moov" || (at == 0 && name != b"ftyp" && name != b"wide") {
            return None;
        }
        let length = match u32::from_be_bytes(length.try_into().ok()?) {
            // Longer than that number can say: it is after the name.
            1 => {
                let long = begins.get(start + 8..start + 16)?;
                u64::from_be_bytes(long.try_into().ok()?)
            }
            // To the end of the file, or broken.
            0..8 => return None,
            length => u64::from(length),
        };
        at = at.checked_add(length).filter(|at| *at < size)?;
        if name == b"mdat" {
            return (at >= begins.len() as u64).then_some(at);
        }
    }
}

/// The file is another one now.
fn stale() -> io::Error {
    io::ErrorKind::StaleNetworkFileHandle.into()
}

fn is_stale(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::StaleNetworkFileHandle
}

impl Relayed {
    /// Asks for the bytes from `first` to `last`, or to the end of the file.
    fn asked(&self, first: u64, last: u64) -> io::Result<Answer> {
        let Self { host, path, wish } = self;
        let mut socket = TcpStream::connect(host)?;
        socket.set_read_timeout(Some(LOOKS))?;
        // In one piece: written as it is put together, it would go out word by word.
        let question = format!(
            "GET {path} HTTP/1.1\r\nHost: {host}\r\nRange: bytes={first}-{last}\r\nConnection: close\r\n\r\n"
        );
        socket.write_all(question.as_bytes())?;
        let mut came = Vec::new();
        let mut some = [0; 4 * 1024];
        let ends = loop {
            if let Some(ends) = came.windows(4).position(|four| four == b"\r\n\r\n") {
                break ends;
            }
            let count = next(&mut socket, wish, &mut some)?;
            if count == 0 || came.len() > MOST_SAID {
                return Err(io::Error::other("no answer"));
            }
            came.extend_from_slice(&some[..count]);
        };
        let (told, left) = read(&came[..ends], first, last)?;
        came.drain(..ends + 4);
        Ok(Answer {
            socket,
            wish: Arc::clone(wish),
            told,
            came,
            left,
        })
    }

    /// All of them.
    fn part(&self, first: u64, last: u64) -> io::Result<(Told, Vec<u8>)> {
        let mut answer = self.asked(first, last)?;
        let bytes = answer.take(answer.left)?;
        Ok((answer.told, bytes))
    }
}

impl Answer {
    /// Its next bytes, so many of them.
    fn take(&mut self, count: u64) -> io::Result<Vec<u8>> {
        if count > self.left {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let wanted = usize::try_from(count).map_err(io::Error::other)?;
        let mut some = vec![0; 64 * 1024];
        while self.came.len() < wanted {
            match next(&mut self.socket, &self.wish, &mut some)? {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                more => self.came.extend_from_slice(&some[..more]),
            }
        }
        self.left -= count;
        let rest = self.came.split_off(wanted);
        Ok(std::mem::replace(&mut self.came, rest))
    }
}

/// What comes next, as long as somebody wants it.
fn next(socket: &mut TcpStream, wish: &Wish, some: &mut [u8]) -> io::Result<usize> {
    let mut waited = 0;
    loop {
        let came = socket.read(some);
        if !wish.wanted.load(Ordering::Relaxed) {
            return Err(io::Error::other("nobody wants it any more"));
        }
        match came {
            Ok(count) => {
                wish.came.fetch_add(count as u64, Ordering::Relaxed);
                return Ok(count);
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error)
                if [io::ErrorKind::WouldBlock, io::ErrorKind::TimedOut].contains(&error.kind())
                    && waited < PATIENCE =>
            {
                waited += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

/// What the head of an answer says of the file, and how many bytes follow. An error for a refusal,
/// and where it is not what was asked for.
fn read(head: &[u8], first: u64, last: u64) -> io::Result<(Told, u64)> {
    let other = || io::Error::other("no such part");
    let head = std::str::from_utf8(head).map_err(io::Error::other)?;
    let mut lines = head.split("\r\n");
    match lines.next().and_then(|line| line.split(' ').nth(1)) {
        Some("206") => {}
        // The relay knows that it is another one now, or it has become shorter.
        Some("410" | "416") => return Err(stale()),
        _ => return Err(other()),
    }
    let said: Vec<_> = lines.filter_map(|line| line.split_once(':')).collect();
    let of = |wanted: &str| {
        let found = |(name, _): &&(&str, &str)| name.eq_ignore_ascii_case(wanted);
        said.iter().find(found).map(|(_, value)| value.trim())
    };
    let range = of("content-range").and_then(|range| range.strip_prefix("bytes ")?.split_once('/'));
    let (part, size) = range.ok_or_else(other)?;
    let size: u64 = size.parse().map_err(io::Error::other)?;
    let last = last.min(size.checked_sub(1).ok_or_else(other)?);
    if part != format!("{first}-{last}") {
        return Err(other());
    }
    let state = of("x-talia-file-revision").or_else(|| of("etag"));
    let told = Told {
        size,
        state: state.map(str::to_owned),
        modified: of("last-modified").map(str::to_owned),
    };
    Ok((told, last + 1 - first))
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    /// The first and the last byte of each question.
    type Asked = Arc<Mutex<Vec<(usize, usize)>>>;

    /// A file that can be written anew, and what its server says of its state.
    type Written = Arc<Mutex<(Vec<u8>, Option<&'static str>)>>;

    /// A relay with one file, which notes what it is asked for.
    fn relay(file: Vec<u8>) -> (String, Asked) {
        let (host, asked, _) = relay_of(file, None);
        (host, asked)
    }

    fn relay_of(file: Vec<u8>, state: Option<&'static str>) -> (String, Asked, Written) {
        let file: Written = Arc::new(Mutex::new((file, state)));
        let written = Arc::clone(&file);
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let host = listener.local_addr().expect("its address").to_string();
        let asked = Asked::default();
        let notes = Arc::clone(&asked);
        let answer = move |mut socket: TcpStream| {
            let (file, state) = file.lock().expect("a file").clone();
            {
                let mut head = Vec::new();
                let mut one = [0];
                while !head.ends_with(b"\r\n\r\n") {
                    socket.read_exact(&mut one).expect("a question");
                    head.push(one[0]);
                }
                let head = String::from_utf8(head).expect("words");
                let range = head.split("bytes=").nth(1).expect("a range");
                let range = range.lines().next().expect("a line");
                let (first, last) = range.split_once('-').expect("two ends");
                let first: usize = first.parse().expect("a number");
                let last = last.parse::<usize>().expect("one").min(file.len() - 1);
                notes.lock().expect("notes").push((first, last));
                if first > last {
                    let _gone = write!(socket, "HTTP/1.1 416 Range Not Satisfiable\r\n\r\n");
                    return;
                }
                let size = file.len();
                // Who asked may be gone already.
                let state = state.map(|state| format!("X-Talia-File-Revision: {state}\r\n"));
                let state = state.unwrap_or_default();
                let _gone = write!(
                    socket,
                    "HTTP/1.1 206 Partial Content\r\n{state}content-range: bytes {first}-{last}/{size}\r\n\r\n"
                )
                .and_then(|()| socket.write_all(&file[first..=last]));
            }
        };
        std::thread::spawn(move || {
            for socket in listener.incoming() {
                let answer = answer.clone();
                std::thread::spawn(move || answer(socket.expect("a connection")));
            }
        });
        (host, asked, written)
    }

    fn open(host: String) -> Parts {
        Parts::open(host, "/secret/file.mp4".into(), Arc::default()).expect("it is there")
    }

    fn boxed(name: &[u8; 4], length: u32) -> Vec<u8> {
        let mut bytes = length.to_be_bytes().to_vec();
        bytes.extend_from_slice(name);
        bytes.resize(length as usize, 7);
        bytes
    }

    #[test]
    fn only_the_parts_that_are_read_are_asked_for_and_each_once() {
        // An index at the end, as a recording has it.
        let file = [
            boxed(b"ftyp", 32),
            boxed(b"mdat", 990_000),
            boxed(b"moov", 9_968),
        ]
        .concat();
        let (host, asked) = relay(file.clone());
        let parts = open(host);
        assert_eq!((parts.len(), parts.ext()), (1_000_000, "mp4"));
        let read = |at: usize, count: usize| {
            let mut bytes = vec![0; count];
            let mut done = 0;
            while done < count {
                match parts.read_at((at + done) as u64, &mut bytes[done..]) {
                    Ok(0) => break,
                    Ok(some) => done += some,
                    Err(error) => panic!("{error}"),
                }
            }
            bytes.truncate(done);
            assert_eq!(bytes, file[at..at + done]);
            done
        };
        let mut first = asked.lock().expect("notes").clone();
        first.sort_unstable();
        assert_eq!(first, [(0, 16_383), (16_384, 81_919), (983_040, 999_999)]);
        // The beginning, the index, past the end, and the beginning again: all of it is there.
        assert_eq!(read(0, 4_096), 4_096);
        assert_eq!(read(990_032, 9_968), 9_968);
        assert_eq!(read(999_900, 500), 100);
        assert_eq!(read(48, 9_000), 9_000);
        assert_eq!(asked.lock().expect("notes").len(), 3);
        // Over the end of one part: more of it at once, and then no more questions.
        assert_eq!(read(80_000, 10_000), 10_000);
        assert_eq!(read(80_000, 100_000), 100_000);
        // A place of its own, and up to a part that is there.
        assert_eq!(read(500_000, 100), 100);
        assert_eq!(read(960_000, 40_000), 40_000);
        assert_eq!(
            asked.lock().expect("notes")[3..],
            [(81_920, 212_991), (491_520, 557_055), (950_272, 983_039)]
        );
    }

    #[test]
    fn of_a_long_one_the_first_parts_and_the_latest_are_held() {
        let file: Vec<u8> = { (0..=250).cycle() }.take(6_000_000).collect();
        let (host, asked) = relay(file.clone());
        let parts = open(host);
        parts.from.wish.started.store(true, Ordering::Relaxed);
        let mut bytes = vec![0; 100_000];
        for at in (0..file.len()).step_by(bytes.len()) {
            let mut done = 0;
            while done < bytes.len() {
                let some = parts.read_at((at + done) as u64, &mut bytes[done..]);
                done += some.expect("a part");
            }
            assert_eq!(bytes, file[at..at + bytes.len()]);
        }
        let got = parts.got.lock().expect("parts");
        let rest = got.goes_on.as_ref().map(|(at, rest)| (*at, rest.is_some()));
        assert_eq!(rest, Some((6_000_000, false)), "all of it came");
        let held: usize = got.parts.iter().map(|part| part.1.len()).sum();
        drop(got);
        assert!(held < 4_500_000, "{held}");
        assert_eq!(parts.read_so_far(), 6_000_000);
        // Until it is clear that it is read on and on, part by part. Then all the rest at once.
        assert_eq!(
            asked.lock().expect("notes")[2..],
            [(81_920, 212_991), (212_992, 475_135), (475_136, 5_999_999)]
        );
        let before = asked.lock().expect("notes").len();
        assert!(parts.read_at(10, &mut bytes).is_ok());
        assert_eq!(asked.lock().expect("notes").len(), before, "the beginning");
        assert!(parts.read_at(200_000, &mut bytes).is_ok());
        assert_eq!(asked.lock().expect("notes").len(), before + 1, "came anew");
    }

    /// All of a film, as whoever plays it reads it: sound that lies `apart` bytes from the next, a
    /// little of it with each picture.
    fn play(parts: &Parts, file: &[u8], apart: usize) {
        let read = |at: usize, count: usize| {
            let mut bytes = vec![0; count.min(file.len() - at)];
            let mut done = 0;
            while done < bytes.len() {
                let some = parts.read_at((at + done) as u64, &mut bytes[done..]);
                done += some.expect("a part");
            }
            assert!(bytes == file[at..at + done], "{at}");
        };
        for film in (0..file.len()).step_by(apart) {
            for part in 0..10 {
                read(film + part * apart / 10, apart / 10);
                // The sound of that second lies at its end.
                read(
                    (film + apart - 20_000 + part * 2_000).min(file.len() - 1),
                    2_000,
                );
            }
        }
    }

    #[test]
    fn sound_between_the_pictures_does_not_break_an_answer_off() {
        let file: Vec<u8> = { (0..=250).cycle() }.take(20_000_000).collect();
        for apart in [200_000, 1_000_000, 2_000_000] {
            let (host, asked) = relay(file.clone());
            let parts = open(host);
            parts.from.wish.started.store(true, Ordering::Relaxed);
            play(&parts, &file, apart);
            let asked = asked.lock().expect("notes");
            let long = asked
                .iter()
                .filter(|(first, last)| last - first > 1_000_000);
            // Eight MB each.
            assert_eq!(long.count(), 3, "{apart}: {asked:?}");
            // And the sound of each second at most.
            assert!(asked.len() <= 8 + file.len() / apart, "{apart}: {asked:?}");
        }
    }

    #[test]
    fn the_rest_of_an_answer_that_ends_before_what_is_read_is_not_taken_for_it() {
        let file: Vec<u8> = { (0..=250).cycle() }.take(3_000_000).collect();
        let (host, _) = relay(file.clone());
        let parts = open(host);
        parts.from.wish.started.store(true, Ordering::Relaxed);
        // It ends within a block, and the byte that is read is in the same one, after its end.
        let (from, end) = (1_000_000, 1_020_000);
        let answer = parts.from.asked(from, end - 1).expect("an answer");
        parts.got.lock().expect("parts").goes_on = Some((from, Some(answer)));
        for at in [end + 1_000, from, end - 1, end] {
            let mut byte = [0];
            let count = parts.read_at(at, &mut byte).expect("a part");
            let there = usize::try_from(at).expect("a place");
            assert_eq!((count, byte[0]), (1, file[there]), "{at}");
        }
        assert!(!parts.broke());
    }

    #[test]
    fn an_answer_that_breaks_off_in_the_middle_is_asked_for_again() {
        let file: Vec<u8> = { (0..=250).cycle() }.take(6_000_000).collect();
        let (whole, asked) = relay(file.clone());
        // Between them, a line that gives no more than this of any answer.
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let host = listener.local_addr().expect("its address").to_string();
        std::thread::spawn(move || {
            let cuts = |mut socket: TcpStream, whole: &str| {
                let mut there = TcpStream::connect(whole).expect("a relay");
                let mut question = Vec::new();
                while !question.ends_with(b"\r\n\r\n") {
                    let mut one = [0];
                    socket.read_exact(&mut one).expect("a question");
                    question.push(one[0]);
                }
                there.write_all(&question).expect("it is passed on");
                let _gone = io::copy(&mut there.take(1_000_000), &mut socket);
            };
            for socket in listener.incoming() {
                let whole = whole.clone();
                std::thread::spawn(move || cuts(socket.expect("a connection"), &whole));
            }
        });
        let parts = open(host);
        parts.from.wish.started.store(true, Ordering::Relaxed);
        play(&parts, &file, 6_000_000);
        assert!(!parts.broke());
        assert!(asked.lock().expect("notes").len() > 6);
    }

    #[test]
    fn a_file_that_is_written_anew_while_it_plays_is_seen_with_the_next_answer() {
        let (host, _, written) = relay_of(vec![1; 20_000_000], Some("1"));
        let parts = open(host);
        parts.from.wish.started.store(true, Ordering::Relaxed);
        let mut at = 0;
        let end = loop {
            match parts.read_at(at, &mut [0; 100_000]) {
                Ok(0) | Err(_) => break at,
                Ok(some) => at += some as u64,
            }
            if at > 1_000_000 {
                written.lock().expect("a file").1 = Some("2");
            }
        };
        assert!(parts.changed());
        assert!(end < 1_000_000 + ANSWER, "{end}");
    }

    #[test]
    fn of_one_that_nobody_has_started_only_what_is_read_is_asked_for() {
        let (host, asked) = relay(vec![1; 3_000_000]);
        let parts = open(host);
        let mut at = 0;
        while at < 1_500_000 {
            let some = parts.read_at(at, &mut [0; 100_000]);
            at += some.expect("a part") as u64;
        }
        let asked = asked.lock().expect("notes");
        let most = asked.iter().map(|(first, last)| last + 1 - first).max();
        assert_eq!(most, Some(262_144));
    }

    #[test]
    fn a_part_that_cannot_be_had_is_told_until_somebody_tries_again() {
        let (host, _) = relay(vec![1; 1_000_000]);
        let parts = open(host);
        let mut bytes = [0; 10];
        parts.from.wish.wanted.store(false, Ordering::Relaxed);
        assert!(parts.read_at(500_000, &mut bytes).is_err());
        assert!(parts.broke());
        parts.mend();
        assert!(!parts.broke());
        parts.from.wish.wanted.store(true, Ordering::Relaxed);
        assert!(parts.read_at(500_000, &mut bytes).is_ok());
        assert!(!parts.broke());
    }

    #[test]
    fn an_index_is_looked_for_only_behind_a_film_that_goes_on() {
        let of = |boxes: &[Vec<u8>], size: u64| index_after_the_film(&boxes.concat(), size);
        let ftyp = || boxed(b"ftyp", 24);
        let film = |length: u32| {
            let mut head = length.to_be_bytes().to_vec();
            head.extend_from_slice(b"mdat");
            head
        };
        assert_eq!(of(&[ftyp(), film(5_000)], 9_000), Some(5_024));
        let free = boxed(b"free", 16);
        assert_eq!(of(&[ftyp(), free, film(5_000)], 9_000), Some(5_040));
        assert_eq!(of(&[ftyp(), boxed(b"moov", 64), film(5_000)], 9_000), None);
        // To the end of the file, past it, and no such file at all.
        assert_eq!(of(&[ftyp(), film(0)], 9_000), None);
        assert_eq!(of(&[ftyp(), film(50_000)], 9_000), None);
        assert_eq!(of(&[b"\x1a\x45\xdf\xa3 matroska".to_vec()], 9_000), None);
        assert_eq!(of(&[Vec::new()], 9_000), None);
        // A length of more than four bytes.
        let mut long = film(1);
        long.extend_from_slice(&6_000_000_000_u64.to_be_bytes());
        assert_eq!(of(&[ftyp(), long], 7_000_000_000), Some(6_000_000_024));
        let mut wrong = film(1);
        wrong.extend_from_slice(&u64::MAX.to_be_bytes());
        assert_eq!(of(&[ftyp(), wrong], 9_000), None);
    }

    #[test]
    fn a_refusal_and_half_an_answer_are_no_part() {
        let good = b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-3/4\r\nETag: \"a\"";
        let (told, count) = read(good, 0, 9).expect("a part");
        assert_eq!((told.size, count), (4, 4));
        assert_eq!(told.state.as_deref(), Some("\"a\""));
        assert!(read(good, 1, 9).is_err());
        let refused = |head: &[u8]| read(head, 0, 9).expect_err("no part");
        assert!(!is_stale(&refused(b"HTTP/1.1 502 Bad Gateway")));
        assert!(!is_stale(&refused(b"HTTP/1.1 200 OK\r\ncontent-length: 4")));
        assert!(is_stale(&refused(b"HTTP/1.1 410 Gone")));

        // It says ten and brings four.
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let host = listener.local_addr().expect("its address").to_string();
        std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().expect("a connection");
            let _asked = socket.read(&mut [0; 1024]);
            let _gone = socket.write_all(
                b"HTTP/1.1 206 Partial Content\r\ncontent-range: bytes 0-9/10\r\n\r\nabcd",
            );
        });
        assert!(Parts::open(host, "/secret/file.mp4".into(), Arc::default()).is_err());
    }

    /// Of a file that is written anew once its beginning was read: whether that is seen when it is
    /// looked at again, and by whoever reads on.
    fn seen(
        state: [Option<&'static str>; 2],
        now: impl FnOnce(&mut Vec<u8>),
    ) -> (bool, bool, bool) {
        let file: Vec<u8> = { (0..=250).cycle() }.take(1_000_000).collect();
        let (host, _, written) = relay_of(file, state[0]);
        let (looks, reads) = (open(host.clone()), open(host));
        {
            let mut file = written.lock().expect("a file");
            now(&mut file.0);
            file.1 = state[1];
        }
        looks.look_again();
        let read = reads.read_at(500_000, &mut [0; 10]);
        assert_eq!(read.is_err(), reads.changed());
        assert_eq!(reads.broke(), reads.changed());
        (looks.changed(), reads.changed(), read.is_ok())
    }

    #[test]
    fn a_file_that_is_written_anew_is_not_read_from_two_states() {
        let same = |_: &mut Vec<u8>| {};
        let grows = |file: &mut Vec<u8>| file.extend([1; 5_000]);
        let shorter = |file: &mut Vec<u8>| file.truncate(400_000);
        assert_eq!(seen([Some("1"), Some("1")], same), (false, false, true));
        assert_eq!(seen([None, None], same), (false, false, true));
        assert_eq!(seen([Some("1"), Some("2")], same), (true, true, false));
        assert_eq!(seen([None, None], grows), (true, true, false));
        assert_eq!(seen([Some("1"), Some("2")], grows), (true, true, false));
        assert!(seen([None, None], shorter).0);
    }

    #[test]
    fn one_of_the_same_size_whose_server_says_no_state_is_known_by_its_beginning() {
        let another = |file: &mut Vec<u8>| file.fill(9);
        // Who only reads on cannot see it: so it is looked at when it is started.
        assert_eq!(seen([None, None], another), (true, false, true));
        let in_the_middle = |file: &mut Vec<u8>| file[500_000..600_000].fill(9);
        assert_eq!(seen([None, None], in_the_middle), (false, false, true));
    }

    #[test]
    fn one_whose_index_is_at_its_end_is_known_by_that_too() {
        let film = |last: u8| {
            let mut index = boxed(b"moov", 9_968);
            index[9_967] = last;
            [boxed(b"ftyp", 32), boxed(b"mdat", 990_000), index].concat()
        };
        let (host, _, written) = relay_of(film(1), None);
        let parts = open(host);
        parts.look_again();
        assert!(!parts.changed());
        written.lock().expect("a file").0 = film(2);
        parts.look_again();
        assert!(parts.changed());
    }

    #[test]
    fn one_that_cannot_be_asked_now_is_not_another_one() {
        let parts = Parts::of_nothing();
        parts.look_again();
        assert!(!parts.changed() && !parts.broke());
    }
}
