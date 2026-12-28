//! Reading an answer aloud: the state, and what changes it.
//!
//! One reading in a window, of one answer of one thread. It goes on while its thread is shown and
//! ends with that, as the web app's ends with its timeline.

use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::time::Duration;

use rune::{Tx, WakeKey, Waker};
use rune_kit::ComboboxState;
use talia_native_client::connection::State as Connection;
use talia_native_client::read_aloud::{
    Ask, Catalog, Formula, Heard, Install, Level, Mark, Provider, Recording, SERVED_PIECE,
    SYSTEM_PIECE, Settings, Timings, Word, byte_at, delete_word_timing, estimate, formulas,
    level_at, mark, pieces, smooth, spoken, word_at, word_timing,
};
use talia_native_client::time::Millis;
use talia_native_client::{Action, Call};

use super::notices::Notice;
use super::pane::PaneId;
use super::{App, Main, Screen};
use crate::speaker::{Playing, Speaker};

/// The meter and the marked word move with what is heard.
const HEARD: WakeKey = WakeKey::new(257);
/// The next look at the download of the word timing model.
const TIMING: WakeKey = WakeKey::new(264);
/// How often, in milliseconds, as upstream's `READ_ALOUD_LEVEL_INTERVAL_MS`.
const EVERY: Millis = 50;
/// The bars of the meter, as many as show of upstream's `VoiceWaveform`.
pub const BARS: usize = 12;

/// The key of the marked word in the answer, which the thread scrolls to.
pub(crate) const WORD: &str = "read-word";

/// A server's speech is fetched whole before it is heard, so it is asked for in shorter pieces
/// than the server takes: the first words come soon.
const FETCHED_PIECE: usize = 2_000;
const _: () = assert!(FETCHED_PIECE <= SERVED_PIECE);

/// The reading that is a voice being tried in the settings: of no thread, under this name.
const PREVIEW: &str = "read-aloud-preview";
const SAMPLE: &str = "This is talia. Your agent’s response is ready to read aloud.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Preparing,
    Playing,
    Paused,
}

#[derive(Default)]
pub struct State {
    /// None: this app makes no sound, and shows nothing of it.
    speaker: Option<Rc<dyn Speaker>>,
    waker: Option<Waker>,
    settings: Settings,
    /// Asked for the settings page: the question's number, and its answer.
    catalog: Option<Question>,
    /// The lists of models and voices on the settings page, with what is searched for.
    model_search: ComboboxState,
    voice_search: ComboboxState,
    timing: Timing,
    /// A hosted provider waits for the user's word on the settings page.
    confirming: Option<Provider>,
    reading: Option<Reading>,
    /// Why the voice could not be tried, said beside its button.
    preview_error: Option<String>,
    next: u64,
}

