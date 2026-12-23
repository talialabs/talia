//! Which attached files Codex is given to hear (`CodexAudio.ts`, and the loop of
//! `toCodexInput`). Reads files, so it belongs on a blocking thread.
//!
//! A file that is not sent is not mentioned: the message carries its path either
//! way, so the agent can still open it.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use talia_speech::{Mp3Duration, mp3_frame_at};

/// Codex chooses the audio MIME type from the saved path, even for files with no
/// declared type.
const EXTENSIONS: [&str; 5] = ["wav", "mp3", "m4a", "ogg", "webm"];

/// Codex budgets a turn's audio as 24 kHz PCM16 after decoding, not as bytes on
/// disk.
const DECODED_BUDGET: u64 = 64 * 1024 * 1024;
const ENCODED_BUDGET: u64 = 50 * 1024 * 1024;
/// Codex caps each audio data URL at 50 MiB, the prefix included; base64 comes
/// in blocks of four.
const FILE_BUDGET: u64 = (ENCODED_BUDGET - 24) / 4 * 3;
const MP3_CHUNK: u64 = 64 * 1024;

/// The clips of one message. They are sent only when every one of them, and all
/// of them together, fit Codex's limits.
#[derive(Default)]
pub(crate) struct Clips {
    bytes: u64,
    decoded: u64,
    oversized: bool,
}

impl Clips {
    /// Whether Codex is given the file at `path` to hear.
    pub(crate) fn take(&mut self, path: &Path) -> bool {
        let extension = path.extension().and_then(|it| it.to_str()).unwrap_or("");
        if !EXTENSIONS.contains(&extension) || !self.fit() {
            return false;
        }
        let left = ENCODED_BUDGET - self.bytes;
        let Some((size, decoded)) = measured(path, extension, left) else {
            return false;
        };
        self.oversized |= size > FILE_BUDGET;
        self.bytes = self.bytes.saturating_add(size);
        self.decoded = self.decoded.saturating_add(decoded);
        true
    }

    /// Whether what was taken may be sent.
    pub(crate) fn fit(&self) -> bool {
        !self.oversized && self.bytes <= ENCODED_BUDGET && self.decoded <= DECODED_BUDGET
    }
}

/// The size on disk and decoded; `None` when the file cannot be read or is not
/// audio. A queued message can outlive the original file.
pub(crate) fn measured(path: &Path, extension: &str, left: u64) -> Option<(u64, u64)> {
    let mut file = File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    let size = metadata.len();
    if !metadata.is_file() || !is_audio(&mut file, extension, size).ok()? {
        return None;
    }
    let decoded = if size > left {
        size
    } else {
        decoded_bytes(&mut file, extension, size).ok()?
    };
    Some((size, decoded))
}

/// Up to `length` bytes at `position`; fewer at the end of the file.
fn read_at(file: &mut File, position: u64, length: u64) -> std::io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(position))?;
    let mut bytes = Vec::new();
    file.take(length).read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn four(bytes: &[u8], at: usize) -> Option<[u8; 4]> {
    bytes.get(at..at.checked_add(4)?)?.try_into().ok()
}

/// `isCodexAudio`: by what the file holds, not by its name.
fn is_audio(file: &mut File, extension: &str, size: u64) -> std::io::Result<bool> {
    if extension == "m4a" {
        return is_audio_mp4(file, size);
    }
    let head = if extension == "webm" { 64 * 1024 } else { 2048 };
    let bytes = read_at(file, 0, head)?;
    if bytes.len() < 12 {
        return Ok(false);
    }
    Ok(match extension {
        "wav" => has_wav_header(&bytes, size),
        "mp3" => match mp3_start(&bytes) {
            0 => starts_a_frame(&bytes),
            start if start >= size => false,
            start => starts_a_frame(&read_at(file, start, 2048)?),
        },
        "ogg" => is_ogg_audio(&bytes),
        "webm" => is_webm_audio(&bytes),
        _ => false,
    })
}

fn starts_a_frame(bytes: &[u8]) -> bool {
    mp3_frame_at(bytes, 0.0).is_some_and(|(offset, _)| offset == 0)
}

/// `hasWavHeader`.
fn has_wav_header(bytes: &[u8], size: u64) -> bool {
    if size <= 44 || !bytes.starts_with(b"RIFF") || bytes.get(8..12) != Some(b"WAVE") {
        return false;
    }
    // Streaming encoders can leave the RIFF length unknown.
    four(bytes, 4)
        .map(u32::from_le_bytes)
        .is_some_and(|length| length == u32::MAX || u64::from(length) + 8 <= size)
}

