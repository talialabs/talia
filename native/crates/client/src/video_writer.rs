//! A recording: pictures in, an MP4 with H.264 out, which every browser and a Mac play. The web
//! app's desktop window records `video/mp4;codecs=avc1` too (`browserRecording.ts`).
//!
//! The pictures arrive when something changes, so each one lasts until the next: a still page
//! costs nothing. The file is written as they come, and its table of contents at the end.

use std::io::{self, Seek, SeekFrom, Write};

use rusty_h264_common::{NalUnitType, Profile, YuvFrame};
use rusty_h264_encoder::{Encoder, EncoderConfig};

/// Units in a second, of every time in the file.
const TIMESCALE: u32 = 1000;
/// A recording ends here: the file's offsets are 32 bits wide.
const MOST_BYTES: u64 = 3 << 30;
/// Pictures between two that stand for themselves, where a player can start.
const GROUP: u32 = 60;
const QUALITY: u8 = 26;

#[derive(Debug, thiserror::Error)]
pub enum VideoError {
    #[error("The recording could not be written: {0}")]
    Io(#[from] io::Error),
    #[error("This picture cannot be encoded: {0}")]
    Encode(String),
    #[error("Nothing was recorded: no picture arrived.")]
    Empty,
    #[error("The recording is as large as it can be.")]
    Full,
}

struct Sample {
    at: u64,
    size: u32,
    key: bool,
}

/// What a finished file holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Written {
    pub bytes: u64,
    pub milliseconds: u64,
}

pub struct Movie<W> {
    to: W,
    width: usize,
    height: usize,
    encoder: Encoder,
    frame: YuvFrame,
    /// The sequence and picture parameters, from the first picture.
    sets: Option<(Vec<u8>, Vec<u8>)>,
    samples: Vec<Sample>,
    /// Bytes of pictures written so far.
    data: u64,
    /// So large may the file become.
    most: u64,
}

/// What the table of contents takes: at most so much for a picture, and for all else.
const TOLD: u64 = 16;
const TABLE: u64 = 2048;

/// The start of the file: what it is, then the box the pictures go into.
const HEAD: &[u8] = b"\0\0\0\x20ftypisom\0\0\x02\0isomiso2avc1mp41\0\0\0\0mdat";

impl<W: Write + Seek> Movie<W> {
    /// A movie of pictures this large; an odd side loses its last row or column.
    ///
    /// # Errors
    /// When the size cannot be encoded or nothing can be written.
    pub fn new(mut to: W, width: u32, height: u32) -> Result<Self, VideoError> {
        let (width, height) = ((width & !1) as usize, (height & !1) as usize);
        let mut config = EncoderConfig::new(width, height);
        config.profile = Profile::ConstrainedBaseline;
        config.cabac = false;
        config.transform_8x8 = false;
        config.weightp = false;
        config.bframes = 0;
        config.scenecut = 0;
        config.lookahead = 0;
        config.mbtree = false;
        config.num_ref_frames = 1;
        config.gop_size = GROUP;
        config.qp = QUALITY;
        // Level 4.2 holds up to 8704 squares of 16; a tablet's or a phone's screen may be more.
        config.level_idc = if width.div_ceil(16) * height.div_ceil(16) > 8704 {
            51
        } else {
            42
        };
        let encoder = Encoder::new(config).map_err(|e| VideoError::Encode(format!("{e:?}")))?;
        to.write_all(HEAD)?;
        Ok(Self {
            to,
            width,
            height,
            encoder,
            frame: YuvFrame::black(width, height),
            sets: None,
            samples: Vec::new(),
            data: 0,
            most: MOST_BYTES,
        })
    }

    /// The file is never larger than this: the picture that would make it so is refused as
    /// [`VideoError::Full`].
    #[must_use]
    pub fn at_most(mut self, bytes: u64) -> Self {
        self.most = bytes.min(MOST_BYTES);
        self
    }

