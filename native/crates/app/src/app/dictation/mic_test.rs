//! "Test microphone" on Settings → Voice: ten seconds are recorded and played back (the web app's
//! `MicrophoneTest.tsx`). The sound stays on this device: nothing here is given to the client.

use std::sync::{Arc, Mutex, PoisonError};

use talia_native_client::dictation::{RATE, order::preferred, s16le};
use talia_native_client::time::Millis;

use super::super::settings::Page;
use super::Main;
use crate::microphone::{Hear, Opened, REFUSED, Recording};
use crate::speaker::Playing;

/// `LOOPBACK_SECONDS`.
pub const SECONDS: u32 = 10;

const NOTHING: &str = "No audio was recorded. Try again.";
const GONE: &str = "The microphone disconnected.";
const UNPLAYABLE: &str = "Could not play this recording. Try recording again.";

pub struct MicTest {
    /// The microphone it tests; another one preferred forgets it.
    of: String,
    pub phase: TestPhase,
}

pub enum TestPhase {
    /// The system asks whether the app may record; nothing is open.
    Asking(Box<dyn Fn() -> Option<bool>>),
    Recording(Taking),
    Ready(Played),
    Failed(String),
}

/// The recording while it is made.
pub struct Taking {
    /// The microphone is closed with this.
    recording: Recording,
    sound: Arc<Mutex<Vec<f32>>>,
    samples: Vec<f32>,
    /// When the first tick saw it, and the last one.
    since: Option<Millis>,
    now: Millis,
    /// How loud the newest sound is, from 0 to 1.
    pub level: f32,
}

impl Taking {
    #[must_use]
    pub fn seconds(&self) -> u32 {
        let passed = self.since.map_or(0, |since| (self.now - since) / 1_000);
        u32::try_from(passed).unwrap_or(0).min(SECONDS)
    }
}

/// The recording, to be heard.
pub struct Played {
    wav: Vec<u8>,
    pub seconds: f32,
    player: Option<Box<dyn Playing>>,
    pub playing: bool,
    pub position: f32,
    /// What the player had said before it was where `from` is.
    heard: f32,
    from: f32,
    now: Millis,
    pub failed: Option<&'static str>,
}

/// A file of one channel of 16-bit samples.
fn wav(samples: &[f32], rate: u32) -> Vec<u8> {
    let data = s16le(samples);
    let length = u32::try_from(data.len()).unwrap_or(u32::MAX - 36);
    let mut file = b"RIFF".to_vec();
    file.extend((length + 36).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16u32.to_le_bytes());
    file.extend(1u16.to_le_bytes());
    file.extend(1u16.to_le_bytes());
    file.extend(rate.to_le_bytes());
    file.extend((rate * 2).to_le_bytes());
    file.extend(2u16.to_le_bytes());
    file.extend(16u16.to_le_bytes());
    file.extend(b"data");
    file.extend(length.to_le_bytes());
    file.extend(data);
    file
}

impl Main {
    #[must_use]
    pub fn mic_test(&self) -> Option<&TestPhase> {
        self.dictation.test.as_ref().map(|test| &test.phase)
    }

    /// The key of the row that records.
    fn tested(&self) -> String {
        let order = self.dictation.device.order();
        preferred(&order, &self.dictation.found).key()
    }

    /// "Record", and "Record again".
    pub fn record_mic_test(&mut self) {
        // One thing records at a time: what is tried here stays here.
        if self.is_recording() {
            self.finish_dictation();
        }
        self.close_model_test();
        self.dictation.test = None;
        if self.dictation.source.is_none() {
            return;
        }
        self.look_for_microphones();
        let of = self.tested();
        let phase = self.open_mic_test();
        self.dictation.test = Some(MicTest { of, phase });
    }

    fn open_mic_test(&mut self) -> TestPhase {
        let Some(source) = self.dictation.source.clone() else {
            return TestPhase::Failed(REFUSED.to_owned());
        };
        let sound = Arc::new(Mutex::new(Vec::new()));
        let heard = Arc::clone(&sound);
        let hear: Hear = Box::new(move |more| {
            let mut sound = heard.lock().unwrap_or_else(PoisonError::into_inner);
            sound.extend_from_slice(more);
        });
        let device = self.recorded_from();
        match source(device.as_deref(), hear, self.dictation.waker.clone()) {
            Ok(Opened::Recording(recording)) => TestPhase::Recording(Taking {
                recording,
                sound,
                samples: Vec::new(),
                since: None,
                now: 0,
                level: 0.0,
            }),
            Ok(Opened::Asking(answer)) => TestPhase::Asking(answer),
            Err(message) => TestPhase::Failed(message),
        }
    }

    /// "Stop", and the end of the ten seconds.
    pub fn stop_mic_test(&mut self) {
        let Some(test) = &mut self.dictation.test else {
            return;
        };
        let TestPhase::Recording(taking) = &mut test.phase else {
            return;
        };
        drain(taking);
        let rate = match taking.recording.rate {
            0 => RATE,
            rate => rate,
        };
        test.phase = if taking.samples.is_empty() {
            TestPhase::Failed(NOTHING.to_owned())
        } else {
            #[expect(clippy::cast_precision_loss, reason = "ten seconds of samples")]
            let seconds = taking.samples.len() as f32 / rate as f32;
            TestPhase::Ready(Played {
                wav: wav(&taking.samples, rate),
                seconds,
                player: None,
                playing: false,
                position: 0.0,
                heard: 0.0,
                from: 0.0,
                now: 0,
                failed: None,
            })
        };
    }

