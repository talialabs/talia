//! The player on the chip of a voice message in a message being written (the web app's
//! `InlineAudioPreview.tsx` and `AudioChip`). One plays at a time, and only while its chip is on
//! the screen. The sound stays on this device: nothing here is given to the client.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use talia_native_client::raw_audio::peaks;
use talia_native_client::time::Millis;

use super::Main;
use crate::speaker::Playing;

/// How often a player's place is read while it plays.
const EVERY: Millis = 100;

#[derive(Default)]
pub(super) struct Chips {
    listening: Option<Listening>,
    /// Each recording's waveform by the file's number, worked out when its chip is first drawn.
    peaks: RefCell<HashMap<u64, Rc<Vec<f32>>>>,
}

/// The recording that was last played or moved in.
struct Listening {
    thread: String,
    tag: u64,
    total: f32,
    player: Option<Box<dyn Playing>>,
    playing: bool,
    position: f32,
    /// What the player had said before it was where `from` is.
    heard: f32,
    from: f32,
    now: Millis,
    failed: bool,
}

/// What a chip shows of its player.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Chip {
    /// Seconds from the start; the start again once it has been heard to the end.
    pub position: f32,
    pub playing: bool,
    pub failed: bool,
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
    pub fn recording_chip(&self, tag: u64) -> Chip {
        let listening = self.dictation.chips.listening.as_ref();
        let Some(one) = listening.filter(|one| one.tag == tag) else {
            return Chip::default();
        };
        let ended = one.position >= one.total && !one.playing;
        Chip {
            position: if ended { 0.0 } else { one.position },
            playing: one.playing,
            failed: one.failed,
        }
    }

    /// The heights of the waveform's bars, from 0 to 1.
    #[must_use]
    pub fn recording_peaks(&self, tag: u64, bytes: &[u8]) -> Rc<Vec<f32>> {
        let mut known = self.dictation.chips.peaks.borrow_mut();
        Rc::clone(known.entry(tag).or_insert_with(|| Rc::new(peaks(bytes))))
    }

    /// The chip that is worked with now; another one that played is silenced.
    fn listen_to(&mut self, thread: &str, tag: u64, total: f32) -> &mut Listening {
        let listening = &mut self.dictation.chips.listening;
        if listening.as_ref().is_some_and(|one| one.tag != tag) {
            *listening = None;
        }
        listening.get_or_insert_with(|| Listening {
            thread: thread.to_owned(),
            tag,
            total,
            player: None,
            playing: false,
            position: 0.0,
            heard: 0.0,
            from: 0.0,
            now: 0,
            failed: false,
        })
    }

    /// "Play recording" and "Pause recording".
    pub fn play_recording(&mut self, thread: &str, tag: u64, total: f32) {
        let speaker = self.dictation.speaker.clone();
        let waker = self.dictation.waker.clone();
        let files = self.files_for(thread);
        let Some(bytes) = files.iter().find(|file| file.tag == tag) else {
            return;
        };
        let bytes = std::sync::Arc::clone(&bytes.bytes);
        let one = self.listen_to(thread, tag, total);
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
        }
    }

    /// The waveform was pressed or dragged along, or an arrow key moved in it.
    pub fn seek_recording(&mut self, thread: &str, tag: u64, total: f32, seconds: f32) {
        self.listen_to(thread, tag, total).seek(seconds);
    }

    /// The chip is discarded, or the server is put aside: its player goes, and is silent.
    pub fn stop_recording_player(&mut self, tag: Option<u64>) {
        let listening = &mut self.dictation.chips.listening;
        if tag.is_none_or(|tag| listening.as_ref().is_some_and(|one| one.tag == tag)) {
            *listening = None;
        }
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
        // Nothing is heard of a chip that no screen shows, or that is gone.
        let thread = one.thread.as_str();
        let shown = self.settings_page().is_none()
            && self.page().is_none()
            && (self.thread_id() == Some(thread)
                || self.pane_of(thread).is_some()
                || self.side_shown() == Some(thread));
        if !shown
            || !self
                .files_for(thread)
                .iter()
                .any(|file| file.tag == one.tag)
        {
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
