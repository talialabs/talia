//! The player on the chip of a voice message, in a message being written or in one that was sent
//! (the web app's `InlineAudioPreview.tsx` and `AudioPreview.tsx`). One plays at a time, and only
//! while its thread is on the screen. The sound of a message being written is this device's; that
//! of a sent one is fetched from the server, which already has it. Nothing here is uploaded.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use talia_native_client::attached::{self, Source};
use talia_native_client::raw_audio::{BARS, peaks};
use talia_native_client::time::Millis;
use talia_native_client::{NOT_REACHED, Refusal};

use super::Main;
use crate::speaker::Playing;

/// How often a player's place is read while it plays.
const EVERY: Millis = 100;

/// Which recording a chip is of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Voice {
    /// In a message being written, by the file's number.
    Attached(u64),
    /// In a message that was sent, by the attachment's id.
    Sent(String),
}

/// The sound of a sent recording.
enum Sound {
    /// Asked for. Where a press waits for it: the thread it was in and the recording's length.
    Asked(Option<(String, f32)>),
    Here {
        bytes: Arc<[u8]>,
        peaks: Rc<Vec<f32>>,
    },
    Failed,
}

#[derive(Default)]
pub(super) struct Chips {
    listening: Option<Listening>,
    /// Each recording's waveform by the file's number, worked out when its chip is first drawn.
    peaks: RefCell<HashMap<u64, Rc<Vec<f32>>>>,
    /// The sent recordings' sounds by attachment id.
    sounds: HashMap<String, Sound>,
    /// Counts the changes to `sounds`.
    changed: u64,
}

/// What the players of sent recordings draw beside their messages: the changes to their sounds,
/// and the one that is heard with its place, whether it plays and whether it failed.
pub(crate) type Drawn = (u64, Option<(String, u32, bool, bool)>);

/// The recording that was last played or moved in.
struct Listening {
    thread: String,
    of: Voice,
    total: f32,
    player: Option<Box<dyn Playing>>,
    playing: bool,
    position: f32,
    /// What the player had said before it was where `from` is.
    heard: f32,
    from: f32,
    now: Millis,
    failed: bool,
    /// Whether something else is heard since ([`crate::clips`]).
    turn: u64,
}

/// What a chip shows of its player.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Chip {
    /// Seconds from the start; the start again once it has been heard to the end.
    pub position: f32,
    pub playing: bool,
    pub failed: bool,
    /// Pressed, and its sound is not here yet.
    pub loading: bool,
}

impl Listening {
    fn seek(&mut self, seconds: f32) {
        let seconds = seconds.clamp(0.0, self.total);
        self.position = seconds;
        self.from = seconds;
        if let Some(player) = &mut self.player {
            player.seek(seconds);
            self.heard = player.heard();
        }
    }
}

impl Main {
    #[must_use]
    pub fn recording_chip(&self, of: &Voice) -> Chip {
        let chips = &self.dictation.chips;
        let sound = match of {
            Voice::Sent(id) => chips.sounds.get(id),
            Voice::Attached(_) => None,
        };
        let listening = chips.listening.as_ref().filter(|one| one.of == *of);
        let Some(one) = listening else {
            return Chip {
                failed: matches!(sound, Some(Sound::Failed)),
                loading: matches!(sound, Some(Sound::Asked(Some(_)))),
                ..Chip::default()
            };
        };
        let ended = one.position >= one.total && !one.playing;
        Chip {
            position: if ended { 0.0 } else { one.position },
            playing: one.playing,
            failed: one.failed || matches!(sound, Some(Sound::Failed)),
            loading: matches!(sound, Some(Sound::Asked(Some(_)))),
        }
    }

    /// The heights of the waveform's bars, from 0 to 1.
    #[must_use]
    pub fn recording_peaks(&self, tag: u64, bytes: &[u8]) -> Rc<Vec<f32>> {
        let mut known = self.dictation.chips.peaks.borrow_mut();
        Rc::clone(known.entry(tag).or_insert_with(|| Rc::new(peaks(bytes))))
    }

    /// The same of a sent one: low bars until its sound is here, and where it is not a WAV.
    #[must_use]
    pub fn sent_peaks(&self, id: &str) -> Rc<Vec<f32>> {
        match self.dictation.chips.sounds.get(id) {
            Some(Sound::Here { peaks, .. }) if !peaks.is_empty() => Rc::clone(peaks),
            _ => Rc::new(vec![0.0; BARS]),
        }
    }