    /// "Discard recording", "Cancel microphone test", and leaving the page.
    pub fn discard_mic_test(&mut self) {
        self.dictation.test = None;
    }

    /// The play button: starts, goes on or pauses.
    pub fn play_mic_test(&mut self) {
        let speaker = self.dictation.speaker.clone();
        let waker = self.dictation.waker.clone();
        let Some(test) = &mut self.dictation.test else {
            return;
        };
        let TestPhase::Ready(played) = &mut test.phase else {
            return;
        };
        if played.playing {
            if let Some(player) = &mut played.player {
                player.pause();
            }
            played.playing = false;
            return;
        }
        played.failed = None;
        if played.player.is_none() {
            let made = speaker.map(|speaker| speaker.recording(&played.wav, 1.0, waker));
            match made {
                Some(Ok(player)) => played.player = Some(player),
                _ => {
                    played.failed = Some(UNPLAYABLE);
                    return;
                }
            }
        }
        if played.position >= played.seconds {
            seek(played, 0.0);
        }
        if let Some(player) = &mut played.player {
            player.play();
            played.playing = true;
        }
    }

    /// The bar of the position was moved.
    pub fn seek_mic_test(&mut self, seconds: f32) {
        if let Some(test) = &mut self.dictation.test
            && let TestPhase::Ready(played) = &mut test.phase
        {
            seek(played, seconds);
        }
    }

    /// When the clock of a running test says something new.
    pub(super) fn mic_test_changes_at(&self) -> Option<Millis> {
        match &self.dictation.test.as_ref()?.phase {
            TestPhase::Recording(taking) => Some(taking.since.map_or(0, |since| {
                since + Millis::from(taking.seconds() + 1) * 1_000
            })),
            TestPhase::Ready(played) if played.playing => Some(played.now + 200),
            _ => None,
        }
    }

    /// True when something changed.
    pub(super) fn tick_mic_test(&mut self, now: Millis) -> bool {
        let Some(test) = &self.dictation.test else {
            return false;
        };
        // The microphone is open only while its row is looked at.
        if self.own_settings_page() != Some(Page::Voice) || test.of != self.tested() {
            self.dictation.test = None;
            return true;
        }
        let Some(test) = &mut self.dictation.test else {
            return false;
        };
        match &mut test.phase {
            TestPhase::Asking(answer) => {
                let Some(granted) = answer() else {
                    return false;
                };
                let phase = if granted {
                    self.open_mic_test()
                } else {
                    TestPhase::Failed(REFUSED.to_owned())
                };
                if let Some(test) = &mut self.dictation.test {
                    test.phase = phase;
                }
                true
            }
            TestPhase::Recording(taking) => {
                let (heard, second) = (drain(taking), taking.seconds());
                taking.now = now;
                let since = *taking.since.get_or_insert(now);
                if (taking.recording.lost)() {
                    test.phase = TestPhase::Failed(GONE.to_owned());
                    return true;
                }
                if now - since >= Millis::from(SECONDS) * 1_000 {
                    self.stop_mic_test();
                    return true;
                }
                heard || second != taking.seconds()
            }
            TestPhase::Ready(played) if played.playing => {
                played.now = now;
                let Some(player) = &mut played.player else {
                    return false;
                };
                let before = played.position;
                match player.ended() {
                    Some(done) => {
                        played.playing = false;
                        played.position = played.seconds;
                        if done.is_err() {
                            played.failed = Some(UNPLAYABLE);
                        }
                        true
                    }
                    None => {
                        let heard = player.heard() - played.heard;
                        played.position = (played.from + heard).clamp(0.0, played.seconds);
                        (played.position - before).abs() >= 0.1
                    }
                }
            }
            _ => false,
        }
    }
}

fn seek(played: &mut Played, seconds: f32) {
    let seconds = seconds.clamp(0.0, played.seconds);
    played.position = seconds;
    played.from = seconds;
    if let Some(player) = &mut played.player {
        player.seek(seconds);
        played.heard = player.heard();
    }
}

/// Takes what the recording thread has heard. True when there was any.
fn drain(taking: &mut Taking) -> bool {
    let more = std::mem::take(&mut *taking.sound.lock().unwrap_or_else(PoisonError::into_inner));
    if more.is_empty() {
        return false;
    }
    #[expect(clippy::cast_precision_loss, reason = "a short stretch of samples")]
    let mean = more.iter().map(|one| one * one).sum::<f32>() / more.len() as f32;
    taking.level = (mean.sqrt() * 4.0).min(1.0);
    let most = taking.recording.rate.max(RATE) as usize * SECONDS as usize;
    let room = most.saturating_sub(taking.samples.len());
    taking.samples.extend(more.iter().take(room));
    true
}
