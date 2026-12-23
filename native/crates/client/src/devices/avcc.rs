//! serve-sim's `stream.avcc`, an iOS simulator's video over one long answer: parts of a length, a
//! tag and that many bytes, as the web app's `AvccDemuxer` cuts them. The pictures are H.264 with
//! each unit's length before it (`AVCC`), which [`Config::access_unit`] turns into the Annex B the
//! decoder reads.

use hyper::body::Bytes;
use serde_json::Value;

/// One part of the stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Chunk {
    /// The `avcC` record: what the pictures after it are.
    Description(Bytes),
    /// A picture that stands by itself (true), or one that builds on those before.
    Picture(bool, Bytes),
    /// A JPEG of the screen, to show until the video does.
    Seed(Bytes),
    /// A pool's last word when the lease is over: why.
    End(String),
}

/// The bytes of the stream that have come and are not yet a whole part.
#[derive(Default)]
pub(super) struct Demuxer(Vec<u8>);

impl Demuxer {
    /// The parts that are whole now; `Err` for a part longer than `largest`. A part with a tag
    /// that is not known is left out.
    pub(super) fn push(&mut self, bytes: &[u8], largest: usize) -> Result<Vec<Chunk>, ()> {
        self.0.extend_from_slice(bytes);
        let mut chunks = Vec::new();
        let mut at = 0;
        while let Some(head) = self.0.get(at..at + 4) {
            let length = head
                .iter()
                .fold(0, |sum, byte| sum << 8 | usize::from(*byte));
            if length > largest {
                return Err(());
            }
            let Some(part) = self.0.get(at + 4..at + 4 + length) else {
                break;
            };
            at += 4 + length;
            let Some((tag, payload)) = part.split_first() else {
                continue;
            };
            let payload = || Bytes::copy_from_slice(payload);
            chunks.extend(match tag {
                1 => Some(Chunk::Description(payload())),
                2 | 3 => Some(Chunk::Picture(*tag == 2, payload())),
                4 => Some(Chunk::Seed(payload())),
                7 => {
                    let said: Option<Value> = serde_json::from_slice(&part[1..]).ok();
                    let reason = said.as_ref().and_then(|said| said["reason"].as_str());
                    Some(Chunk::End(reason.unwrap_or("ended").to_owned()))
                }
                _ => None,
            });
        }
        self.0.drain(..at);
        Ok(chunks)
    }
}

const START: [u8; 4] = [0, 0, 0, 1];

/// What an `avcC` record says.
pub(super) struct Config {
    /// How many bytes say a unit's length.
    length: usize,
    /// The parameter sets, in Annex B.
    parameters: Vec<u8>,
}

/// The next `count` bytes.
fn take<'a>(bytes: &mut &'a [u8], count: usize) -> Option<&'a [u8]> {
    let (taken, rest) = bytes.split_at_checked(count)?;
    *bytes = rest;
    Some(taken)
}

fn number(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .fold(0, |sum, byte| sum << 8 | usize::from(*byte))
}

impl Config {
    pub(super) fn read(mut record: &[u8]) -> Option<Self> {
        let head = take(&mut record, 6)?;
        if head[0] != 1 {
            return None;
        }
        let length = usize::from(head[4] & 3) + 1;
        let mut parameters = Vec::new();
        let mut sets = |count: u8, record: &mut &[u8]| {
            for _ in 0..count {
                let size = number(take(record, 2)?);
                parameters.extend(START);
                parameters.extend(take(record, size)?);
            }
            Some(())
        };
        sets(head[5] & 0x1f, &mut record)?;
        let pictures = take(&mut record, 1)?[0];
        sets(pictures, &mut record)?;
        Some(Self { length, parameters })
    }

    /// A picture as the decoder takes it, with the parameter sets before a key frame. `None` for
    /// lengths that do not add up.
    pub(super) fn access_unit(&self, key: bool, mut picture: &[u8]) -> Option<Vec<u8>> {
        let mut unit = if key {
            self.parameters.clone()
        } else {
            Vec::new()
        };
        while !picture.is_empty() {
            let size = number(take(&mut picture, self.length)?);
            unit.extend(START);
            unit.extend(take(&mut picture, size)?);
        }
        Some(unit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Made by `tests/upstream/avcc.mjs` from the web app's own demuxer.
    const EXPECTED: &str = include_str!("../../tests/upstream/expected/avcc.json");

    #[test]
    fn the_stream_is_cut_as_the_web_app_cuts_it() {
        let expected: Value = serde_json::from_str(EXPECTED).expect("JSON");
        let bytes = |value: &Value| -> Vec<u8> {
            let list = value.as_array().expect("bytes").iter();
            list.map(|one| one.as_u64().expect("a byte") as u8)
                .collect()
        };
        let stream = bytes(&expected["stream"]);
        for size in [1, 3, 7, stream.len()] {
            let mut demuxer = Demuxer::default();
            let mut got = Vec::new();
            for piece in stream.chunks(size) {
                got.extend(demuxer.push(piece, 1 << 20).expect("a stream"));
            }
            let got: Vec<Value> = (got.iter())
                .map(|chunk| {
                    let (kind, payload): (&str, &[u8]) = match chunk {
                        Chunk::Description(payload) => ("description", payload),
                        Chunk::Picture(true, payload) => ("keyframe", payload),
                        Chunk::Picture(false, payload) => ("delta", payload),
                        Chunk::Seed(payload) => ("seed", payload),
                        Chunk::End(reason) => ("end", reason.as_bytes()),
                    };
                    serde_json::json!({"type": kind, "payload": payload})
                })
                .collect();
            assert_eq!(Value::from(got), expected["chunks"], "in pieces of {size}");
        }
        assert!(Demuxer::default().push(&[1, 0, 0, 0], 1 << 20).is_err());
    }

    #[test]
    fn a_picture_gets_its_start_codes_and_a_key_frame_its_parameters() {
        // Two-byte lengths, one set of each kind.
        let record = [1, 66, 0, 30, 0xfd, 0xe1, 0, 2, 0x67, 9, 1, 0, 2, 0x68, 8];
        let config = Config::read(&record).expect("a record");
        let picture = [0, 1, 0x65, 0, 2, 0x06, 5];
        assert_eq!(
            config.access_unit(true, &picture).expect("a unit"),
            [
                0, 0, 0, 1, 0x67, 9, 0, 0, 0, 1, 0x68, 8, 0, 0, 0, 1, 0x65, 0, 0, 0, 1, 0x06, 5
            ]
        );
        assert_eq!(
            config.access_unit(false, &[0, 1, 0x41]).expect("a unit"),
            [0, 0, 0, 1, 0x41]
        );
        assert_eq!(config.access_unit(false, &[0, 9, 1]), None);
        assert!(Config::read(&record[..7]).is_none());
    }
}
