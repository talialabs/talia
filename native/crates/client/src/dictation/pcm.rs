//! From the microphone's samples to what the server hears: one channel, 16 kHz, in pieces of a
//! tenth of a second, and how loud it is. The web app's `pcmWorklet.ts` and `pcmResampler.ts`,
//! whose numbers are reproduced to the bit (`tests/upstream/dictation.mjs`).

use std::f64::consts::PI;

pub const RATE: u32 = 16_000;
/// A shorter chunk reaches the recognizer sooner.
const CHUNK: usize = 1_600;

const FIR_TAPS: f64 = 63.0;
const HISTORY: usize = 64;
const PHASES: usize = 64;

/// Microphones can deliver samples slightly past ±1; the server rejects those.
#[expect(clippy::cast_possible_truncation, reason = "as JavaScript stores it")]
fn clamp(sample: f64) -> f32 {
    sample.clamp(-1.0, 1.0) as f32
}

/// Low-pass before downsampling, keeping filter and sample phase across blocks. A slower rate, such
/// as a headset on its 8 kHz call profile, is interpolated up instead.
pub struct Resampler {
    phases: Vec<f32>,
    history: Vec<f32>,
    position: usize,
    phase: f64,
    previous: f64,
    ratio: f64,
}

impl Resampler {
    /// `rate` is of the input, and above 0.
    #[must_use]
    pub fn new(rate: u32) -> Self {
        let ratio = f64::from(rate) / f64::from(RATE);
        let downsampling = rate > RATE;
        let mut made = Self {
            phases: Vec::new(),
            history: vec![0.0; if downsampling { HISTORY } else { 1 }],
            position: 0,
            // The first interpolated sample lands on the first input sample.
            phase: if ratio < 1.0 { 1.0 } else { 0.0 },
            previous: 0.0,
            ratio,
        };
        if downsampling {
            made.phases = filter(rate);
        }
        made
    }

    /// The samples at 16 kHz that `samples` add.
    pub fn push(&mut self, samples: &[f32], out: &mut Vec<f32>) {
        if (self.ratio - 1.0).abs() < f64::EPSILON {
            out.extend(samples.iter().map(|sample| clamp(f64::from(*sample))));
            return;
        }
        if self.ratio < 1.0 {
            for sample in samples {
                let sample = f64::from(*sample);
                let delta = sample - self.previous;
                while self.phase <= 1.0 {
                    out.push(clamp(self.previous + delta * self.phase));
                    self.phase += self.ratio;
                }
                self.phase -= 1.0;
                self.previous = sample;
            }
            return;
        }
        for sample in samples {
            self.history[self.position] = *sample;
            self.phase += 1.0;
            if self.phase >= self.ratio {
                self.phase -= self.ratio;
                out.push(self.filtered());
            }
            self.position = (self.position + 1) % HISTORY;
        }
    }

    /// The output instant lies `self.phase` input samples before the newest one.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "below PHASES"
    )]
    fn filtered(&self) -> f32 {
        let offset = self.phase * PHASES as f64;
        let lower = offset.floor();
        let blend = offset - lower;
        let row = lower as usize * HISTORY;
        let mut value = 0.0;
        for tap in 0..HISTORY {
            let low = f64::from(self.phases[row + tap]);
            let high = f64::from(self.phases[row + HISTORY + tap]);
            let coefficient = low + (high - low) * blend;
            let past = self.history[(self.position + HISTORY - tap) % HISTORY];
            value += f64::from(past) * coefficient;
        }
        clamp(value)
    }

    /// What the filter still holds at the end.
    pub fn flush(&mut self, out: &mut Vec<f32>) {
        if !self.phases.is_empty() {
            self.push(&[0.0; HISTORY - 1], out);
        }
    }
}