/// What the settings page asked a provider.
struct Question {
    number: u64,
    provider: Provider,
    answer: Option<Result<Catalog, String>>,
    /// The newest question is not answered yet.
    asking: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Failed {
    #[default]
    Download,
    Stop,
    Deletion,
}

/// The download of the word timing model, as far as this app has a hand in it.
#[derive(Default)]
struct Timing {
    /// The download was asked for, and the server answers when it ends.
    requested: bool,
    error: Option<String>,
    /// What the error is of, which says what would disprove it.
    failed: Failed,
    /// The question before the model is deleted is open.
    asking: bool,
    /// The deletion was asked for and is not answered.
    deleting: bool,
    /// When the server is asked next how far it is.
    due: Option<Millis>,
}

impl Timing {
    /// An answer is lost while the server goes on downloading: what it says of the model since
    /// then is what holds.
    fn heard(&mut self, answer: Option<&Result<Catalog, String>>) {
        let model = answer.and_then(|answer| answer.as_ref().ok()?.word_timing_model.as_ref());
        let Some(model) = model else { return };
        let disproved = match self.failed {
            Failed::Download => model.state == "installed" || model.is_coming(),
            Failed::Stop => model.state == "installed",
            Failed::Deletion => model.state != "installed",
        };
        if disproved {
            self.error = None;
        }
    }
}

const BUSY: &str = "Only one model can be downloaded or changed at a time. Wait for the current one \
                    to finish, then try again.";
const UNCHANGED: &str = "Could not change the model. Try again.";

/// How often it is asked while a download runs.
const PROGRESS: Millis = 1_000;
/// A download is answered when it ends, which on a slow line is long.
const DOWNLOAD: Duration = Duration::from_secs(60 * 60);

struct Reading {
    thread: String,
    item: String,
    markdown: String,
    /// The server is asked for the words of its formulas; nothing is read until it has answered.
    wording: Option<u64>,
    pieces: Vec<String>,
    /// What the server said of each piece's words and loudness, by piece.
    timed: HashMap<usize, Timed>,
    /// The second of the recording that is heard, at this much of the player's own count.
    mark_of: (f32, f32),
    /// The word being said, as a byte of the piece.
    word: Option<usize>,
    mark: Option<Mark>,
    /// The user has scrolled the thread since: it no longer follows the word until asked to.
    held: bool,
    meter: VecDeque<f32>,
    level: f32,
    metered: Millis,
    /// The piece that is heard, or is to be.
    at: usize,
    playing: Option<Box<dyn Playing>>,
    /// The speed the provider made what is heard at.
    made_at: f32,
    /// How fast the player plays it.
    rate: f32,
    /// The question under way, and the piece it is for.
    asked: Option<(u64, usize)>,
    /// What came for a piece that is not heard yet.
    ready: Option<(usize, Result<Recording, String>)>,
    paused: bool,
    /// Whether something else is heard since ([`crate::clips`]).
    turn: u64,
}

#[derive(Default)]
struct Timed {
    /// The number of the question that made the piece.
    number: u64,
    words: Vec<Word>,
    levels: Vec<Level>,
}

impl Reading {
    /// The second of the recording that is heard now.
    fn second(&self) -> f32 {
        let (second, counted) = self.mark_of;
        let heard = self.playing.as_ref().map_or(0.0, |playing| playing.heard());
        second + (heard - counted).max(0.0) * self.rate
    }
}

impl State {
    pub(super) fn of(
        speaker: Option<Rc<dyn Speaker>>,
        waker: Option<Waker>,
        settings: Settings,
    ) -> Self {
        Self {
            speaker,
            waker,
            settings,
            ..Self::default()
        }
    }

    /// The speaker and the choice, for scenes and tests.
    pub fn set_up(&mut self, speaker: Option<Rc<dyn Speaker>>, settings: Settings) {
        self.speaker = speaker;
        self.settings = settings;
    }

    fn number(&mut self) -> u64 {
        self.next += 1;
        self.next
    }
}

impl App {
    fn change_reading(&mut self, change: impl Fn(&mut Settings)) {
        let Some(main) = self.main_mut() else {
            return;
        };
        let mut settings = main.read_aloud.settings.clone();
        change(&mut settings);
        main.take_reading_settings(&settings);
        // The choice is this device's: the servers put aside read by it too.
        for (_, main) in self.machines.parked_mut() {
            main.take_reading_settings(&settings);
        }
        if let Err(error) = self.store.keep_read_aloud(&settings)
            && let Some(main) = self.main_mut()
        {
            main.notify(Notice::error(format!(
                "Read aloud choice not saved: {error}"
            )));
        }
    }

    pub fn choose_reader(&mut self, provider: Provider) {
        if let Some(main) = self.main_mut() {
            main.confirm_reader(None);
        }
        self.change_reading(|settings| {
            if settings.provider != provider {
                settings.provider = provider;
                settings.model.clear();
                settings.voice.clear();
            }
        });
    }

    pub fn choose_read_model(&mut self, model: &str) {
        self.change_reading(|settings| {
            if settings.model != model {
                model.clone_into(&mut settings.model);
                settings.voice.clear();
            }
        });
    }

    pub fn choose_read_voice(&mut self, voice: &str) {
        self.change_reading(|settings| voice.clone_into(&mut settings.voice));
    }

    pub fn set_reading_speed(&mut self, speed: f32) {
        self.change_reading(|settings| settings.speed = speed);
    }

    pub fn set_read_code(&mut self, read: bool) {
        self.change_reading(|settings| settings.skip_code_blocks = !read);
    }
}

impl Main {
    /// For scenes: the rows are drawn again with what was set up.
    pub(crate) fn refold_all(&mut self) {
        self.each_pane(Self::refold);
    }