    /// The picture that is seen from `at` on, in milliseconds since the recording began. It is
    /// `size` large, in RGBA; what is larger than the movie is cut, what is smaller stands on
    /// black.
    ///
    /// # Errors
    /// When the picture cannot be encoded or written.
    pub fn push(&mut self, rgba: &[u8], size: (u32, u32), at: u64) -> Result<(), VideoError> {
        convert(rgba, (size.0 as usize, size.1 as usize), &mut self.frame);
        let coded = self.encoder.encode(&self.frame);
        let (mut sample, mut key) = (Vec::with_capacity(coded.len()), false);
        let (mut sequence, mut picture) = (None, None);
        for unit in units(&coded) {
            match NalUnitType::from_id(unit.first().map_or(0, |first| first & 0x1f)) {
                NalUnitType::Sps => sequence = Some(unit.to_vec()),
                NalUnitType::Pps => picture = Some(unit.to_vec()),
                kind => {
                    key |= kind == NalUnitType::IdrSlice;
                    sample.extend_from_slice(&u32_of(unit.len() as u64).to_be_bytes());
                    sample.extend_from_slice(unit);
                }
            }
        }
        if sample.is_empty() {
            return Err(VideoError::Encode("no picture came out".into()));
        }
        if self.sets.is_none() {
            self.sets = sequence.zip(picture);
        }
        let told = (self.samples.len() as u64 + 1) * TOLD + TABLE;
        if self.data + sample.len() as u64 + told > self.most {
            return Err(VideoError::Full);
        }
        self.to.write_all(&sample)?;
        self.data += sample.len() as u64;
        // Times never go back.
        let at = self.samples.last().map_or(at, |last| at.max(last.at + 1));
        self.samples.push(Sample {
            at,
            size: u32_of(sample.len() as u64),
            key,
        });
        Ok(())
    }

    /// Ends the movie: the last picture is seen until `end`.
    ///
    /// # Errors
    /// When there was no picture, or the file cannot be completed.
    pub fn finish(mut self, end: u64) -> Result<(W, Written), VideoError> {
        let (Some((sequence, picture)), Some(first), Some(last)) =
            (self.sets.take(), self.samples.first(), self.samples.last())
        else {
            return Err(VideoError::Empty);
        };
        let end = end.max(last.at + 33);
        let duration = end - first.at;
        let table = self.table(&sequence, &picture, end, duration);
        self.to.write_all(&table)?;
        let bytes = self.to.stream_position()?;
        // The length of the box of pictures, which stands just before them.
        self.to.seek(SeekFrom::Start(HEAD.len() as u64 - 8))?;
        self.to.write_all(&u32_of(self.data + 8).to_be_bytes())?;
        self.to.seek(SeekFrom::Start(bytes))?;
        self.to.flush()?;
        let written = Written {
            bytes,
            milliseconds: duration,
        };
        Ok((self.to, written))
    }