fn is_ogg_audio(bytes: &[u8]) -> bool {
    if bytes.len() < 28 || !bytes.starts_with(b"OggS\x00\x02") {
        return false;
    }
    let segments = usize::from(bytes[26]);
    let packet = 27 + segments;
    if segments == 0 || bytes[27] < 8 {
        return false;
    }
    let Some(lengths) = bytes.get(27..packet) else {
        return false;
    };
    let end = packet + lengths.iter().map(|it| usize::from(*it)).sum::<usize>();
    // Another beginning-of-stream page can introduce a video stream.
    if end + 27 > bytes.len() || bytes.get(end..end + 4) != Some(b"OggS") || bytes[end + 5] & 2 != 0
    {
        return false;
    }
    let signature = &bytes[packet..(packet + 8).min(bytes.len())];
    signature == b"OpusHead"
        || signature.starts_with(b"\x01vorbis")
        || signature.starts_with(b"\x7fFLAC")
        || signature == b"Speex   "
}

/// Phone recordings can use the same `ftyp` brand as video, so this follows the
/// box sizes past the media to the track handlers, even when `moov` comes last.
fn is_audio_mp4(file: &mut File, size: u64) -> std::io::Result<bool> {
    let mut at = 0_u64;
    let mut audio = false;
    let mut movie_end = None;
    let mut window_start = 0_u64;
    let mut chunk = Vec::new();
    for _ in 0..48 {
        let end = movie_end.unwrap_or(size);
        if at >= end {
            break;
        }
        if at + 28 > window_start + chunk.len() as u64 {
            chunk = read_at(file, at, 4096)?;
            if chunk.len() < 8 {
                return Ok(false);
            }
            window_start = at;
        }
        let from = usize::try_from(at - window_start).unwrap_or(usize::MAX);
        let bytes = chunk.get(from..).unwrap_or_default();
        let (Some(size32), Some(kind)) = (four(bytes, 0), four(bytes, 4)) else {
            return Ok(false);
        };
        let size32 = u32::from_be_bytes(size32);
        let header = if size32 == 1 { 16 } else { 8 };
        // ISO BMFF size 0 means a top-level box extends to the end of the file.
        let length = if header == 16 {
            let Some(long) = bytes.get(8..16).and_then(|it| it.try_into().ok()) else {
                return Ok(false);
            };
            u64::from_be_bytes(long)
        } else if size32 == 0 && movie_end.is_none() {
            end - at
        } else {
            u64::from(size32)
        };
        if length < header || length > end - at || (at == 0 && &kind != b"ftyp") {
            return Ok(false);
        }
        if &kind == b"moov" {
            if movie_end.is_some() {
                return Ok(false);
            }
            movie_end = Some(at + length);
        }
        if movie_end.is_some() && &kind == b"hdlr" {
            let start = usize::try_from(header).unwrap_or(16) + 8;
            let handler = four(bytes, start).filter(|_| length >= header + 12);
            let Some(handler) = handler else {
                return Ok(false);
            };
            if &handler == b"vide" {
                return Ok(false);
            }
            audio |= &handler == b"soun";
        }
        let container = matches!(&kind, b"moov" | b"trak" | b"mdia");
        at += if container { header } else { length };
    }
    Ok(movie_end == Some(at) && audio)
}

/// An EBML element: its id and where its data is. `end` is `u64::MAX` when the
/// size is unknown.
struct Element {
    id: u64,
    start: usize,
    end: u64,
}

/// Walking by the sizes: searching the prefix for codec names also finds them in
/// metadata, and cannot rule out a video track after the audio one.
fn webm_element(bytes: &[u8], at: usize) -> Option<Element> {
    // A variable-length integer has one byte plus one per leading zero bit.
    let width = |at: usize| bytes.get(at).map_or(9, |byte| byte.leading_zeros() + 1) as usize;
    let id_length = width(at);
    if id_length > 4 {
        return None;
    }
    let size_at = at + id_length;
    let size_length = width(size_at);
    let start = size_at + size_length;
    if size_length > 8 || start > bytes.len() {
        return None;
    }
    let number = |bytes: &[u8]| {
        bytes
            .iter()
            .fold(0_u64, |number, byte| number << 8 | u64::from(*byte))
    };
    let first = u64::from(bytes[size_at]) & (0xff >> size_length);
    let size = bytes[size_at + 1..start]
        .iter()
        .fold(first, |size, byte| size << 8 | u64::from(*byte));
    // All data bits set means unknown. A streaming segment can use one 0xff.
    let unknown = size == (1 << (7 * size_length)) - 1;
    let end = if unknown {
        u64::MAX
    } else {
        start as u64 + size
    };
    Some(Element {
        id: number(&bytes[at..size_at]),
        start,
        end,
    })
}