    #[must_use]
    pub fn has_speaker(&self) -> bool {
        self.read_aloud.speaker.is_some()
    }

    #[must_use]
    pub fn read_aloud_settings(&self) -> &Settings {
        &self.read_aloud.settings
    }

    /// Answers have a button that reads them.
    #[must_use]
    pub fn reads_aloud(&self) -> bool {
        self.has_speaker() && self.read_aloud.settings.provider != Provider::Off
    }

    #[must_use]
    pub fn reader_confirming(&self) -> Option<Provider> {
        self.read_aloud.confirming
    }

    /// Asks the user before answers are sent to a provider.
    pub fn confirm_reader(&mut self, provider: Option<Provider>) {
        self.read_aloud.confirming = provider;
    }

    /// The system's voices, for the settings page.
    #[must_use]
    pub fn system_voices(&self) -> Vec<(String, String)> {
        let speaker = self.read_aloud.speaker.as_ref();
        speaker.map_or_else(Vec::new, |speaker| speaker.voices())
    }

    pub(crate) fn reader_model_search(&self) -> &ComboboxState {
        &self.read_aloud.model_search
    }

    pub(crate) fn reader_voice_search(&self) -> &ComboboxState {
        &self.read_aloud.voice_search
    }

    /// The lists start closed and with nothing searched for when the page is opened.
    pub(super) fn close_reader_lists(&mut self) {
        self.read_aloud.model_search = ComboboxState::default();
        self.read_aloud.voice_search = ComboboxState::default();
        self.read_aloud.timing.asking = false;
    }

    /// What the chosen provider offers, once it has said.
    #[must_use]
    pub fn read_aloud_catalog(&self) -> Option<&Result<Catalog, String>> {
        let asked = self.read_aloud.catalog.as_ref()?;
        (asked.provider == self.read_aloud.settings.provider)
            .then_some(asked.answer.as_ref())
            .flatten()
    }

    fn take_reading_settings(&mut self, settings: &Settings) {
        let old = std::mem::replace(&mut self.read_aloud.settings, settings.clone());
        if old.provider != settings.provider {
            self.ask_reader_catalog();
        }
        let other = (old.provider, &old.model, &old.voice, old.skip_code_blocks)
            != (
                settings.provider,
                &settings.model,
                &settings.voice,
                settings.skip_code_blocks,
            );
        // A tried voice stops at any change: what is heard would not be what is chosen.
        let changed = old != *settings;
        if changed {
            self.read_aloud.preview_error = None;
        }
        if other || changed && self.previewing() {
            self.stop_reading();
        } else if old.speed.to_bits() != settings.speed.to_bits() {
            self.change_speed();
        }
        self.each_pane(Self::refold);
    }

    /// Asks what the chosen provider offers, while its settings are looked at.
    pub(super) fn ask_reader_catalog(&mut self) {
        let provider = self.read_aloud.settings.provider;
        let shown = self.own_settings_page() == Some(super::settings::Page::Voice);
        if !shown || !self.has_speaker() || !provider.served() {
            return;
        }
        let number = self.read_aloud.number();
        self.read_aloud.catalog = Some(Question {
            number,
            provider,
            answer: None,
            asking: true,
        });
        self.act(Action::ReadAloud(Ask::Catalog { number, provider }));
    }

    /// Asks once more, and keeps what was said before until the answer is there.
    fn ask_reader_catalog_again(&mut self) {
        let number = self.read_aloud.number();
        let Some(asked) = &mut self.read_aloud.catalog else {
            return;
        };
        asked.number = number;
        asked.asking = true;
        let provider = asked.provider;
        self.act(Action::ReadAloud(Ask::Catalog { number, provider }));
    }

    /// Why the word timing model could not be downloaded or stopped.
    #[must_use]
    pub fn word_timing_error(&self) -> Option<&str> {
        self.read_aloud.timing.error.as_deref()
    }

    #[must_use]
    pub fn word_timing_requested(&self) -> bool {
        self.read_aloud.timing.requested
    }

