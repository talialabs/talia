//! The server side of a WebSocket (RFC 6455) with `permessage-deflate`
//! (RFC 7692), behaving as the `ws` library upstream's server runs on.
//!
//! `axum`'s own WebSocket has no compression, which upstream negotiates.

use std::future::Future;
use std::io;
use std::time::Duration;

use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress, Status};
use talia_prims::timeout;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};

use crate::connection::{Connection, ConnectionHandle, Frame, Outbound, close_code};

/// The longest message `ws` accepts by default.
pub const MAX_MESSAGE_BYTES: usize = 100 * 1024 * 1024;

/// Without context takeover, `ws` compresses only messages at least this long.
const COMPRESSION_THRESHOLD: usize = 1024;

/// How long `ws` waits for the other side of a close.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(30);

/// Ends every compressed message's last block, and is left off the wire.
const TRAILER: [u8; 4] = [0, 0, 0xff, 0xff];

const EXTENSION: &str = "permessage-deflate";
/// Upstream's is 6. This one takes half the time for 7 % more bytes, so that packing is still faster
/// than sending it all on a line of 600 Mbit/s and not only on one of 350.
const LEVEL: Compression = Compression::new(3);

const CONTINUATION: u8 = 0;
const TEXT: u8 = 1;
const BINARY: u8 = 2;
const CLOSE: u8 = 8;
const PING: u8 = 9;
const PONG: u8 = 10;

/// The terms of `permessage-deflate` on a connection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Deflate {
    pub server_no_context_takeover: bool,
    pub client_no_context_takeover: bool,
    pub server_max_window_bits: Option<u8>,
}

/// The offer is not one a WebSocket server can answer.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("invalid or unacceptable Sec-WebSocket-Extensions header")]
pub(crate) struct BadExtensions;

impl Deflate {
    /// Answers a `Sec-WebSocket-Extensions` offer as `ws` does: the terms and
    /// the response header, or `None` when compression was not offered.
    pub(crate) fn negotiate(offers: &str) -> Result<Option<(Self, String)>, BadExtensions> {
        let mut accepted = None;
        for offer in offers.split(',') {
            let mut fields = offer.split(';').map(str::trim);
            let name = token(fields.next().unwrap_or_default())?;
            let mut terms = Self::default();
            let mut response = EXTENSION.to_owned();
            let mut seen = Vec::new();
            for field in fields {
                let (parameter, value) = match field.split_once('=') {
                    Some((parameter, value)) => (token(parameter)?, Some(unquoted(value)?)),
                    None => (token(field)?, None),
                };
                if name != EXTENSION {
                    continue;
                }
                if seen.contains(&parameter) {
                    return Err(BadExtensions);
                }
                seen.push(parameter);
                let bits = value.map(window_bits).transpose()?;
                match (parameter, bits) {
                    ("server_no_context_takeover", None) => {
                        terms.server_no_context_takeover = true;
                    }
                    ("client_no_context_takeover", None) => {
                        terms.client_no_context_takeover = true;
                    }
                    ("server_max_window_bits", Some(bits)) => {
                        terms.server_max_window_bits = Some(bits);
                    }
                    ("client_max_window_bits", Some(_)) => {}
                    // Offered without a value, it is left out of the answer.
                    ("client_max_window_bits", None) => continue,
                    _ => return Err(BadExtensions),
                }
                response.push_str("; ");
                response.push_str(parameter);
                if let Some(bits) = bits {
                    response.push('=');
                    response.push_str(&bits.to_string());
                }
            }
            // `ws` checks every offer, then takes the first.
            if name == EXTENSION && accepted.is_none() {
                accepted = Some((terms, response));
            }
        }
        Ok(accepted)
    }
}

fn token(text: &str) -> Result<&str, BadExtensions> {
    let valid = !text.is_empty()
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte));
    valid.then_some(text).ok_or(BadExtensions)
}

fn unquoted(value: &str) -> Result<&str, BadExtensions> {
    let value = value
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .unwrap_or(value);
    token(value)
}

fn window_bits(value: &str) -> Result<u8, BadExtensions> {
    value
        .parse()
        .ok()
        .filter(|bits| (8..=15).contains(bits))
        .ok_or(BadExtensions)
}

