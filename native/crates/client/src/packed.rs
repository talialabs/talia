//! What a server sends packed: its socket (`permessage-deflate`, RFC 7692) and its JSON (gzip).
//!
//! `tungstenite` knows no extensions. So [`Unpacked`] stands under it and turns each packed message
//! into ordinary frames, piece by piece as it is read: `tungstenite` joins them and holds them to its
//! own limit, so a small message that unpacks to an endless one ends the connection there, as a large
//! one does. What this app sends goes unpacked, which the extension allows.
//!
//! Nothing is asked for on this computer: packing costs more there than the bytes do.

use std::io::{self, Read as _};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll, ready};

use flate2::{Decompress, FlushDecompress, Status};
use hyper::body::Bytes;
use hyper::header::{self, HeaderMap};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// What the app asks for. Nothing of its own is packed, so the server need not remember any of it.
pub(crate) const OFFER: &str = "permessage-deflate; client_no_context_takeover";

/// Whether the server packs what it sends on the socket. One that does not know how says nothing.
pub(crate) fn is_agreed(answer: &HeaderMap) -> Result<bool, String> {
    let mut all = answer.get_all(header::SEC_WEBSOCKET_EXTENSIONS).iter();
    let Some(one) = all.next() else {
        return Ok(false);
    };
    let mut parts = one.to_str().unwrap_or_default().split(';').map(str::trim);
    let is_known = |term: &str| {
        let (name, value) = term.split_once('=').unwrap_or((term, ""));
        match name.trim() {
            "server_no_context_takeover" | "client_no_context_takeover" => value.is_empty(),
            // A smaller window is read with the largest one too.
            "server_max_window_bits" => {
                let bits = value.trim().trim_matches('"').parse();
                bits.is_ok_and(|bits: u8| (8..=15).contains(&bits))
            }
            _ => false,
        }
    };
    if all.next().is_none() && parts.next() == Some("permessage-deflate") && parts.all(is_known) {
        Ok(true)
    } else {
        Err("The server packs its messages in a way that was not asked for.".to_owned())
    }
}

const CONTINUATION: u8 = 0;
const TEXT: u8 = 1;
const BINARY: u8 = 2;
const CONTROL: u8 = 0x08;
const PACKED: u8 = 0x40;
const LAST: u8 = 0x80;
const MASKED: u8 = 0x80;
/// Ends the last block of every packed message, and is left off the wire.
const TRAILER: [u8; 4] = [0, 0, 0xff, 0xff];
/// So much is read at once, and so much is unpacked at once.
const PIECE: usize = 32 * 1024;

/// Where in the server's frames the reading is.
enum At {
    Head,
    /// So many bytes of a frame that passes as it is.
    Passing(u64),
    /// So many of one that is unpacked, and whether its message ends with it.
    Packed(u64, bool),
    /// So many of [`TRAILER`] are read.
    Trailer(usize),
}

/// The packed message that is under way.
struct Message {
    /// Of the next frame that is made of it.
    opcode: u8,
    /// Its blocks said themselves that they are over.
    is_over: bool,
}

/// A connection whose reader gets the server's messages unpacked.
pub(crate) struct Unpacked<S> {
    under: S,
    inflate: Decompress,
    at: At,
    message: Option<Message>,
    /// What came and is not looked at yet: from `taken` to `came`.
    input: Box<[u8]>,
    taken: usize,
    came: usize,
    /// What is ready for the reader, from `given` on.
    ready: Vec<u8>,
    given: usize,
    piece: Box<[u8]>,
    /// The bytes as they came, of all that is given on.
    count: Arc<AtomicU64>,
}