    fn table(&self, sequence: &[u8], picture: &[u8], end: u64, duration: u64) -> Vec<u8> {
        let (width, height) = (self.width as u32, self.height as u32);
        let duration = u32_of(duration);
        let count = u32_of(self.samples.len() as u64);
        let mvhd = full(*b"mvhd", 0, 0, |out| {
            words(out, &[0, 0, TIMESCALE, duration, 0x0001_0000]);
            out.extend_from_slice(&[1, 0]);
            out.extend_from_slice(&[0; 10]);
            matrix(out);
            out.extend_from_slice(&[0; 24]);
            words(out, &[2]);
        });
        let tkhd = full(*b"tkhd", 0, 3, |out| {
            words(out, &[0, 0, 1, 0, duration, 0, 0, 0, 0]);
            matrix(out);
            words(out, &[width << 16, height << 16]);
        });
        let mdhd = full(*b"mdhd", 0, 0, |out| {
            // The language is "und".
            words(out, &[0, 0, TIMESCALE, duration, 0x55c4_0000]);
        });
        let hdlr = full(*b"hdlr", 0, 0, |out| {
            words(out, &[0]);
            out.extend_from_slice(b"vide");
            words(out, &[0, 0, 0]);
            out.extend_from_slice(b"Video\0");
        });
        let vmhd = full(*b"vmhd", 0, 1, |out| out.extend_from_slice(&[0; 8]));
        let url = full(*b"url ", 0, 1, |_| {});
        let dref = full(*b"dref", 0, 0, |out| {
            words(out, &[1]);
            out.extend_from_slice(&url);
        });
        let dinf = boxed(*b"dinf", &[&dref]);

        let avcc = boxed(
            *b"avcC",
            &[&{
                let mut out = vec![1];
                // Profile, its constraints and level, as the sequence parameters say them.
                out.extend_from_slice(sequence.get(1..4).unwrap_or(&[66, 0xc0, 42]));
                out.extend_from_slice(&[0xff, 0xe1]);
                out.extend_from_slice(&(sequence.len() as u16).to_be_bytes());
                out.extend_from_slice(sequence);
                out.push(1);
                out.extend_from_slice(&(picture.len() as u16).to_be_bytes());
                out.extend_from_slice(picture);
                out
            }],
        );
        // The colours are BT.601's, in the narrow range.
        let colr = boxed(*b"colr", &[b"nclx\0\x06\0\x06\0\x06\0"]);
        let avc1 = boxed(
            *b"avc1",
            &[
                &{
                    let mut out = vec![0, 0, 0, 0, 0, 0, 0, 1];
                    out.extend_from_slice(&[0; 16]);
                    out.extend_from_slice(&(width as u16).to_be_bytes());
                    out.extend_from_slice(&(height as u16).to_be_bytes());
                    words(&mut out, &[0x0048_0000, 0x0048_0000, 0]);
                    out.extend_from_slice(&1u16.to_be_bytes());
                    out.extend_from_slice(&[0; 32]);
                    out.extend_from_slice(&[0, 0x18, 0xff, 0xff]);
                    out
                },
                &avcc,
                &colr,
            ],
        );
        let stsd = full(*b"stsd", 0, 0, |out| {
            words(out, &[1]);
            out.extend_from_slice(&avc1);
        });
        // How long each picture is seen, equal neighbours told once.
        let mut lengths: Vec<(u32, u32)> = Vec::new();
        let nexts = self.samples.iter().skip(1).map(|one| one.at);
        for (sample, next) in self.samples.iter().zip(nexts.chain([end])) {
            let length = u32_of(next - sample.at);
            match lengths.last_mut() {
                Some((count, same)) if *same == length => *count += 1,
                _ => lengths.push((1, length)),
            }
        }
        let stts = full(*b"stts", 0, 0, |out| {
            words(out, &[u32_of(lengths.len() as u64)]);
            for &(count, length) in &lengths {
                words(out, &[count, length]);
            }
        });
        let keys: Vec<u32> = (1..)
            .zip(&self.samples)
            .filter(|(_, one)| one.key)
            .map(|(n, _)| n)
            .collect();
        let stss = full(*b"stss", 0, 0, |out| {
            words(out, &[u32_of(keys.len() as u64)]);
            words(out, &keys);
        });
        // All pictures stand in one row, after the head.
        let stsc = full(*b"stsc", 0, 0, |out| words(out, &[1, 1, count, 1]));
        let stsz = full(*b"stsz", 0, 0, |out| {
            words(out, &[0, count]);
            for sample in &self.samples {
                words(out, &[sample.size]);
            }
        });
        let stco = full(*b"stco", 0, 0, |out| {
            words(out, &[1, u32_of(HEAD.len() as u64)])
        });
        let stbl = boxed(*b"stbl", &[&stsd, &stts, &stss, &stsc, &stsz, &stco]);
        let minf = boxed(*b"minf", &[&vmhd, &dinf, &stbl]);
        let mdia = boxed(*b"mdia", &[&mdhd, &hdlr, &minf]);
        let trak = boxed(*b"trak", &[&tkhd, &mdia]);
        boxed(*b"moov", &[&mvhd, &trak])
    }
}