    /// Downloads the model that times spoken words, or stops its download.
    pub fn change_word_timing(&mut self, cancel: bool) {
        let connected = matches!(self.view.connection, Connection::Connected { .. });
        let twice = !cancel && self.read_aloud.timing.requested;
        if !connected || !self.may_write_settings() || twice {
            return;
        }
        self.read_aloud.timing.error = None;
        self.read_aloud.timing.requested |= !cancel;
        let (path, body) = word_timing(cancel);
        let mut call = Call::change(path, body);
        // A stop is answered at once; a download only when it ends.
        if !cancel {
            call = call.within(DOWNLOAD);
        }
        self.call(call, move |main, answer| {
            if !cancel {
                main.read_aloud.timing.requested = false;
            }
            if let Err(refusal) = answer {
                let detail = refusal.tag == "EnvironmentInternalError"
                    && !refusal.text.starts_with("The environment failed");
                let said = if refusal.text.contains("speech_busy") {
                    BUSY.to_owned()
                } else if cancel {
                    UNCHANGED.to_owned()
                } else if detail {
                    refusal.text
                } else {
                    "Could not download the model. Check the environment’s connection and disk \
                     space."
                        .to_owned()
                };
                main.read_aloud.timing.error = Some(said);
                main.read_aloud.timing.failed = if cancel {
                    Failed::Stop
                } else {
                    Failed::Download
                };
            }
            main.ask_reader_catalog_again();
        });
    }

    /// Whether the word timing model can be deleted now: not while something is read with it, or
    /// while a deletion is under way. A download of it is for the server to refuse.
    #[must_use]
    pub fn word_timing_deletable(&self) -> bool {
        !self.word_timing_read() && !self.read_aloud.timing.deleting
    }

    /// Something is read now, in any thread, or a voice is tried.
    #[must_use]
    pub fn word_timing_read(&self) -> bool {
        self.read_aloud.reading.is_some()
    }

    #[must_use]
    pub fn word_timing_asking(&self) -> bool {
        self.read_aloud.timing.asking
    }

    /// Asks before the model is deleted, or takes the question back.
    pub fn ask_delete_word_timing(&mut self, asking: bool) {
        self.read_aloud.timing.asking = asking;
    }

    /// The answer was yes.
    pub fn delete_word_timing(&mut self) {
        self.read_aloud.timing.asking = false;
        let connected = matches!(self.view.connection, Connection::Connected { .. });
        if !connected || !self.may_write_settings() || !self.word_timing_deletable() {
            return;
        }
        self.read_aloud.timing.error = None;
        self.read_aloud.timing.deleting = true;
        let (path, body) = delete_word_timing();
        self.call(Call::change(path, body), |main, answer| {
            main.read_aloud.timing.deleting = false;
            if let Err(refusal) = answer {
                let busy = refusal.text.contains("speech_busy");
                let said = if busy { BUSY } else { UNCHANGED };
                main.read_aloud.timing.error = Some(said.to_owned());
                main.read_aloud.timing.failed = Failed::Deletion;
            }
            main.ask_reader_catalog_again();
        });
    }

    /// While the model comes and its row is looked at, the server is asked how far it is.
    fn follow_word_timing(&mut self, now: Millis, tx: &mut Tx) {
        let coming = self.read_aloud.timing.requested
            || (self.read_aloud_catalog())
                .and_then(|answer| answer.as_ref().ok()?.word_timing_model.as_ref())
                .is_some_and(Install::is_coming);
        if !coming || self.own_settings_page() != Some(super::settings::Page::Voice) {
            self.read_aloud.timing.due = None;
            return;
        }
        let due = *self.read_aloud.timing.due.get_or_insert(now + PROGRESS);
        if now < due {
            tx.wake_at_unix_key(TIMING, due);
            return;
        }
        self.read_aloud.timing.due = Some(now + PROGRESS);
        tx.wake_at_unix_key(TIMING, now + PROGRESS);
        if self
            .read_aloud
            .catalog
            .as_ref()
            .is_some_and(|asked| !asked.asking)
        {
            self.ask_reader_catalog_again();
        }
    }

    /// How far the reading of this answer is; none when it is not the one being read.
    #[must_use]
    pub fn reading_of(&self, item: &str) -> Option<Status> {
        let reading = self.read_aloud.reading.as_ref()?;
        (reading.item == item && Some(reading.thread.as_str()) == self.thread_id())
            .then(|| status(reading))
    }