fn broken(why: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

impl<S> Unpacked<S> {
    pub(crate) fn new(under: S, count: Arc<AtomicU64>) -> Self {
        Self {
            under,
            inflate: Decompress::new(false),
            at: At::Head,
            message: None,
            input: vec![0; PIECE].into(),
            taken: 0,
            came: 0,
            ready: Vec::new(),
            given: 0,
            piece: vec![0; PIECE].into(),
            count,
        }
    }

    /// Goes on with what came. False when more has to come first.
    fn step(&mut self) -> io::Result<bool> {
        match self.at {
            At::Head => self.head(),
            At::Passing(0) | At::Packed(0, false) => {
                self.at = At::Head;
                Ok(true)
            }
            At::Packed(0, true) => {
                self.at = At::Trailer(0);
                Ok(true)
            }
            At::Passing(left) => {
                let part = self.part(left);
                self.ready.extend_from_slice(&self.input[part.clone()]);
                self.taken = part.end;
                self.at = At::Passing(left - part.len() as u64);
                Ok(!part.is_empty())
            }
            At::Packed(left, last) => {
                let part = self.part(left);
                if part.is_empty() {
                    return Ok(false);
                }
                let message = self.message.as_mut();
                let input = &self.input[part];
                let (used, made) = unpack(&mut self.inflate, message, input, &mut self.piece)?;
                self.give(made);
                self.taken += used;
                self.at = At::Packed(left - used as u64, last);
                Ok(true)
            }
            At::Trailer(read) => {
                let message = self.message.as_mut();
                let input = &TRAILER[read..];
                let (used, made) = unpack(&mut self.inflate, message, input, &mut self.piece)?;
                self.give(made);
                self.at = At::Trailer(read + used);
                // A full piece may have more behind it.
                if read + used == TRAILER.len() && made < self.piece.len() {
                    self.end();
                }
                Ok(true)
            }
        }
    }

    /// Where in the input the next bytes of a frame are that has `left` more.
    fn part(&self, left: u64) -> std::ops::Range<usize> {
        let here = self.came - self.taken;
        let length = usize::try_from(left).map_or(here, |left| left.min(here));
        self.taken..self.taken + length
    }

    fn head(&mut self) -> io::Result<bool> {
        let came = &self.input[self.taken..self.came];
        let &[first, second, ..] = came else {
            return Ok(false);
        };
        let size = match second & !MASKED {
            126 => 4,
            127 => 10,
            _ => 2,
        };
        let Some(head) = came.get(..size) else {
            return Ok(false);
        };
        let length = match &head[2..] {
            [] => u64::from(second & !MASKED),
            long => { long.iter() }.fold(0, |all, byte| (all << 8) | u64::from(*byte)),
        };
        // The reader would refuse it as well, but what follows could not be told apart here.
        if second & MASKED != 0 {
            return Err(broken("The server masked a message."));
        }
        let (opcode, is_packed) = (first & 0x0f, first & PACKED != 0);
        let is_part = opcode == CONTINUATION && self.message.is_some();
        let is_new = is_packed && matches!(opcode, TEXT | BINARY);
        if opcode & CONTROL == 0 && self.message.is_some() && (!is_part || is_packed) {
            return Err(broken("The server mixed two messages."));
        }
        if is_new {
            self.message = Some(Message {
                opcode,
                is_over: false,
            });
        }
        self.at = if is_new || is_part {
            At::Packed(length, first & LAST != 0)
        } else {
            // Whatever is wrong with it, the reader says.
            self.ready.extend_from_slice(head);
            At::Passing(length)
        };
        self.taken += size;
        Ok(true)
    }

    /// Gives on what was unpacked into the piece.
    fn give(&mut self, made: usize) {
        if made > 0 {
            self.frame(0, made);
        }
    }

    /// A frame with the first `length` bytes of the piece.
    fn frame(&mut self, last: u8, length: usize) {
        let opcode = self.message.as_mut().map_or(CONTINUATION, |message| {
            std::mem::replace(&mut message.opcode, CONTINUATION)
        });
        self.ready.push(last | opcode);
        match u8::try_from(length) {
            Ok(short @ 0..126) => self.ready.push(short),
            _ => {
                self.ready.push(127);
                self.ready.extend_from_slice(&(length as u64).to_be_bytes());
            }
        }
        self.ready.extend_from_slice(&self.piece[..length]);
    }

    /// The message is unpacked: the reader gets an empty last frame.
    fn end(&mut self) {
        self.frame(LAST, 0);
        if self.message.take().is_some_and(|message| message.is_over) {
            self.inflate.reset(false);
        }
        self.at = At::Head;
    }
}

/// Unpacks some of `input` into `piece`: how much was read, and how much was written.
fn unpack(
    inflate: &mut Decompress,
    message: Option<&mut Message>,
    input: &[u8],
    piece: &mut [u8],
) -> io::Result<(usize, usize)> {
    let bad = || broken("The server's message cannot be unpacked.");
    let message = message.ok_or_else(bad)?;
    if message.is_over {
        return Ok((input.len(), 0));
    }
    let (read, wrote) = (inflate.total_in(), inflate.total_out());
    let status = inflate
        .decompress(input, piece, FlushDecompress::Sync)
        .map_err(|_| bad())?;
    let read = usize::try_from(inflate.total_in() - read).map_err(|_| bad())?;
    let wrote = usize::try_from(inflate.total_out() - wrote).map_err(|_| bad())?;
    message.is_over = status == Status::StreamEnd;
    if read == 0 && wrote == 0 && !input.is_empty() && !message.is_over {
        return Err(bad());
    }
    Ok((read, wrote))
}

impl<S: AsyncRead + Unpin> AsyncRead for Unpacked<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        loop {
            if this.given < this.ready.len() {
                let ready = &this.ready[this.given..];
                let length = ready.len().min(buf.remaining());
                buf.put_slice(&ready[..length]);
                this.given += length;
                return Poll::Ready(Ok(()));
            }
            this.ready.clear();
            this.given = 0;
            // Not when they are read, which is further than the message that the reader gets next.
            let before = this.taken;
            let went_on = this.step()?;
            let taken = (this.taken - before) as u64;
            this.count.fetch_add(taken, Ordering::Relaxed);
            if went_on {
                continue;
            }
            // At most the beginning of a head is left.
            this.input.copy_within(this.taken..this.came, 0);
            this.came -= this.taken;
            this.taken = 0;
            let mut more = ReadBuf::new(&mut this.input[this.came..]);
            ready!(Pin::new(&mut this.under).poll_read(cx, &mut more))?;
            let more = more.filled().len();
            if more == 0 {
                return Poll::Ready(Ok(()));
            }
            this.came += more;
        }
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Unpacked<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().under).poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().under).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().under).poll_shutdown(cx)
    }
}