    /// A row is kept until what it draws changes, so the rows take this with what they keep.
    #[must_use]
    pub(crate) fn sent_players_drawn(&self) -> Drawn {
        let chips = &self.dictation.chips;
        let heard = chips.listening.as_ref().and_then(|one| match &one.of {
            Voice::Sent(id) => {
                let position = one.position.to_bits();
                Some((id.clone(), position, one.playing, one.failed))
            }
            Voice::Attached(_) => None,
        });
        (chips.changed, heard)
    }

    /// A sent recording's chip is shown: its sound is fetched for the waveform, once.
    pub fn want_sound(&mut self, id: &str) {
        if !self.dictation.chips.sounds.contains_key(id) {
            self.ask_sound(id.to_owned(), None);
        }
    }

    fn ask_sound(&mut self, id: String, press: Option<(String, f32)>) {
        let sounds = &mut self.dictation.chips.sounds;
        sounds.insert(id.clone(), Sound::Asked(press));
        self.dictation.chips.changed += 1;
        self.call(attached::ask(&id), move |main, answer| {
            let path = match answer {
                Ok(value) => attached::address(&value).map(str::to_owned),
                Err(refusal) => return main.sound_lost(id, Some(&refusal)),
            };
            let Some(path) = path else {
                return main.sound_lost(id, None);
            };
            main.get_file(
                Source::Path(path),
                |_| None,
                move |main, file| match file {
                    Ok(file) => main.sound_arrived(id, file.bytes),
                    Err(refusal) => main.sound_lost(id, Some(&refusal)),
                },
            );
        });
    }

    fn sound_arrived(&mut self, id: String, bytes: Arc<[u8]>) {
        let here = Sound::Here {
            peaks: Rc::new(peaks(&bytes)),
            bytes,
        };
        let was = self.dictation.chips.sounds.insert(id.clone(), here);
        self.dictation.chips.changed += 1;
        if let Some(Sound::Asked(Some((thread, total)))) = was
            && self.shows_recording_of(&thread)
        {
            self.play_recording(&thread, Voice::Sent(id), total);
        }
    }

    /// What was not reached is asked for again when the chip is shown anew, unless a press waits:
    /// that one is told, and the next press tries again.
    fn sound_lost(&mut self, id: String, refusal: Option<&Refusal>) {
        self.dictation.chips.changed += 1;
        let sounds = &mut self.dictation.chips.sounds;
        let pressed = matches!(sounds.get(&id), Some(Sound::Asked(Some(_))));
        if !pressed && refusal.is_some_and(|refusal| refusal.tag == NOT_REACHED) {
            sounds.remove(&id);
        } else {
            sounds.insert(id, Sound::Failed);
        }
    }

    /// No press waits for a sound any more.
    fn forget_presses(&mut self) {
        let chips = &mut self.dictation.chips;
        for sound in chips.sounds.values_mut() {
            if let Sound::Asked(press) = sound
                && press.take().is_some()
            {
                chips.changed += 1;
            }
        }
    }

    /// The chip that is worked with now; another one that played is silenced.
    fn listen_to(&mut self, thread: &str, of: Voice, total: f32) -> &mut Listening {
        let listening = &mut self.dictation.chips.listening;
        if listening.as_ref().is_some_and(|one| one.of != of) {
            *listening = None;
        }
        listening.get_or_insert_with(|| Listening {
            thread: thread.to_owned(),
            of,
            total,
            player: None,
            playing: false,
            position: 0.0,
            heard: 0.0,
            from: 0.0,
            now: 0,
            failed: false,
            turn: 0,
        })
    }