fn is_webm_audio(bytes: &[u8]) -> bool {
    let within = |end: u64| usize::try_from(end).map_or(bytes.len(), |end| end.min(bytes.len()));
    let Some(header) = webm_element(bytes, 0).filter(|it| it.id == 0x1a45_dfa3) else {
        return false;
    };
    let head = bytes.get(header.start..within(header.end));
    if !head.is_some_and(|head| head.windows(4).any(|it| it == b"webm")) {
        return false;
    }
    // An end past the file reads as no element.
    let segment = webm_element(bytes, within(header.end)).filter(|it| it.id == 0x1853_8067);
    let Some(segment) = segment else {
        return false;
    };
    let mut at = segment.start;
    while (at as u64) < segment.end {
        let Some(element) = webm_element(bytes, at) else {
            return false;
        };
        if element.end > bytes.len() as u64 || element.end > segment.end {
            return false;
        }
        at = within(element.end);
        // `Tracks`
        if element.id != 0x1654_ae6b {
            continue;
        }
        let mut audio = false;
        let mut position = element.start;
        while (position as u64) < element.end {
            let field = webm_element(bytes, position);
            let Some(field) = field.filter(|it| it.end <= element.end) else {
                return false;
            };
            // Into `TrackEntry` only: codec data and other nested elements are
            // passed over.
            position = if field.id == 0xae {
                field.start
            } else {
                within(field.end)
            };
            // `TrackType`
            if field.id == 0x83 {
                let value = &bytes[field.start..within(field.end)];
                let is_audio = (1..=4).contains(&value.len())
                    && value
                        .iter()
                        .fold(0_u32, |n, byte| n << 8 | u32::from(*byte))
                        == 2;
                if !is_audio {
                    return false;
                }
                audio = true;
            }
        }
        return audio;
    }
    false
}

/// Where the sound of an MP3 starts: ID3 artwork can be much larger than the
/// first frame.
fn mp3_start(bytes: &[u8]) -> u64 {
    let &[b'I', b'D', b'3', version, _, flags, a, b, c, d, ..] = bytes else {
        return 0;
    };
    let size = [a, b, c, d]
        .iter()
        .fold(0_u64, |size, part| size << 7 | u64::from(*part));
    let footer = if version == 4 && flags & 0x10 != 0 {
        10
    } else {
        0
    };
    10 + size + footer
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "a playing time, in samples"
)]
fn pcm_bytes(seconds: f64) -> u64 {
    // The small term keeps the rounding of thousands of frames from adding a
    // sample.
    (seconds * 24_000.0 - 1e-3).ceil() as u64 * 2
}

fn mp3_decoded_bytes(file: &mut File, size: u64) -> std::io::Result<u64> {
    let mut duration = Mp3Duration::default();
    let mut at = 0;
    while at < size {
        let chunk = read_at(file, at, MP3_CHUNK.min(size - at))?;
        if chunk.is_empty() {
            break;
        }
        let mut from = 0;
        if at == 0 {
            let start = mp3_start(&chunk);
            if start >= size {
                return Ok(size);
            }
            if start >= chunk.len() as u64 {
                at = start;
                continue;
            }
            from = usize::try_from(start).unwrap_or_default();
        }
        duration.push(&chunk[from..]);
        at += chunk.len() as u64;
        if duration.seconds > 0.0 {
            let decoded = pcm_bytes(duration.seconds);
            if decoded > DECODED_BUDGET {
                return Ok(decoded);
            }
        }
    }
    Ok(if duration.seconds > 0.0 {
        pcm_bytes(duration.seconds)
    } else {
        size
    })
}

/// `codexDecodedAudioBytes`: a WAV's or an MP3's size as 24 kHz PCM16. Other
/// formats count their size on disk.
fn decoded_bytes(file: &mut File, extension: &str, size: u64) -> std::io::Result<u64> {
    if extension == "mp3" {
        return mp3_decoded_bytes(file, size);
    }
    if extension != "wav" {
        return Ok(size);
    }
    let mut byte_rate = 0;
    let mut at = 12_u64;
    for _ in 0..64 {
        if at + 8 > size {
            break;
        }
        let bytes = read_at(file, at, 24)?;
        let (Some(id), Some(length)) = (four(&bytes, 0), four(&bytes, 4)) else {
            break;
        };
        let length = u64::from(u32::from_le_bytes(length));
        if &id == b"fmt "
            && bytes.len() >= 20
            && let Some(rate) = four(&bytes, 16)
        {
            byte_rate = u64::from(u32::from_le_bytes(rate));
        }
        if &id == b"data" {
            if byte_rate == 0 {
                break;
            }
            // Streaming encoders can leave the data length unknown.
            let data = if length == 0 || at + 8 + length > size {
                size - at - 8
            } else {
                length
            };
            return Ok(data
                .saturating_mul(24_000)
                .div_ceil(byte_rate)
                .saturating_mul(2));
        }
        // RIFF pads odd-sized chunks to an even length.
        at += 8 + length + length % 2;
    }
    Ok(size)
}