/// A windowed-sinc low-pass sampled at `PHASES` fractional delays, so each output is filtered at
/// its exact position between input samples.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "small whole numbers; the rest as JavaScript stores it"
)]
fn filter(rate: u32) -> Vec<f32> {
    let mut phases = vec![0.0_f32; (PHASES + 1) * HISTORY];
    let middle = (FIR_TAPS - 1.0) / 2.0;
    let cutoff = 7_200.0 / f64::from(rate);
    for phase in 0..=PHASES {
        let row = phase * HISTORY;
        let mut sum = 0.0;
        for tap in 0..HISTORY {
            let x = tap as f64 - middle - phase as f64 / PHASES as f64;
            if x.abs() > middle {
                continue;
            }
            let sinc = if x == 0.0 {
                2.0 * cutoff
            } else {
                (2.0 * PI * cutoff * x).sin() / (PI * x)
            };
            let window = 0.54 + 0.46 * ((PI * x) / middle).cos();
            phases[row + tap] = (sinc * window) as f32;
            sum += sinc * window;
        }
        for value in &mut phases[row..row + HISTORY] {
            *value = (f64::from(*value) / sum) as f32;
        }
    }
    phases
}

/// One recording's samples on their way.
pub struct Capture {
    rate: f64,
    resampler: Resampler,
    chunk: Vec<f32>,
    energy: f64,
    counted: u32,
    level: f64,
}

/// What a block of samples gave.
#[derive(Debug, Default)]
pub struct Heard {
    /// Full pieces at 16 kHz.
    pub chunks: Vec<Vec<f32>>,
    /// How loud it was, 0 to 1, twenty times a second.
    pub levels: Vec<f32>,
}

impl Capture {
    #[must_use]
    pub fn new(rate: u32) -> Self {
        Self {
            rate: f64::from(rate),
            resampler: Resampler::new(rate),
            chunk: Vec::with_capacity(CHUNK),
            energy: 0.0,
            counted: 0,
            level: 0.0,
        }
    }

    /// Takes samples of `channels` channels, one frame after the other.
    #[expect(clippy::cast_possible_truncation, reason = "as JavaScript stores it")]
    pub fn push(&mut self, samples: &[f32], channels: u16) -> Heard {
        let channels = usize::from(channels.max(1));
        let scale = 1.0 / channels as f64;
        let mono: Vec<f32> = if channels == 1 {
            samples.to_vec()
        } else {
            let mix = |frame: &[f32]| {
                frame.iter().fold(0.0_f32, |sum, sample| {
                    (f64::from(sum) + f64::from(*sample) * scale) as f32
                })
            };
            samples.chunks_exact(channels).map(mix).collect()
        };
        let mut heard = Heard::default();
        let interval = self.rate / 20.0;
        for sample in &mono {
            self.energy += f64::from(*sample) * f64::from(*sample);
            self.counted += 1;
            if f64::from(self.counted) >= interval {
                let target = ((self.energy / f64::from(self.counted)).sqrt() * 4.0).min(1.0);
                // Softens brief peaks without delaying the meter.
                let constant = if target > self.level { 0.075 } else { 0.2 };
                let decay = (-f64::from(self.counted) / self.rate / constant).exp();
                self.level = target + (self.level - target) * decay;
                heard.levels.push(self.level as f32);
                self.energy = 0.0;
                self.counted = 0;
            }
        }
        let mut resampled = Vec::new();
        self.resampler.push(&mono, &mut resampled);
        self.chunked(&resampled, &mut heard.chunks);
        heard
    }

    /// The last pieces, when the recording stops.
    pub fn finish(&mut self) -> Vec<Vec<f32>> {
        let mut tail = Vec::new();
        self.resampler.flush(&mut tail);
        let mut chunks = Vec::new();
        self.chunked(&tail, &mut chunks);
        if !self.chunk.is_empty() {
            chunks.push(std::mem::take(&mut self.chunk));
        }
        chunks
    }

    fn chunked(&mut self, mut samples: &[f32], chunks: &mut Vec<Vec<f32>>) {
        while !samples.is_empty() {
            let take = (CHUNK - self.chunk.len()).min(samples.len());
            self.chunk.extend_from_slice(&samples[..take]);
            samples = &samples[take..];
            if self.chunk.len() == CHUNK {
                chunks.push(std::mem::replace(
                    &mut self.chunk,
                    Vec::with_capacity(CHUNK),
                ));
            }
        }
    }
}