    /// How far the reading of an answer of this pane's thread is.
    #[must_use]
    pub fn reading(&self) -> Option<Status> {
        let reading = self.read_aloud.reading.as_ref()?;
        (Some(reading.thread.as_str()) == self.thread_id()).then(|| status(reading))
    }

    /// The button under an answer: reads it, stops it, or goes on with it.
    pub fn press_read_aloud(&mut self, item: &str, markdown: &str) {
        match self.reading_of(item) {
            Some(Status::Paused) => return self.resume_reading(),
            Some(Status::Preparing | Status::Playing) => return self.stop_reading(),
            None => {}
        }
        if !self.reads_aloud() {
            return;
        }
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        // What the answer shows typeset is said in words.
        let typeset = self.device().value("mathRenderingEnabled") == true;
        self.start_reading(thread, item, markdown, typeset);
    }

    /// A voice is being tried in the settings.
    #[must_use]
    pub fn previewing(&self) -> bool {
        let reading = self.read_aloud.reading.as_ref();
        reading.is_some_and(|reading| reading.item == PREVIEW)
    }

    #[must_use]
    pub fn preview_error(&self) -> Option<&str> {
        self.read_aloud.preview_error.as_deref()
    }

    /// The button that tries the chosen voice with a sentence, or stops it.
    pub fn press_preview(&mut self) {
        self.read_aloud.preview_error = None;
        if self.previewing() {
            self.stop_reading();
        } else if self.reads_aloud() {
            self.start_reading(String::new(), PREVIEW, SAMPLE, false);
        }
    }

    fn start_reading(&mut self, thread: String, item: &str, markdown: &str, typeset: bool) {
        self.stop_reading();
        let skip = self.read_aloud.settings.skip_code_blocks;
        let provider = self.read_aloud.settings.provider;
        let asked = if typeset {
            formulas(markdown, skip)
        } else {
            Vec::new()
        };
        let wording = (!asked.is_empty()).then(|| self.read_aloud.number());
        self.read_aloud.reading = Some(Reading {
            thread,
            item: item.to_owned(),
            markdown: markdown.to_owned(),
            wording,
            pieces: Vec::new(),
            timed: HashMap::new(),
            mark_of: (0.0, 0.0),
            word: None,
            mark: None,
            held: false,
            meter: VecDeque::new(),
            level: 0.0,
            metered: 0,
            at: 0,
            playing: None,
            made_at: 1.0,
            rate: 1.0,
            asked: None,
            ready: None,
            paused: false,
            turn: crate::clips::begin(),
        });
        match wording {
            Some(number) => {
                self.act(Action::ReadAloud(Ask::Formulas {
                    number,
                    provider,
                    formulas: asked,
                }));
                self.each_pane(Self::refold);
            }
            None => self.read_words(&[]),
        }
    }

    /// Cuts the answer into what a voice is given, with `words` for its formulas in order, and
    /// begins.
    fn read_words(&mut self, words: &[Option<String>]) {
        let settings = &self.read_aloud.settings;
        let (skip, limit) = (
            settings.skip_code_blocks,
            if settings.provider.served() {
                FETCHED_PIECE
            } else {
                SYSTEM_PIECE
            },
        );
        let typeset = self.device().value("mathRenderingEnabled") == true;
        let Some(reading) = &mut self.read_aloud.reading else {
            return;
        };
        reading.wording = None;
        let mut next = words.iter();
        let mut word = |_: &Formula| next.next().cloned().flatten();
        let typeset = typeset && reading.item != PREVIEW;
        let text = spoken(
            &reading.markdown,
            skip,
            typeset.then_some(&mut word as &mut dyn FnMut(&Formula) -> Option<String>),
        );
        reading.pieces = pieces(&text, limit);
        if reading.pieces.is_empty() {
            return self.stop_reading();
        }
        self.go_on_reading();
        self.each_pane(Self::refold);
    }

    /// The word of the answer being read that is marked, if this is that answer.
    #[must_use]
    pub fn said_in(&self, item: &str) -> Option<&Mark> {
        self.reading_of(item)?;
        self.read_aloud.reading.as_ref()?.mark.as_ref()
    }

    /// The user scrolled `pane`. If the answer being read is there, the word is left to itself.
    /// True when that is news.
    pub(crate) fn scrolled_by_hand(&mut self, pane: PaneId) -> bool {
        let Some(reading) = &self.read_aloud.reading else {
            return false;
        };
        if reading.held || self.pane_of(&reading.thread) != Some(pane) {
            return false;
        }
        if let Some(reading) = &mut self.read_aloud.reading {
            reading.held = true;
        }
        true
    }

