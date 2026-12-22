//! MPEG layer III, as far as reading aloud needs it: where a frame starts, how
//! long a stream plays (`synthesisTimings.ts`), and encoding a provider's PCM.

use rusty_mp3::{Mp3Encoder, Mp3EncoderConfig};

/// The samples a player hears before the PCM's first: the encoder's delay (528)
/// and the decoder's (529).
pub(crate) const ENCODER_DELAY: f64 = 1057.0;

const MPEG1_KBPS: [u32; 15] = [
    0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
];
const MPEG2_KBPS: [u32; 15] = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
const MPEG1_RATES: [u32; 3] = [44_100, 48_000, 32_000];
/// The rates a stream can carry unchanged.
const RATES: [u32; 9] = [
    8000, 11_025, 12_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000,
];

struct Frame {
    length: usize,
    seconds: f64,
}

/// The frame whose header is at `at`.
fn frame_at(bytes: &[u8], at: usize) -> Option<Frame> {
    let &[sync, flags, info] = bytes.get(at..at + 3)? else {
        return None;
    };
    if sync != 0xff || flags & 0xe0 != 0xe0 {
        return None;
    }
    let version = (flags >> 3) & 3;
    if version == 1 || (flags >> 1) & 3 != 1 {
        return None;
    }
    let mpeg1 = version == 3;
    let kbps = if mpeg1 { MPEG1_KBPS } else { MPEG2_KBPS };
    let kbps = *kbps.get(usize::from(info >> 4))?;
    let base = *MPEG1_RATES.get(usize::from((info >> 2) & 3))?;
    if kbps == 0 {
        return None;
    }
    let rate = match (mpeg1, version) {
        (true, _) => base,
        (false, 2) => base / 2,
        _ => base / 4,
    };
    let samples: u32 = if mpeg1 { 1152 } else { 576 };
    let length = samples / 8 * kbps * 1000 / rate + u32::from((info >> 1) & 1);
    Some(Frame {
        length: usize::try_from(length).ok()?,
        seconds: f64::from(samples) / f64::from(rate),
    })
}

/// The size of the ID3v2 tag that `bytes` begin with: metadata, not audio.
fn tag_length(bytes: &[u8]) -> usize {
    match bytes {
        [b'I', b'D', b'3', _, _, _, a, b, c, d, ..] => {
            let size = [a, b, c, d];
            10 + size
                .iter()
                .fold(0, |length, part| (length << 7) | usize::from(**part))
        }
        _ => 0,
    }
}

/// The frame that plays at `seconds`: its offset and when it starts; nothing
/// until `bytes` reach it (`mp3FrameAt`).
pub(crate) fn frame_from(bytes: &[u8], seconds: f64) -> Option<(usize, f64)> {
    let mut at = tag_length(bytes);
    let mut elapsed = 0.0;
    while at + 4 <= bytes.len() {
        let Some(frame) = frame_at(bytes, at) else {
            at += 1;
            continue;
        };
        if at + frame.length > bytes.len() {
            return None;
        }
        if elapsed + frame.seconds > seconds {
            return Some((at, elapsed));
        }
        elapsed += frame.seconds;
        at += frame.length;
    }
    None
}

/// Counts the playing time of a stream as its chunks arrive (`mp3Duration`).
#[derive(Default)]
pub(crate) struct Duration {
    carry: Vec<u8>,
    skip: usize,
    started: bool,
    pub seconds: f64,
}

impl Duration {
    pub(crate) fn push(&mut self, chunk: &[u8]) {
        self.carry.extend_from_slice(chunk);
        if !self.started {
            if self.carry.len() < 10 {
                return;
            }
            self.started = true;
            self.skip = tag_length(&self.carry);
        }
        let skipped = self.skip.min(self.carry.len());
        self.skip -= skipped;
        self.carry.drain(..skipped);
        let mut at = 0;
        while at + 4 <= self.carry.len() {
            let Some(frame) = frame_at(&self.carry, at) else {
                at += 1;
                continue;
            };
            if at + frame.length > self.carry.len() {
                break;
            }
            self.seconds += frame.seconds;
            at += frame.length;
        }
        self.carry.drain(..at);
    }
}

/// Encodes mono PCM16 as it arrives.
pub(crate) struct Encoder {
    encoder: Mp3Encoder,
    rate: u32,
    /// Whether the encoder's first packet, a tag about a whole file, has gone.
    tag_dropped: bool,
    started: bool,
}

/// Whether PCM of this rate and channel count can be encoded.
pub(crate) fn encodable(rate: u32, channels: u16) -> bool {
    RATES.contains(&rate) && (channels == 1 || channels == 2)
}

impl Encoder {
    pub(crate) fn new(rate: u32) -> Self {
        // The lowest bitrate that keeps the input rate (`mp3Kbps`).
        let bitrate_kbps = if rate > 32_000 { 64 } else { 48 };
        let config = Mp3EncoderConfig {
            bitrate_kbps,
            vbr_quality: None,
        };
        Self {
            encoder: Mp3Encoder::new(config),
            rate,
            tag_dropped: false,
            started: false,
        }
    }

    fn drain(&mut self) -> Vec<u8> {
        let mut audio = Vec::new();
        // `Again` and `Eof` both mean there is no packet now.
        while let Ok(packet) = self.encoder.next_packet() {
            if std::mem::replace(&mut self.tag_dropped, true) {
                audio.extend_from_slice(&packet);
            }
        }
        audio
    }

    /// `None` when the encoder refuses the audio.
    pub(crate) fn push(&mut self, pcm: &[i16]) -> Option<Vec<u8>> {
        self.encoder.push_pcm_s16(pcm, 1, self.rate).ok()?;
        self.started = true;
        Some(self.drain())
    }

    /// What is left of the audio.
    pub(crate) fn finish(mut self) -> Vec<u8> {
        // Without a push the encoder does not know the format, and writes none.
        if !self.started && self.push(&[]).is_none() {
            return Vec::new();
        }
        self.encoder.finish();
        self.drain()
    }
}