/// What the other side sent.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Message {
    Text(String),
    Binary(Vec<u8>),
    Ping(Vec<u8>),
    Pong,
    Close(Option<(u16, String)>),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ReadError {
    /// The connection is to be closed with this code.
    #[error("the client broke the WebSocket protocol (close code {0})")]
    Protocol(u16),
    #[error(transparent)]
    Io(#[from] io::Error),
}

const BROKEN: ReadError = ReadError::Protocol(close_code::PROTOCOL_ERROR);

/// A message that has come in part.
struct Partial {
    binary: bool,
    compressed: bool,
    data: Vec<u8>,
}

struct Inflater {
    inflate: Decompress,
    reset: bool,
}

pub(crate) struct Reader<R> {
    io: R,
    inflater: Option<Inflater>,
    partial: Option<Partial>,
    max: usize,
    /// A client masks its frames, a server does not.
    masked: bool,
}

impl<R: AsyncRead + Unpin> Reader<R> {
    pub(crate) fn new(io: R, deflate: Option<Deflate>, max: usize, masked: bool) -> Self {
        let inflater = deflate.map(|terms| Inflater {
            inflate: Decompress::new(false),
            reset: terms.client_no_context_takeover,
        });
        Self {
            io,
            inflater,
            partial: None,
            max,
            masked,
        }
    }

    /// The next message. Not cancel safe.
    pub(crate) async fn read(&mut self) -> Result<Message, ReadError> {
        loop {
            let first = self.io.read_u8().await?;
            let second = self.io.read_u8().await?;
            let fin = first & 0x80 != 0;
            let compressed = first & 0x40 != 0;
            let opcode = first & 0x0f;
            let masked = second & 0x80 != 0;
            if first & 0x30 != 0 || masked != self.masked {
                return Err(BROKEN);
            }
            let control = opcode >= CLOSE;
            let known = matches!(opcode, CONTINUATION | TEXT | BINARY | CLOSE | PING | PONG);
            let starts = matches!(opcode, TEXT | BINARY);
            if !known || (compressed && !(starts && self.inflater.is_some())) {
                return Err(BROKEN);
            }
            let length = match second & 0x7f {
                126 => u64::from(self.io.read_u16().await?),
                127 => self.io.read_u64().await?,
                length => u64::from(length),
            };
            if control {
                if !fin || length > 125 {
                    return Err(BROKEN);
                }
            } else {
                if (opcode == CONTINUATION) != self.partial.is_some() {
                    return Err(BROKEN);
                }
                let so_far = self
                    .partial
                    .as_ref()
                    .map_or(0, |partial| partial.data.len());
                if length > (self.max - so_far.min(self.max)) as u64 {
                    return Err(ReadError::Protocol(close_code::TOO_LARGE));
                }
            }
            let mut mask = [0; 4];
            if masked {
                self.io.read_exact(&mut mask).await?;
            }
            let payload = self.payload(length, mask).await?;
            match opcode {
                PING => return Ok(Message::Ping(payload)),
                PONG => return Ok(Message::Pong),
                CLOSE => return close(&payload),
                _ => {
                    let mut partial = match self.partial.take() {
                        Some(mut partial) => {
                            partial.data.extend_from_slice(&payload);
                            partial
                        }
                        None => Partial {
                            binary: opcode == BINARY,
                            compressed,
                            data: payload,
                        },
                    };
                    if !fin {
                        self.partial = Some(partial);
                        continue;
                    }
                    if partial.compressed {
                        partial.data = self.inflate(partial.data)?;
                    }
                    return if partial.binary {
                        Ok(Message::Binary(partial.data))
                    } else {
                        String::from_utf8(partial.data)
                            .map(Message::Text)
                            .map_err(|_| ReadError::Protocol(close_code::INVALID_DATA))
                    };
                }
            }
        }
    }

    /// Reads a frame's payload, taking memory only as it arrives.
    async fn payload(&mut self, length: u64, mask: [u8; 4]) -> Result<Vec<u8>, ReadError> {
        let mut payload = Vec::with_capacity(usize::try_from(length.min(64 * 1024)).unwrap_or(0));
        (&mut self.io)
            .take(length)
            .read_to_end(&mut payload)
            .await?;
        if (payload.len() as u64) < length {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
        }
        if mask != [0; 4] {
            unmask(&mut payload, mask);
        }
        Ok(payload)
    }

    fn inflate(&mut self, mut data: Vec<u8>) -> Result<Vec<u8>, ReadError> {
        let Some(inflater) = &mut self.inflater else {
            return Err(BROKEN);
        };
        const INVALID: ReadError = ReadError::Protocol(close_code::INVALID_DATA);
        data.extend_from_slice(&TRAILER);
        let mut out = Vec::with_capacity(data.len().saturating_mul(3).min(self.max));
        let mut read = 0;
        loop {
            if out.len() == out.capacity() {
                out.reserve(out.len().max(4096));
            }
            let before = (inflater.inflate.total_in(), out.len());
            let status = inflater
                .inflate
                .decompress_vec(&data[read..], &mut out, FlushDecompress::Sync)
                .map_err(|_| INVALID)?;
            read += usize::try_from(inflater.inflate.total_in() - before.0).unwrap_or(0);
            if out.len() > self.max {
                return Err(ReadError::Protocol(close_code::TOO_LARGE));
            }
            if status == Status::StreamEnd {
                inflater.inflate.reset(false);
                break;
            }
            if out.len() < out.capacity() {
                if read == data.len() {
                    break;
                }
                if (inflater.inflate.total_in(), out.len()) == before {
                    return Err(INVALID);
                }
            }
        }
        if inflater.reset {
            inflater.inflate.reset(false);
        }
        Ok(out)
    }

    /// Discards what else comes, so that the close frame is not lost to a
    /// reset.
    async fn drain(&mut self) {
        let mut buffer = [0; 4096];
        while matches!(self.io.read(&mut buffer).await, Ok(1..)) {}
    }
}

/// Four bytes at a time, which the compiler turns into wide instructions.
fn unmask(payload: &mut [u8], mask: [u8; 4]) {
    let (quads, rest) = payload.as_chunks_mut::<4>();
    for quad in quads {
        quad.iter_mut()
            .zip(mask)
            .for_each(|(byte, key)| *byte ^= key);
    }
    rest.iter_mut()
        .zip(mask)
        .for_each(|(byte, key)| *byte ^= key);
}

fn close(payload: &[u8]) -> Result<Message, ReadError> {
    match payload {
        [] => Ok(Message::Close(None)),
        [_] => Err(BROKEN),
        [high, low, reason @ ..] => {
            let code = u16::from_be_bytes([*high, *low]);
            if !matches!(code, 1000..=1003 | 1007..=1014 | 3000..=4999) {
                return Err(BROKEN);
            }
            let reason = std::str::from_utf8(reason)
                .map_err(|_| ReadError::Protocol(close_code::INVALID_DATA))?;
            Ok(Message::Close(Some((code, reason.to_owned()))))
        }
    }
}

struct Deflater {
    compress: Compress,
    reset: bool,
}

impl Deflater {
    fn new(terms: Deflate) -> Option<Self> {
        let bits = terms.server_max_window_bits.unwrap_or(15);
        // zlib cannot write a raw stream with a window of 8 bits; sending
        // uncompressed is always allowed.
        (bits > 8).then(|| Self {
            compress: Compress::new_with_window_bits(LEVEL, false, bits),
            reset: terms.server_no_context_takeover,
        })
    }

    fn deflate(&mut self, data: &[u8]) -> io::Result<Vec<u8>> {
        let mut out = Vec::with_capacity(data.len() / 4 + 128);
        let mut read = 0;
        loop {
            if out.len() == out.capacity() {
                out.reserve(out.len().max(4096));
            }
            let before = self.compress.total_in();
            self.compress
                .compress_vec(&data[read..], &mut out, FlushCompress::Sync)
                .map_err(io::Error::other)?;
            read += usize::try_from(self.compress.total_in() - before).unwrap_or(0);
            // Room left over means the flush is complete.
            if read == data.len() && out.len() < out.capacity() {
                break;
            }
        }
        if out.ends_with(&TRAILER) {
            out.truncate(out.len() - TRAILER.len());
        }
        if self.reset {
            self.compress.reset();
        }
        Ok(out)
    }
}

pub(crate) struct Writer<W> {
    io: W,
    deflater: Option<Deflater>,
}

impl<W: AsyncWrite + Unpin> Writer<W> {
    pub(crate) fn new(io: W, deflate: Option<Deflate>) -> Self {
        Self {
            io,
            deflater: deflate.and_then(Deflater::new),
        }
    }

    pub(crate) async fn send(&mut self, frame: Frame) -> io::Result<()> {
        let (mut first, payload) = match frame {
            Frame::Text(text) => match &mut self.deflater {
                Some(deflater) if !deflater.reset || text.len() >= COMPRESSION_THRESHOLD => {
                    (0x40 | TEXT, deflater.deflate(text.as_bytes())?)
                }
                _ => (TEXT, text.into_bytes()),
            },
            Frame::Pong(payload) => (PONG, payload),
            Frame::Close { code, reason } => {
                let mut payload = Vec::new();
                if let Some(code) = code {
                    payload.extend_from_slice(&code.to_be_bytes());
                    payload.extend_from_slice(reason.as_bytes());
                }
                (CLOSE, payload)
            }
        };
        first |= 0x80;
        let mut head = vec![first];
        match u16::try_from(payload.len()) {
            Ok(length @ ..126) => head.push(length.to_le_bytes()[0]),
            Ok(length) => {
                head.push(126);
                head.extend_from_slice(&length.to_be_bytes());
            }
            Err(_) => {
                head.push(127);
                head.extend_from_slice(&(payload.len() as u64).to_be_bytes());
            }
        }
        self.io.write_all(&head).await?;
        self.io.write_all(&payload).await?;
        self.io.flush().await
    }
}

/// Runs a [`Connection`] over an upgraded socket until either side closes it.
/// `close` closes it from the server's side with the code it resolves to.
pub async fn serve_socket<IO>(
    io: IO,
    deflate: Option<Deflate>,
    connection: Connection,
    outbound: Outbound,
    close: impl Future<Output = u16>,
) where
    IO: AsyncRead + AsyncWrite + Unpin,
{
    let (read_half, write_half) = tokio::io::split(io);
    let max = connection.options().max_message_bytes;
    let mut reader = Reader::new(BufReader::new(read_half), deflate, max, true);
    let mut writer = Writer::new(tokio::io::BufWriter::new(write_half), deflate);
    let handle = connection.handle();
    let clock = outbound.clock();

    let ended = {
        let reading = read_all(&mut reader, connection);
        let writing = write_all(&mut writer, outbound);
        let closing = async {
            handle.close(close.await);
            std::future::pending::<()>().await;
        };
        tokio::pin!(reading, writing, closing);
        tokio::select! {
            // The client closed, broke the protocol or is gone. What was
            // queued before the close frame may still be on its way.
            ended = &mut reading => {
                let _ = timeout(&*clock, CLOSE_TIMEOUT, &mut writing).await;
                Some(ended)
            }
            // The server closed: wait for the client to answer.
            written = &mut writing => match written {
                Ok(()) => timeout(&*clock, CLOSE_TIMEOUT, &mut reading).await,
                Err(_) => None,
            },
            () = &mut closing => None,
        }
    };
    let _ = timeout(&*clock, CLOSE_TIMEOUT, writer.io.shutdown()).await;
    // Closing with bytes unread would reset the connection, and the client
    // could lose the close frame.
    if matches!(ended, Some(Ended::Closed)) {
        let _ = timeout(&*clock, CLOSE_TIMEOUT, reader.drain()).await;
    }
}

/// How the client's side ended.
enum Ended {
    /// A close frame went out in answer to the client's, or to its breaking
    /// the protocol.
    Closed,
    Gone,
}

/// Hands the connection everything the client sends. Dropping the connection
/// at the end stops its handlers.
async fn read_all<R: AsyncRead + Unpin>(
    reader: &mut Reader<R>,
    mut connection: Connection,
) -> Ended {
    let handle: ConnectionHandle = connection.handle();
    loop {
        match reader.read().await {
            Ok(Message::Text(text)) => connection.receive(&text),
            Ok(Message::Binary(bytes)) => connection.receive_binary(&bytes),
            Ok(Message::Ping(payload)) => handle.pong(payload),
            Ok(Message::Pong) => {}
            Ok(Message::Close(close)) => {
                handle.close_like(close);
                return Ended::Closed;
            }
            Err(ReadError::Protocol(code)) => {
                handle.close(code);
                return Ended::Closed;
            }
            Err(ReadError::Io(error)) => {
                tracing::debug!(%error, "the RPC socket ended without a close frame");
                return Ended::Gone;
            }
        }
    }
}

/// Writes the connection's messages, up to and including its close frame.
async fn write_all<W: AsyncWrite + Unpin>(
    writer: &mut Writer<W>,
    mut outbound: Outbound,
) -> io::Result<()> {
    while let Some(frame) = outbound.next().await {
        let last = matches!(frame, Frame::Close { .. });
        writer.send(frame).await?;
        if last {
            break;
        }
    }
    Ok(())
}