    /// Where the answer being read is, of the rows in sight, while the thread does not follow it:
    /// `Some(true)` when it is above them.
    #[must_use]
    pub fn reading_left(&self) -> Option<bool> {
        let reading = self.read_aloud.reading.as_ref().filter(|one| one.held)?;
        let pane = self.pane_ref(self.pane_of(&reading.thread)?)?;
        let row = pane
            .rows
            .iter()
            .position(|one| one.row.key() == reading.item)?;
        Some(row < pane.navigate.seen.start)
    }

    /// "Jump to current": back to the word, which the thread follows again.
    pub(crate) fn jump_to_reading(&mut self, tx: &mut Tx) {
        if let Some(reading) = &mut self.read_aloud.reading {
            reading.held = false;
        }
        self.show_read_word(true, tx);
    }

    /// Scrolls the marked word into sight; with `always`, to the middle even when it is in sight.
    fn show_read_word(&mut self, always: bool, tx: &mut Tx) {
        let Some(reading) = &self.read_aloud.reading else {
            return;
        };
        let Some(pane) = self.pane_of(&reading.thread) else {
            return;
        };
        if reading.held || reading.mark.is_none() {
            return;
        }
        let row = reading.item.clone();
        self.in_pane(pane, |main| {
            if always {
                tx.release_stick_bottom(main.scroll_key());
                tx.scroll_center_highlight_in(main.pane_key(), row, WORD);
            } else {
                tx.scroll_center_highlight_unless_visible_in(main.pane_key(), row, WORD);
            }
        });
    }

    /// How loud the reading has been lately, the newest last.
    #[must_use]
    pub fn reading_levels(&self) -> Vec<f32> {
        let reading = self.read_aloud.reading.as_ref();
        reading.map_or_else(Vec::new, |reading| reading.meter.iter().copied().collect())
    }

    /// Moves the meter and the marked word to what is heard. True when either changed.
    fn follow_voice(&mut self, now: Millis, tx: &mut Tx) -> bool {
        let Some(reading) = &mut self.read_aloud.reading else {
            return false;
        };
        let Some(playing) = &reading.playing else {
            return false;
        };
        let second = reading.second();
        let timed = reading.timed.get(&reading.at);
        let said = playing.word().or_else(|| {
            let word = word_at(&timed?.words, second)?;
            Some(byte_at(&reading.pieces[reading.at], word.start))
        });
        let loud = match timed {
            Some(timed) if !reading.paused => level_at(&timed.levels, second),
            _ => 0.0,
        };
        let mut changed = false;
        let mut moved = false;
        // Nothing measured and nothing to fall from: the meter rests, as for a system voice.
        let measured = timed.is_some_and(|timed| !timed.levels.is_empty());
        if (measured || reading.level > 0.0) && now >= reading.metered + EVERY {
            reading.metered = now;
            #[expect(clippy::cast_precision_loss, reason = "a few milliseconds")]
            let level = smooth(reading.level, loud, EVERY as f32);
            reading.level = if level < 0.01 { 0.0 } else { level };
            let flat = reading.level == 0.0 && reading.meter.iter().all(|bar| *bar == 0.0);
            reading.meter.push_back(reading.level);
            while reading.meter.len() > BARS {
                reading.meter.pop_front();
            }
            changed = !flat;
        }
        if said != reading.word {
            reading.word = said;
            let markdown = &reading.markdown;
            let shown = |words: &str| {
                rune_kit::markdown::find(markdown, words, rune_kit::markdown::Case::Insensitive)
                    .len()
            };
            let next = said.and_then(|byte| mark(&reading.pieces, reading.at, byte, shown));
            // A word the answer does not show leaves the sentence marked.
            if next.is_some() {
                reading.mark = next;
                changed = true;
                moved = true;
            }
        }
        if !reading.paused || reading.level > 0.0 {
            tx.wake_at_unix_key(HEARD, now + EVERY);
        }
        if moved {
            self.show_read_word(false, tx);
        }
        changed
    }

