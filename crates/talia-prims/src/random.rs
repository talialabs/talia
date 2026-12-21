//! Chance, injected.
//!
//! [`SeededRandom`] is the generator of Effect's `Random.withSeed` (ISAAC), so
//! a seeded run draws what upstream's draws.

use std::sync::{Mutex, PoisonError};

/// 2^53.
const DOUBLE_RANGE: f64 = 9_007_199_254_740_992.0;

pub trait Random: Send + Sync {
    /// A number in [0, 1): `Random.next`.
    fn next_f64(&self) -> f64;

    /// Fills `bytes`, as `randomUuidV4` draws them: one
    /// `nextIntBetween(0, 256, {halfOpen: true})` each.
    fn fill(&self, bytes: &mut [u8]) {
        for byte in bytes {
            // In [0, 256).
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let drawn = (self.next_f64() * 256.0) as u8;
            *byte = drawn;
        }
    }
}

/// `Random.nextIntBetween(min, max)`, both ends included.
#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
pub fn next_int_between(random: &dyn Random, min: i64, max: i64) -> i64 {
    (random.next_f64() * (max - min + 1) as f64).floor() as i64 + min
}

/// `Random.shuffle`.
pub fn shuffle<T>(random: &dyn Random, items: &mut [T]) {
    for last in (1..items.len()).rev() {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_precision_loss,
            clippy::cast_sign_loss
        )]
        let index = (random.next_f64() * (last + 1) as f64).floor() as usize;
        items.swap(last, index.min(last));
    }
}

/// The operating system's generator.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemRandom;

impl Random for SystemRandom {
    fn next_f64(&self) -> f64 {
        let mut bytes = [0; 8];
        self.fill(&mut bytes);
        #[allow(clippy::cast_precision_loss)]
        let drawn = (u64::from_le_bytes(bytes) >> 11) as f64;
        drawn / DOUBLE_RANGE
    }

    fn fill(&self, bytes: &mut [u8]) {
        // Without the system's generator there are no ids and no secrets.
        if let Err(error) = getrandom::fill(bytes) {
            panic!("the operating system gave no random bytes: {error}");
        }
    }
}

struct Isaac {
    memory: [u32; 256],
    results: [u32; 256],
    accumulator: u32,
    last: u32,
    counter: u32,
    left: usize,
}

fn mix(s: &mut [u32; 8]) {
    let [a, b, c, d, e, f, g, h] = s;
    *a ^= *b << 11;
    *d = d.wrapping_add(*a);
    *b = b.wrapping_add(*c);
    *b ^= *c >> 2;
    *e = e.wrapping_add(*b);
    *c = c.wrapping_add(*d);
    *c ^= *d << 8;
    *f = f.wrapping_add(*c);
    *d = d.wrapping_add(*e);
    *d ^= *e >> 16;
    *g = g.wrapping_add(*d);
    *e = e.wrapping_add(*f);
    *e ^= *f << 10;
    *h = h.wrapping_add(*e);
    *f = f.wrapping_add(*g);
    *f ^= *g >> 4;
    *a = a.wrapping_add(*f);
    *g = g.wrapping_add(*h);
    *g ^= *h << 8;
    *b = b.wrapping_add(*g);
    *h = h.wrapping_add(*a);
    *h ^= *a >> 9;
    *c = c.wrapping_add(*h);
    *a = a.wrapping_add(*b);
}

impl Isaac {
    fn new(seed: &[u32]) -> Self {
        let mut isaac = Self {
            memory: [0; 256],
            results: [0; 256],
            accumulator: 0,
            last: 0,
            counter: 0,
            left: 256,
        };
        for (at, &word) in seed.iter().enumerate() {
            isaac.results[at & 0xff] = isaac.results[at & 0xff].wrapping_add(word);
        }
        let mut state = [0x9e37_79b9_u32; 8];
        for _ in 0..4 {
            mix(&mut state);
        }
        // The seed first, then a second pass so all of it reaches all memory.
        for pass in 0..2 {
            for at in (0..256).step_by(8) {
                for (offset, word) in state.iter_mut().enumerate() {
                    let source = if pass == 0 {
                        isaac.results[at + offset]
                    } else {
                        isaac.memory[at + offset]
                    };
                    *word = word.wrapping_add(source);
                }
                mix(&mut state);
                isaac.memory[at..at + 8].copy_from_slice(&state);
            }
        }
        isaac.round();
        isaac
    }

    fn round(&mut self) {
        self.counter = self.counter.wrapping_add(1);
        self.last = self.last.wrapping_add(self.counter);
        for i in 0..256 {
            self.accumulator ^= match i & 3 {
                0 => self.accumulator << 13,
                1 => self.accumulator >> 6,
                2 => self.accumulator << 2,
                _ => self.accumulator >> 16,
            };
            self.accumulator = self.memory[(i + 128) & 0xff].wrapping_add(self.accumulator);
            let x = self.memory[i];
            self.memory[i] = self.memory[(x >> 2) as usize & 0xff]
                .wrapping_add(self.accumulator.wrapping_add(self.last));
            let y = self.memory[i];
            self.results[i] = self.memory[(y >> 10) as usize & 0xff].wrapping_add(x);
            self.last = self.results[i];
        }
    }

    fn word(&mut self) -> u32 {
        if self.left == 0 {
            self.round();
            self.left = 256;
        }
        self.left -= 1;
        self.results[self.left]
    }
}

/// `Random.withSeed`. It is shared by whoever draws from it, in the order they
/// draw.
pub struct SeededRandom {
    isaac: Mutex<Isaac>,
}

impl SeededRandom {
    /// A number seed, as `Random.withSeed(0x1234_5678)`.
    #[must_use]
    pub fn from_number(seed: u32) -> Self {
        Self {
            isaac: Mutex::new(Isaac::new(&[seed])),
        }
    }

    /// A string seed: its UTF-8 bytes in little-endian words.
    #[must_use]
    pub fn from_text(seed: &str) -> Self {
        let words: Vec<u32> = talia_json::utf16::to_well_formed(seed)
            .as_bytes()
            .chunks(4)
            .map(|chunk| {
                let mut word = [0; 4];
                word[..chunk.len()].copy_from_slice(chunk);
                u32::from_le_bytes(word)
            })
            .collect();
        Self {
            isaac: Mutex::new(Isaac::new(&words)),
        }
    }
}

impl Random for SeededRandom {
    fn next_f64(&self) -> f64 {
        let mut isaac = self.isaac.lock().unwrap_or_else(PoisonError::into_inner);
        let high = u64::from(isaac.word() & 0x1f_ffff);
        let low = u64::from(isaac.word());
        #[allow(clippy::cast_precision_loss)]
        let combined = ((high << 32) | low) as f64;
        combined / DOUBLE_RANGE
    }
}
