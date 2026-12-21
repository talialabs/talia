//! UUIDs as upstream draws them.
//!
//! Version 4 is `randomUuidV4` (and `randomUUID`); version 7 is
//! `SecureRandom.uuidV7`, ordered even within a millisecond, which upstream's
//! event ids use.

use std::sync::{Arc, Mutex, PoisonError};

use crate::{Clock, Random};

/// Where new UUIDs come from. [`Uuids`] over [`SystemRandom`](crate::SystemRandom)
/// is the real one; over [`SeededRandom`](crate::SeededRandom) and a
/// [`ManualClock`](crate::ManualClock), a reproducible one.
pub trait UuidSource: Send + Sync {
    fn v4(&self) -> String;
    fn v7(&self) -> String;
}

const MAX_TIMESTAMP: u64 = (1 << 48) - 1;
const MAX_COUNTER: u64 = (1 << 42) - 1;

#[derive(Default)]
struct V7 {
    /// The last timestamp written and its counter.
    last: Option<(u64, u64)>,
}

pub struct Uuids {
    random: Arc<dyn Random>,
    clock: Arc<dyn Clock>,
    v7: Mutex<V7>,
}

fn format(bytes: [u8; 16]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(36);
    for (at, byte) in bytes.into_iter().enumerate() {
        if matches!(at, 4 | 6 | 8 | 10) {
            text.push('-');
        }
        text.push(char::from(HEX[usize::from(byte >> 4)]));
        text.push(char::from(HEX[usize::from(byte & 0xf)]));
    }
    text
}

/// The counter's first value in a millisecond, from the random bytes, its top
/// bit clear so it has room to grow.
fn seed_counter(bytes: [u8; 16]) -> u64 {
    let high = u64::from(bytes[6] & 0x07) << 8 | u64::from(bytes[7]);
    let low = u32::from_be_bytes([bytes[8] & 0x3f, bytes[9], bytes[10], bytes[11]]);
    high << 30 | u64::from(low)
}

impl Uuids {
    #[must_use]
    pub fn new(random: Arc<dyn Random>, clock: Arc<dyn Clock>) -> Self {
        Self {
            random,
            clock,
            v7: Mutex::new(V7::default()),
        }
    }

    fn draw(&self) -> [u8; 16] {
        let mut bytes = [0; 16];
        self.random.fill(&mut bytes);
        bytes
    }
}

/// `randomUuidV4`: 16 bytes drawn one at a time, with the version and variant
/// set.
#[must_use]
pub fn v4(random: &dyn Random) -> String {
    let mut bytes = [0; 16];
    random.fill(&mut bytes);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format(bytes)
}

impl UuidSource for Uuids {
    fn v4(&self) -> String {
        v4(self.random.as_ref())
    }

    fn v7(&self) -> String {
        let mut bytes = self.draw();
        let now = u64::try_from(self.clock.now_millis())
            .unwrap_or(0)
            .min(MAX_TIMESTAMP);
        let (timestamp, counter) = {
            let mut state = self.v7.lock().unwrap_or_else(PoisonError::into_inner);
            let next = match state.last {
                // The clock stood still or went back: count on.
                Some((last, counter)) if now <= last && counter < MAX_COUNTER => {
                    (last, counter + 1)
                }
                Some((last, _)) if now <= last => {
                    ((last + 1).min(MAX_TIMESTAMP), seed_counter(bytes))
                }
                _ => (now, seed_counter(bytes)),
            };
            state.last = Some(next);
            next
        };
        bytes[..6].copy_from_slice(&timestamp.to_be_bytes()[2..]);
        let high = (counter >> 30).to_be_bytes();
        let low = counter.to_be_bytes();
        bytes[6] = 0x70 | high[6];
        bytes[7] = high[7];
        bytes[8] = 0x80 | (low[4] & 0x3f);
        bytes[9..12].copy_from_slice(&low[5..]);
        format(bytes)
    }
}