    pub fn pause_reading(&mut self) {
        let Some(reading) = &mut self.read_aloud.reading else {
            return;
        };
        reading.paused = true;
        if let Some(playing) = &mut reading.playing {
            playing.pause();
        }
        self.each_pane(Self::refold);
    }

    pub fn resume_reading(&mut self) {
        let Some(reading) = &mut self.read_aloud.reading else {
            return;
        };
        reading.paused = false;
        reading.turn = crate::clips::begin();
        if let Some(playing) = &mut reading.playing {
            playing.play();
        }
        self.go_on_reading();
        self.each_pane(Self::refold);
    }

    pub fn stop_reading(&mut self) {
        let Some(reading) = self.read_aloud.reading.take() else {
            return;
        };
        // Questions for a piece, for formulas, and for the timings of pieces made.
        let asked = reading.asked.map(|(number, _)| number);
        let timed = reading.timed.values().map(|timed| timed.number);
        // The piece that is asked for is timed under the same number.
        let timed = timed.filter(|number| asked != Some(*number));
        for number in timed.chain(reading.wording).chain(asked) {
            self.act(Action::ReadAloud(Ask::Cancel { number }));
        }
        self.each_pane(Self::refold);
    }

    fn reading_failed(&mut self, why: &str) {
        let preview = self.previewing();
        self.stop_reading();
        if preview {
            self.read_aloud.preview_error = Some(why.to_owned());
        } else {
            self.notify(Notice::error(format!("Could not read aloud: {why}")));
        }
    }

    /// Plays the piece that is due when it is there, and asks for what is wanted next.
    fn go_on_reading(&mut self) {
        let waker = self.read_aloud.waker.clone();
        let settings = self.read_aloud.settings.clone();
        let Some(speaker) = self.read_aloud.speaker.clone() else {
            return;
        };
        let Some(reading) = &mut self.read_aloud.reading else {
            return;
        };
        if reading.pieces.is_empty() {
            return;
        }
        let served = settings.provider.served();
        if reading.playing.is_none() {
            let made = if !served {
                let text = &reading.pieces[reading.at];
                Some(speaker.voice(text, &settings, waker))
            } else if matches!(&reading.ready, Some((piece, _)) if *piece == reading.at) {
                let ready = reading.ready.take();
                ready.map(|(_, answer)| {
                    answer.and_then(|recording| {
                        reading.made_at = recording.made_at.value();
                        reading.rate = settings.speed / reading.made_at;
                        speaker.recording(&recording.mp3, reading.rate, waker)
                    })
                })
            } else {
                None
            };
            match made {
                Some(Ok(mut playing)) => {
                    if !reading.paused {
                        playing.play();
                    }
                    reading.mark_of = (0.0, playing.heard());
                    reading.word = None;
                    reading.playing = Some(playing);
                }
                Some(Err(why)) => return self.reading_failed(&why),
                None => {}
            }
        }
        // One piece is fetched ahead of the one that is heard.
        let wanted = reading.at + usize::from(reading.playing.is_some());
        let here = matches!(&reading.ready, Some((piece, _)) if *piece == wanted);
        if !served || reading.asked.is_some() || here || wanted >= reading.pieces.len() {
            return;
        }
        let text = reading.pieces[wanted].clone();
        let number = self.read_aloud.number();
        if let Some(reading) = &mut self.read_aloud.reading {
            reading.asked = Some((number, wanted));
            let timed = Timed {
                number,
                ..Timed::default()
            };
            reading.timed.insert(wanted, timed);
        }
        self.act(Action::ReadAloud(Ask::Make {
            number,
            settings,
            text,
        }));
    }

    /// The speed was changed while something is read.
    fn change_speed(&mut self) {
        let speed = self.read_aloud.settings.speed;
        let Some(reading) = &mut self.read_aloud.reading else {
            return;
        };
        let rate = speed / reading.made_at;
        let second = reading.second();
        let Some(playing) = &mut reading.playing else {
            return;
        };
        if playing.set_rate(rate) {
            reading.mark_of = (second, playing.heard());
            reading.rate = rate;
            return;
        }
        // A system voice cannot change what it says: it starts again from its word.
        let word = playing.word();
        let text = &mut reading.pieces[reading.at];
        if let Some(rest) = word.and_then(|word| text.get(word..)) {
            *text = rest.to_owned();
        }
        reading.playing = None;
        self.go_on_reading();
    }