/// The body of an answer that was asked for with `accept-encoding: gzip`, of at most `largest` bytes
/// also when it is unpacked.
pub(crate) async fn body(
    encoding: Option<&header::HeaderValue>,
    body: Bytes,
    largest: usize,
) -> io::Result<Bytes> {
    match encoding.map(header::HeaderValue::as_bytes) {
        None | Some(b"identity") => return Ok(body),
        Some(b"gzip") => {}
        Some(_) => return Err(broken("It is packed in a way that was not asked for.")),
    }
    // A long thread takes a moment.
    let unpacking = tokio::task::spawn_blocking(move || {
        let mut all = Vec::new();
        let limit = largest as u64 + 1;
        flate2::read::GzDecoder::new(&body[..])
            .take(limit)
            .read_to_end(&mut all)?;
        if all.len() > largest {
            return Err(broken("It is too large."));
        }
        Ok(all.into())
    });
    unpacking.await.map_err(io::Error::other)?
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use flate2::write::GzEncoder;
    use flate2::{Compress, Compression, FlushCompress};
    use futures_util::StreamExt as _;
    use hyper::header::HeaderValue;
    use tokio::io::AsyncWriteExt as _;
    use tokio_tungstenite::WebSocketStream;
    use tokio_tungstenite::tungstenite::error::CapacityError;
    use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
    use tokio_tungstenite::tungstenite::{Error, Message as Frame};

    use super::*;

    fn frame(first: u8, body: &[u8]) -> Vec<u8> {
        let mut frame = vec![first];
        match u8::try_from(body.len()) {
            Ok(short @ 0..126) => frame.push(short),
            _ => match u16::try_from(body.len()) {
                Ok(length) => {
                    frame.push(126);
                    frame.extend(length.to_be_bytes());
                }
                Err(_) => {
                    frame.push(127);
                    frame.extend((body.len() as u64).to_be_bytes());
                }
            },
        }
        frame.extend(body);
        frame
    }

    /// As a server packs one message after the other.
    fn pack(with: &mut Compress, text: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(text.len() + 1024);
        with.compress_vec(text, &mut out, FlushCompress::Sync)
            .unwrap();
        assert!(out.ends_with(&TRAILER) && out.len() < out.capacity());
        out.truncate(out.len() - TRAILER.len());
        out
    }

    fn packer() -> Compress {
        Compress::new(Compression::default(), false)
    }

    /// What the app hears of these bytes, which come so many at a time.
    async fn heard(bytes: Vec<u8>, by: usize, largest: usize) -> Vec<Result<Frame, Error>> {
        let (near, mut far) = tokio::io::duplex(by);
        let sending = tokio::spawn(async move {
            // The app may have hung up.
            let _ = far.write_all(&bytes).await;
            let _ = far.shutdown().await;
            // Until the app is done with it.
            let _ = tokio::io::copy(&mut far, &mut tokio::io::sink()).await;
        });
        let config = WebSocketConfig::default().max_message_size(Some(largest));
        let under = Unpacked::new(near, Arc::default());
        let socket = WebSocketStream::from_raw_socket(under, Role::Client, Some(config)).await;
        let mut heard: Vec<_> = socket.collect().await;
        sending.await.unwrap();
        // The other end went without a word.
        if matches!(heard.last(), Some(Err(Error::Protocol(_)))) && largest == PLENTY {
            heard.pop();
        }
        heard
    }

    const PLENTY: usize = 64 << 20;

    fn texts(heard: Vec<Result<Frame, Error>>) -> Vec<String> {
        let text = |one: Result<Frame, Error>| match one.unwrap() {
            Frame::Text(text) => text.to_string(),
            other => format!("{other:?}"),
        };
        heard.into_iter().map(text).collect()
    }

    fn long() -> String {
        (0..9_000)
            .map(|at| format!("{{\"line\":{at},\"söme\":\"{}\"}}", at * 7919 % 1013))
            .collect()
    }

    #[tokio::test]
    async fn a_message_is_counted_as_long_as_it_was_on_the_line() {
        let mut with = packer();
        let one = frame(LAST | PACKED | TEXT, &pack(&mut with, long().as_bytes()));
        let two = frame(LAST | PACKED | TEXT, &pack(&mut with, b"two"));
        let (near, mut far) = tokio::io::duplex(1 << 20);
        far.write_all(&[&one[..], &two].concat()).await.unwrap();
        let count = Arc::new(AtomicU64::new(0));
        let under = Unpacked::new(near, Arc::clone(&count));
        let mut socket = WebSocketStream::from_raw_socket(under, Role::Client, None).await;
        assert_eq!(socket.next().await.unwrap().unwrap().len(), long().len());
        // Both have been read, but only the first was handed on.
        assert_eq!(count.load(Ordering::Relaxed), one.len() as u64);
        socket.next().await.unwrap().unwrap();
        assert_eq!(
            count.load(Ordering::Relaxed),
            (one.len() + two.len()) as u64
        );
    }

    #[tokio::test]
    async fn packed_messages_are_read_as_they_were_written() {
        let long = long();
        let mut with = packer();
        let mut bytes = frame(LAST | PACKED | TEXT, &pack(&mut with, b"one"));
        // One that is not packed between two that are, and an empty one.
        bytes.extend(frame(LAST | TEXT, b"two"));
        bytes.extend(frame(LAST | PACKED | TEXT, &[0]));
        // In parts, with a ping between them. It uses again what the first one said.
        let packed = pack(&mut with, long.as_bytes());
        let (start, rest) = packed.split_at(packed.len() / 3);
        bytes.extend(frame(PACKED | TEXT, start));
        bytes.extend(frame(LAST | 0x09, b"there?"));
        bytes.extend(frame(CONTINUATION, b""));
        bytes.extend(frame(LAST | CONTINUATION, rest));
        bytes.extend(frame(LAST | PACKED | TEXT, &pack(&mut with, b"one")));
        for by in [1, 7, 4096, 1 << 20] {
            let heard = texts(heard(bytes.clone(), by, PLENTY).await);
            let [one, two, empty, ping, all, again] = &heard[..] else {
                panic!("{} messages", heard.len());
            };
            assert_eq!((&**one, &**two, &**empty), ("one", "two", ""));
            assert!(ping.starts_with("Ping"), "{ping}");
            assert!(*all == long, "{by} at a time");
            assert_eq!(again, "one");
        }
    }

    #[tokio::test]
    async fn a_message_whose_blocks_say_that_they_end_is_read_and_the_next_one_too() {
        let ended = |text: &[u8]| {
            let mut out = Vec::with_capacity(1024);
            packer()
                .compress_vec(text, &mut out, FlushCompress::Finish)
                .unwrap();
            frame(LAST | PACKED | TEXT, &out)
        };
        let bytes = [ended(b"one"), ended(b"two")].concat();
        assert_eq!(texts(heard(bytes, 5, PLENTY).await), ["one", "two"]);
    }

    /// A few bytes that would be gigabytes.
    #[tokio::test]
    async fn a_message_that_grows_too_large_ends_the_connection() {
        let zeros = pack(&mut packer(), &vec![b'0'; 4 << 20]);
        assert!(zeros.len() < 8192);
        let bytes = frame(LAST | PACKED | TEXT, &zeros);
        let heard = heard(bytes, 1 << 20, 1 << 20).await;
        let [Err(Error::Capacity(CapacityError::MessageTooLong { size, .. }))] = &heard[..] else {
            panic!("{heard:?}");
        };
        // It was not unpacked further than to there.
        assert!(*size <= (1 << 20) + PIECE, "{size}");
    }

    #[tokio::test]
    async fn what_cannot_be_unpacked_ends_the_connection() {
        let good = pack(&mut packer(), b"one");
        let wrong = [
            frame(LAST | PACKED | TEXT, &[0xff; 40]),
            // Another message before this one is over.
            [
                frame(PACKED | TEXT, &good),
                frame(LAST | PACKED | TEXT, &good),
            ]
            .concat(),
            // Only the first part says that it is packed.
            [
                frame(PACKED | TEXT, &good),
                frame(LAST | PACKED | CONTINUATION, &good),
            ]
            .concat(),
            vec![LAST | PACKED | TEXT, MASKED | 1, 0, 0, 0, 0, 0],
        ];
        for bytes in wrong {
            let heard = heard(bytes, 1 << 20, 1 << 20).await;
            assert!(matches!(heard[..], [Err(Error::Io(_))]), "{heard:?}");
        }
    }

    #[test]
    fn only_what_was_asked_for_is_agreed() {
        let answered = |all: &[&'static str]| {
            let mut headers = HeaderMap::new();
            for one in all {
                let name = header::SEC_WEBSOCKET_EXTENSIONS;
                headers.append(name, HeaderValue::from_static(one));
            }
            is_agreed(&headers).ok()
        };
        // An older server, and a proxy that takes the question out.
        assert_eq!(answered(&[]), Some(false));
        for good in [
            "permessage-deflate",
            "permessage-deflate; client_no_context_takeover",
            "permessage-deflate;server_no_context_takeover; server_max_window_bits=12",
            "permessage-deflate; server_max_window_bits=\"9\"",
        ] {
            assert_eq!(answered(&[good]), Some(true), "{good}");
        }
        for bad in [
            "",
            "x-webkit-deflate-frame",
            "permessage-deflate, permessage-deflate",
            "permessage-deflate; server_max_window_bits=16",
            "permessage-deflate; server_max_window_bits",
            "permessage-deflate; client_max_window_bits=12",
        ] {
            assert_eq!(answered(&[bad]), None, "{bad}");
        }
        let twice = ["permessage-deflate", "permessage-deflate"];
        assert_eq!(answered(&twice), None);
    }

    #[tokio::test]
    async fn a_packed_answer_is_read_up_to_the_same_size() {
        let mut packed = GzEncoder::new(Vec::new(), Compression::fast());
        packed.write_all(&[b' '; 5000]).unwrap();
        let packed = Bytes::from(packed.finish().unwrap());
        let gzip = HeaderValue::from_static("gzip");
        let all = body(Some(&gzip), packed.clone(), 5000).await.unwrap();
        assert_eq!(all, [b' '; 5000][..]);
        assert!(body(Some(&gzip), packed.clone(), 4999).await.is_err());
        assert!(body(Some(&gzip), packed.slice(..20), 5000).await.is_err());
        // A server that does not pack.
        assert_eq!(body(None, packed.clone(), 5000).await.unwrap(), packed);
        let other = HeaderValue::from_static("br");
        assert!(body(Some(&other), packed, 5000).await.is_err());
    }
}
