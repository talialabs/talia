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
/// So much is held of what is read after the first parts, the latest. The relay itself keeps what
/// came from another machine, and any other file is on this one.
const HELD: u64 = 4 * 1024 * 1024;
/// How often one that waits for bytes looks whether anybody still wants them.
const LOOKS: Duration = Duration::from_millis(250);
/// And for how long it waits: as the relay waits for the server.
const PATIENCE: u32 = 120;

/// Where a part begins, and its bytes.
type Part = (u64, Vec<u8>);

pub(super) struct Parts {
    from: Relayed,
    ending: String,
    size: u64,
    /// The first parts, which stay, and then the latest.
    got: Mutex<Vec<Part>>,
    stays: usize,
    read: AtomicU64,
    broke: AtomicBool,
}

struct Relayed {
    host: String,
    path: String,
    wanted: Arc<AtomicBool>,
}

fn end((first, bytes): &Part) -> u64 {
    first + bytes.len() as u64
}

fn holding(got: &[Part], at: u64) -> Option<&Part> {
    got.iter().find(|part| (part.0..end(part)).contains(&at))
}

impl Parts {
    pub(super) fn open(host: String, path: String, wanted: Arc<AtomicBool>) -> io::Result<Self> {
        let from = Relayed { host, path, wanted };
        let (size, begins) = from.asked(0, BLOCK - 1)?;
        let index = index_after_the_film(&begins, size);
        let mut got = vec![(0, begins)];
        if size > BLOCK {
            let get = |first: u64| Some((first, from.asked(first, first + LEAST - 1).ok()?.1));
            // What does not come here is asked for again when it is read.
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
        let name = from.path.rsplit('/').next().unwrap_or_default();
        let ending = name.rsplit_once('.').map(|(_, ending)| ending.to_owned());
        Ok(Self {
            from,
            ending: ending.unwrap_or_default(),
            size,
            stays: got.len(),
            read: AtomicU64::new(got.iter().map(|part| part.1.len() as u64).sum()),
            got: Mutex::new(got),
            broke: AtomicBool::new(false),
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

    fn part(&self, first: u64, last: u64) -> io::Result<Vec<u8>> {
        let part = self.from.asked(first, last);
        self.broke.store(part.is_err(), Ordering::Relaxed);
        let bytes = part?.1;
        (self.read).fetch_add(bytes.len() as u64, Ordering::Relaxed);
        Ok(bytes)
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
                wanted: Arc::new(AtomicBool::new(true)),
            },
            ending: "mp4".into(),
            size: 1_000,
            got: Mutex::default(),
            stays: 0,
            read: AtomicU64::new(0),
            broke: AtomicBool::new(false),
        }
    }
}

impl ByteStream for Parts {
    fn len(&self) -> u64 {
        self.size
    }

    /// `GStreamer` looks for itself what it is, and first for what its ending says.
    fn mime(&self) -> &str {
        ""
    }

    fn ext(&self) -> &str {
        &self.ending
    }

    fn read_at(&self, offset: u64, into: &mut [u8]) -> io::Result<usize> {
        if offset >= self.size || into.is_empty() {
            return Ok(0);
        }
        let mut got = self.got.lock().unwrap_or_else(PoisonError::into_inner);
        if holding(&got, offset).is_none() {
            let block = offset / BLOCK * BLOCK;
            let first = holding(&got, block).map_or(block, end);
            let before = first.checked_sub(1).and_then(|at| holding(&got, at));
            let more = before.map_or(0, |part| 2 * part.1.len() as u64);
            let next = got.iter().map(|part| part.0).filter(|at| *at > offset);
            let until = (offset + into.len() as u64)
                .max(first + more.clamp(LEAST, LONGEST))
                .min(next.min().unwrap_or(self.size));
            got.push((first, self.part(first, until - 1)?));
            let held = |got: &[Part]| got.iter().map(|part| part.1.len() as u64).sum::<u64>();
            while got.len() > self.stays + 1 && held(&got[self.stays..]) > HELD {
                got.remove(self.stays);
            }
        }
        let Some((first, bytes)) = holding(&got, offset) else {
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

impl Relayed {
    /// The size of the file, and its bytes from `first` to `last` or to its end.
    fn asked(&self, first: u64, last: u64) -> io::Result<(u64, Vec<u8>)> {
        let Self { host, path, wanted } = self;
        let mut socket = TcpStream::connect(host)?;
        socket.set_read_timeout(Some(LOOKS))?;
        write!(
            socket,
            "GET {path} HTTP/1.1\r\nHost: {host}\r\nRange: bytes={first}-{last}\r\nConnection: close\r\n\r\n"
        )?;
        let mut answer = Vec::new();
        let mut waited = 0;
        let mut some = vec![0; 64 * 1024];
        loop {
            match socket.read(&mut some) {
                Ok(0) => break,
                Ok(count) => {
                    answer.extend_from_slice(&some[..count]);
                    waited = 0;
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error)
                    if [io::ErrorKind::WouldBlock, io::ErrorKind::TimedOut]
                        .contains(&error.kind())
                        && waited < PATIENCE =>
                {
                    waited += 1;
                }
                Err(error) => return Err(error),
            }
            if !wanted.load(Ordering::Relaxed) {
                return Err(io::Error::other("nobody wants it any more"));
            }
        }
        read(&answer, first, last).ok_or_else(|| io::Error::other("no such part"))
    }
}

/// The size and the bytes out of a whole answer. None for a refusal, and where some are missing.
fn read(answer: &[u8], first: u64, last: u64) -> Option<(u64, Vec<u8>)> {
    let ends = answer.windows(4).position(|four| four == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&answer[..ends]).ok()?;
    let mut lines = head.split("\r\n");
    if lines.next()?.split(' ').nth(1)? != "206" {
        return None;
    }
    let told = lines.find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("content-range").then_some(value)
    })?;
    let (part, size) = told.trim().strip_prefix("bytes ")?.split_once('/')?;
    let size: u64 = size.parse().ok()?;
    let last = last.min(size.checked_sub(1)?);
    let bytes = &answer[ends + 4..];
    let whole = part == format!("{first}-{last}") && bytes.len() as u64 == last + 1 - first;
    whole.then(|| (size, bytes.to_vec()))
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    /// The first and the last byte of each question.
    type Asked = Arc<Mutex<Vec<(usize, usize)>>>;

    /// A relay with one file, which notes what it is asked for.
    fn relay(file: Vec<u8>) -> (String, Asked) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let host = listener.local_addr().expect("its address").to_string();
        let asked = Asked::default();
        let notes = Arc::clone(&asked);
        std::thread::spawn(move || {
            for socket in listener.incoming() {
                let mut socket = socket.expect("a connection");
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
                let size = file.len();
                // Who asked may be gone already.
                let _gone = write!(
                    socket,
                    "HTTP/1.1 206 Partial Content\r\ncontent-range: bytes {first}-{last}/{size}\r\n\r\n"
                )
                .and_then(|()| socket.write_all(&file[first..=last]));
            }
        });
        (host, asked)
    }

    fn open(host: String) -> Parts {
        let wanted = Arc::new(AtomicBool::new(true));
        Parts::open(host, "/secret/file.mp4".into(), wanted).expect("it is there")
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
        let held: usize = got.iter().map(|part| part.1.len()).sum();
        drop(got);
        assert!(held < 4_500_000, "{held}");
        assert_eq!(parts.read_so_far(), 6_000_000);
        let before = asked.lock().expect("notes").len();
        assert!(parts.read_at(10, &mut bytes).is_ok());
        assert_eq!(asked.lock().expect("notes").len(), before, "the beginning");
        assert!(parts.read_at(200_000, &mut bytes).is_ok());
        assert_eq!(asked.lock().expect("notes").len(), before + 1, "came anew");
    }

    #[test]
    fn a_part_that_cannot_be_had_is_told_until_somebody_tries_again() {
        let (host, _) = relay(vec![1; 1_000_000]);
        let parts = open(host);
        let mut bytes = [0; 10];
        parts.from.wanted.store(false, Ordering::Relaxed);
        assert!(parts.read_at(500_000, &mut bytes).is_err());
        assert!(parts.broke());
        parts.mend();
        assert!(!parts.broke());
        parts.from.wanted.store(true, Ordering::Relaxed);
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
        let good = b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-3/4\r\n\r\nabcd";
        assert_eq!(read(good, 0, 9), Some((4, b"abcd".to_vec())));
        assert_eq!(read(&good[..good.len() - 1], 0, 9), None);
        assert_eq!(read(good, 1, 9), None);
        assert_eq!(read(b"HTTP/1.1 502 Bad Gateway\r\n\r\n", 0, 9), None);
        let whole = b"HTTP/1.1 200 OK\r\ncontent-length: 4\r\n\r\nabcd";
        assert_eq!(read(whole, 0, 9), None);
    }
}