    pub(super) fn read_aloud_heard(&mut self, number: u64, heard: Heard) {
        match heard {
            Heard::Catalog(answer) => {
                if let Some(asked) = &mut self.read_aloud.catalog
                    && asked.number == number
                {
                    asked.asking = false;
                    // A look that failed leaves what was said before, which says nothing new of
                    // the word timing model.
                    let new = answer.is_ok();
                    if new || !matches!(asked.answer, Some(Ok(_))) {
                        asked.answer = Some(answer);
                    }
                    if new {
                        self.read_aloud.timing.heard(asked.answer.as_ref());
                    }
                }
            }
            Heard::Formulas(words) => {
                let reading = self.read_aloud.reading.as_ref();
                if reading.is_some_and(|reading| reading.wording == Some(number)) {
                    self.read_words(&words);
                }
            }
            Heard::Timings(timings) => self.take_timings(number, timings),
            Heard::Recording(answer) => {
                let Some(reading) = &mut self.read_aloud.reading else {
                    return;
                };
                let Some((_, piece)) = reading.asked.filter(|(asked, _)| *asked == number) else {
                    return;
                };
                reading.asked = None;
                // A failure is said when the reading gets there.
                reading.ready = Some((piece, answer));
                self.go_on_reading();
                self.each_pane(Self::refold);
            }
        }
    }

    fn take_timings(&mut self, number: u64, timings: Timings) {
        let Some(reading) = &mut self.read_aloud.reading else {
            return;
        };
        let pieces = &reading.pieces;
        let found = reading.timed.iter_mut().find(|one| one.1.number == number);
        let Some((piece, timed)) = found else {
            return;
        };
        timed.words.extend(timings.words);
        timed.levels.extend(timings.levels);
        // A provider that times no words: they are spread over the audio by their length.
        if timings.done
            && timed.words.is_empty()
            && let (Some(seconds), Some(text)) = (timings.duration_seconds, pieces.get(*piece))
        {
            timed.words = estimate(text, seconds);
        }
    }

    /// What happens by itself: a piece ends and the next one starts, or the thread is not shown
    /// any more. True when something changed.
    pub fn tick_read_aloud(&mut self, now: Millis, tx: &mut Tx) -> bool {
        self.follow_word_timing(now, tx);
        let Some(reading) = &self.read_aloud.reading else {
            return false;
        };
        let unseen = if reading.item == PREVIEW {
            self.own_settings_page() != Some(super::settings::Page::Voice)
        } else {
            self.settings_page().is_some()
                || self.covers_panes()
                || self.pane_of(&reading.thread).is_none()
        };
        if unseen {
            self.stop_reading();
            return true;
        }
        let silenced = !reading.paused && !crate::clips::is_heard(reading.turn);
        if silenced {
            self.pause_reading();
        }
        let Some(reading) = &mut self.read_aloud.reading else {
            return silenced;
        };
        let Some(ended) = reading.playing.as_mut().and_then(|playing| playing.ended()) else {
            return self.follow_voice(now, tx);
        };
        if let Err(why) = ended {
            self.reading_failed(&why);
            return true;
        }
        reading.playing = None;
        reading.at += 1;
        if reading.at >= reading.pieces.len() {
            self.stop_reading();
        } else {
            self.go_on_reading();
            self.each_pane(Self::refold);
        }
        true
    }
}

fn status(reading: &Reading) -> Status {
    if reading.paused {
        Status::Paused
    } else if reading.playing.is_some() {
        Status::Playing
    } else {
        Status::Preparing
    }
}

impl App {
    /// What the search of the voice list, or of the model list, of `server`'s page writes. Their
    /// rows are made while the window is laid out, so the server is named here.
    pub(crate) fn reader_search(&mut self, server: &str, voice: bool) -> &mut ComboboxState {
        crate::pane_view::routed();
        let front = server == self.shown_server();
        let main = match &mut self.screen {
            Screen::Main(main) if front => Some(&mut **main),
            _ => self.machines.parked_main(server),
        };
        match main {
            Some(main) if voice => &mut main.read_aloud.voice_search,
            Some(main) => &mut main.read_aloud.model_search,
            None => &mut self.no_search,
        }
    }
}