    /// The sound to play, where it is here. A sent one that is not is asked for and played when
    /// it arrives; a second press meanwhile takes that back.
    fn sound_of(&mut self, thread: &str, of: &Voice, total: f32) -> Option<Arc<[u8]>> {
        let waited = self.recording_chip(of).loading;
        // Only the last press is waited for.
        self.forget_presses();
        let id = match of {
            Voice::Attached(tag) => {
                let files = self.files_for(thread);
                let file = files.iter().find(|file| file.tag == *tag);
                return file.map(|file| Arc::clone(&file.bytes));
            }
            Voice::Sent(id) => id,
        };
        if let Some(Sound::Here { bytes, .. }) = self.dictation.chips.sounds.get(id) {
            return Some(Arc::clone(bytes));
        }
        // What played is silent from this press on, not only when this one arrives.
        let listening = &mut self.dictation.chips.listening;
        if listening.as_ref().is_some_and(|one| one.of != *of) {
            *listening = None;
        }
        let press = (!waited).then(|| (thread.to_owned(), total));
        let chips = &mut self.dictation.chips;
        if let Some(Sound::Asked(kept)) = chips.sounds.get_mut(id) {
            *kept = press;
            chips.changed += 1;
        } else {
            self.ask_sound(id.clone(), press);
        }
        None
    }

    /// "Play recording" and "Pause recording".
    pub fn play_recording(&mut self, thread: &str, of: Voice, total: f32) {
        let speaker = self.dictation.speaker.clone();
        let waker = self.dictation.waker.clone();
        let Some(bytes) = self.sound_of(thread, &of, total) else {
            return;
        };
        let one = self.listen_to(thread, of, total);
        if one.playing {
            if let Some(player) = &mut one.player {
                player.pause();
            }
            one.playing = false;
            return;
        }
        // After a failure the next press tries anew.
        if std::mem::take(&mut one.failed) {
            one.player = None;
        }
        let from = if one.position >= one.total {
            0.0
        } else {
            one.position
        };
        if one.player.is_none() {
            let made = speaker.map(|speaker| speaker.recording(&bytes, 1.0, waker));
            let Some(Ok(player)) = made else {
                one.failed = true;
                return;
            };
            one.player = Some(player);
        }
        one.seek(from);
        if let Some(player) = &mut one.player {
            player.play();
            one.playing = true;
            one.turn = crate::clips::begin();
        }
    }

    /// The waveform was pressed or dragged along, or an arrow key moved in it.
    pub fn seek_recording(&mut self, thread: &str, of: Voice, total: f32, seconds: f32) {
        self.listen_to(thread, of, total).seek(seconds);
    }

    /// The chip is discarded, or the server is put aside: its player goes, and is silent.
    pub fn stop_recording_player(&mut self, tag: Option<u64>) {
        if tag.is_none() {
            self.forget_presses();
        }
        let listening = &mut self.dictation.chips.listening;
        let named = |one: &Listening| tag.is_some_and(|tag| one.of == Voice::Attached(tag));
        if tag.is_none() || listening.as_ref().is_some_and(named) {
            *listening = None;
        }
    }

    /// Nothing is heard of a chip that no screen shows.
    fn shows_recording_of(&self, thread: &str) -> bool {
        self.settings_page().is_none()
            && self.page().is_none()
            && (self.thread_id() == Some(thread)
                || self.pane_of(thread).is_some()
                || self.side_shown() == Some(thread))
    }

    pub(super) fn recording_player_changes_at(&self) -> Option<Millis> {
        let one = self.dictation.chips.listening.as_ref()?;
        one.playing.then_some(one.now + EVERY)
    }

    /// True when something changed.
    pub(super) fn tick_recording_player(&mut self, now: Millis) -> bool {
        let Some(one) = &self.dictation.chips.listening else {
            return false;
        };
        // Nor of one that is gone.
        let gone = match &one.of {
            Voice::Attached(tag) => {
                let files = self.files_for(&one.thread);
                !files.iter().any(|file| file.tag == *tag)
            }
            Voice::Sent(_) => false,
        };
        if gone || !self.shows_recording_of(&one.thread) {
            self.dictation.chips.listening = None;
            return true;
        }
        let Some(one) = &mut self.dictation.chips.listening else {
            return false;
        };
        if !one.playing {
            return false;
        }
        one.now = now;
        let Some(player) = &mut one.player else {
            return false;
        };
        if !crate::clips::is_heard(one.turn) {
            player.pause();
            one.playing = false;
            return true;
        }
        match player.ended() {
            Some(done) => {
                one.playing = false;
                one.position = one.total;
                one.failed = done.is_err();
                true
            }
            None => {
                let before = one.position;
                let heard = player.heard() - one.heard;
                one.position = (one.from + heard).clamp(0.0, one.total);
                (one.position - before).abs() >= 0.05
            }
        }
    }
}