fn u32_of(value: u64) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

fn words(out: &mut Vec<u8>, words: &[u32]) {
    for word in words {
        out.extend_from_slice(&word.to_be_bytes());
    }
}

/// The matrix that leaves the picture as it is.
fn matrix(out: &mut Vec<u8>) {
    words(
        out,
        &[0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000],
    );
}

fn boxed(name: [u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let length: usize = parts.iter().map(|part| part.len()).sum();
    let mut out = Vec::with_capacity(length + 8);
    words(&mut out, &[u32_of(length as u64 + 8)]);
    out.extend_from_slice(&name);
    for part in parts {
        out.extend_from_slice(part);
    }
    out
}

/// A box that begins with a version and flags.
fn full(name: [u8; 4], version: u8, flags: u32, fill: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut body = (u32::from(version) << 24 | flags).to_be_bytes().to_vec();
    fill(&mut body);
    boxed(name, &[&body])
}

/// The units of a stream in which each begins with `0 0 1`.
fn units(stream: &[u8]) -> impl Iterator<Item = &[u8]> {
    let starts: Vec<usize> = { stream.windows(3).enumerate() }
        .filter_map(|(at, three)| (three == [0, 0, 1]).then_some(at + 3))
        .collect();
    let ends: Vec<usize> = { starts.iter().skip(1) }
        .map(|&next| {
            // The next one's marker, and the zero that may stand before it.
            let end = next - 3;
            end - usize::from(end > 0 && stream[end - 1] == 0)
        })
        .chain([stream.len()])
        .collect();
    starts
        .into_iter()
        .zip(ends)
        .map(|(from, to)| &stream[from..to])
}

/// RGBA into the planes H.264 takes, in BT.601's narrow range.
fn convert(rgba: &[u8], size: (usize, usize), into: &mut YuvFrame) {
    let (width, height) = (into.width, into.height);
    let pixel = |x: usize, y: usize| -> (i32, i32, i32) {
        let inside = x < size.0 && y < size.1;
        let at = (y * size.0 + x) * 4;
        match rgba.get(at..at + 3) {
            Some(&[r, g, b]) if inside => (r.into(), g.into(), b.into()),
            _ => (0, 0, 0),
        }
    };
    let byte = |value: i32| u8::try_from(value.clamp(0, 255)).unwrap_or(0);
    for top in (0..height).step_by(2) {
        for left in (0..width).step_by(2) {
            let mut sum = (0, 0, 0);
            for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let (r, g, b) = pixel(left + x, top + y);
                into.y[(top + y) * width + left + x] =
                    byte(((66 * r + 129 * g + 25 * b + 128) >> 8) + 16);
                sum = (sum.0 + r, sum.1 + g, sum.2 + b);
            }
            let (r, g, b) = (sum.0 / 4, sum.1 / 4, sum.2 / 4);
            let at = (top / 2) * (width / 2) + left / 2;
            into.u[at] = byte(((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128);
            into.v[at] = byte(((112 * r - 94 * g - 18 * b + 128) >> 8) + 128);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use rusty_h264_decoder::Decoder;

    use super::*;

    /// A page: white, with a dark square that stands `at` from the left.
    fn page(size: (u32, u32), at: u32) -> Vec<u8> {
        let mut out = Vec::new();
        for y in 0..size.1 {
            for x in 0..size.0 {
                let dark = (at..at + 40).contains(&x) && (20..60).contains(&y);
                let shade = if dark { 20 } else { 250 };
                out.extend_from_slice(&[shade, shade, shade, 255]);
            }
        }
        out
    }

    /// The first box of this name among those that stand in `data`.
    fn child<'a>(data: &'a [u8], name: &str) -> &'a [u8] {
        let mut rest = data;
        while rest.len() >= 8 {
            let length = u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize;
            if &rest[4..8] == name.as_bytes() {
                return &rest[8..length];
            }
            rest = &rest[length..];
        }
        panic!("no {name}");
    }

    fn numbers(data: &[u8]) -> Vec<u32> {
        (data.as_chunks::<4>().0.iter())
            .map(|four| u32::from_be_bytes(*four))
            .collect()
    }

    #[test]
    fn the_pictures_and_their_times_are_read_back_from_the_file() {
        let size = (321, 200);
        let mut movie = Movie::new(Cursor::new(Vec::new()), size.0, size.1).unwrap();
        for (n, at) in [0, 100, 133, 2_000].into_iter().enumerate() {
            movie.push(&page(size, n as u32 * 60), size, at).unwrap();
        }
        let (file, written) = movie.finish(10_000).unwrap();
        let file = file.into_inner();
        assert_eq!(written.bytes, file.len() as u64);
        assert_eq!(written.milliseconds, 10_000);

        let moov = child(&file, "moov");
        let stbl = ["trak", "mdia", "minf", "stbl"]
            .into_iter()
            .fold(moov, child);
        let lengths = numbers(child(stbl, "stts"));
        assert_eq!(lengths[1..], [4, 1, 100, 1, 33, 1, 1867, 1, 8000]);
        let sizes = numbers(child(stbl, "stsz"));
        let data = child(&file, "mdat");
        assert_eq!(sizes[3..].iter().sum::<u32>() as usize, data.len());
        assert_eq!(numbers(child(stbl, "stss"))[1..], [1, 1]);

        // The pictures decode, from the parameters the table holds.
        let stsd = child(stbl, "stsd");
        let avcc = child(&child(&stsd[8..], "avc1")[78..], "avcC");
        let sps = &avcc[8..8 + usize::from(u16::from_be_bytes([avcc[6], avcc[7]]))];
        let rest = &avcc[8 + sps.len() + 1..];
        let pps = &rest[2..2 + usize::from(u16::from_be_bytes([rest[0], rest[1]]))];
        let mut decoder = Decoder::new();
        let mut at = 0;
        for (n, &length) in sizes[3..].iter().enumerate() {
            let mut stream = Vec::new();
            if n == 0 {
                for set in [sps, pps] {
                    stream.extend_from_slice(&[0, 0, 0, 1]);
                    stream.extend_from_slice(set);
                }
            }
            let mut sample = &data[at..at + length as usize];
            at += length as usize;
            while !sample.is_empty() {
                let unit = u32::from_be_bytes(sample[..4].try_into().unwrap()) as usize;
                stream.extend_from_slice(&[0, 0, 0, 1]);
                stream.extend_from_slice(&sample[4..4 + unit]);
                sample = &sample[4 + unit..];
            }
            let frame = decoder.decode(&stream).unwrap().expect("a picture");
            assert_eq!((frame.width, frame.height), (320, 200));
            // The square is where it was drawn: dark inside, white beside.
            let luma = |x: usize| frame.y[40 * 320 + x];
            assert!(luma(n * 60 + 20) < 50, "{n}: {}", luma(n * 60 + 20));
            assert!(luma(n * 60 + 50) > 200, "{n}");
        }
    }

    #[test]
    fn a_movie_that_is_full_ends_whole_and_within_its_limit() {
        let size = (320, 200);
        let movie = Movie::new(Cursor::new(Vec::new()), size.0, size.1).unwrap();
        let mut movie = movie.at_most(6_000);
        let full = (0..500).find(|&n| {
            let pushed = movie.push(&page(size, n % 280), size, u64::from(n) * 33);
            matches!(pushed, Err(VideoError::Full))
        });
        assert!(full.is_some_and(|full| full > 1), "{full:?}");
        let (file, written) = movie.finish(0).unwrap();
        let file = file.into_inner();
        assert!(written.bytes <= 6_000 && written.bytes == file.len() as u64);
        assert!(!child(&file, "moov").is_empty());
    }

    #[test]
    fn a_movie_without_pictures_is_no_file() {
        let movie = Movie::new(Cursor::new(Vec::new()), 64, 64).unwrap();
        assert!(matches!(movie.finish(1_000), Err(VideoError::Empty)));
    }
}
