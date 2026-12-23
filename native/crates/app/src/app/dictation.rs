//! Dictating into the message field: the state, and what changes it.
//!
//! One recording at a time, for one thread. The microphone is open exactly while that recording is
//! [`Phase::Recording`]: whatever ends the phase drops the [`Recording`].

use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};

use rune::{Tx, Waker};
use serde_json::Value;
use talia_native_client::dictation::{
    Ask, Capabilities, Capture, Chosen, Draft, Heard, Offer, Options, Way, change, hints,
    project_words,
};
use talia_native_client::time::Millis;
use talia_native_client::{Action, Session, sign_in};

use super::notices::Notice;
use super::quotes::written_before;
use super::{App, Main};
use crate::microphone::{Hear, Recording};

/// Opens this machine's microphone. The app is given one; tests give their own, and nothing else
/// records.
pub type Microphone = Rc<dyn Fn(Hear, Option<Waker>) -> Result<Recording, String>>;

/// How long "No speech heard" stays.
const QUIET: Millis = 2_500;

#[derive(Default)]
pub struct State {
    /// None: this app cannot record, and shows nothing of it.
    source: Option<Microphone>,
    waker: Option<Waker>,
    environment: String,
    /// The server runs on this machine.
    local: bool,
    chosen: Chosen,
    offer: Option<Offer>,
    /// The number of the last question for the offer, and what the server's settings were then.
    asked: Option<(u64, Capabilities, Value)>,
    /// Why the server did not say what it offers.
    problem: Option<String>,
    /// A cloud provider waits for the user's consent on the settings page.
    confirming: Option<Way>,
    run: Option<Run>,
    /// What to do with the message once the transcript is in the field: send it, or queue it.
    send_now: Option<bool>,
    next: u64,
}

/// One recording, from the press to its words in the field.
struct Run {
    number: u64,
    thread: String,
    /// The field as it was when the recording began.
    captured: Draft,
    /// The same with each chip as its link, which is what another thread's draft keeps.
    captured_words: Draft,
    phase: Phase,
    open: Option<Open>,
    partial: Option<(String, String)>,
    /// The last three levels, the newest last.
    levels: [f32; 3],
    /// The message is to be sent, or queued, once it has the words.
    send: Option<bool>,
}

struct Open {
    /// What the recording thread has heard and nobody has taken yet.
    sound: Arc<Mutex<Vec<f32>>>,
    capture: Capture,
    /// The microphone is closed with this.
    recording: Recording,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The microphone is open.
    Recording,
    Transcribing,
    Failed {
        message: String,
        /// The recording is kept, to be sent again.
        again: bool,
    },
    /// Nothing was said. The note goes by itself, at `until`.
    Silent {
        until: Option<Millis>,
    },
}

/// What the composer shows of the open thread's recording.
pub struct Dictating<'a> {
    pub phase: &'a Phase,
    /// The words so far, the sure ones and the rest.
    pub partial: Option<(&'a str, &'a str)>,
    pub levels: [f32; 3],
}

impl State {
    pub(super) fn of(
        session: &Session,
        source: Option<Microphone>,
        waker: Option<Waker>,
        chosen: Chosen,
    ) -> Self {
        Self {
            source,
            waker,
            environment: session.environment_id.clone(),
            local: sign_in::is_local(&session.origin),
            chosen,
            ..Self::default()
        }
    }

    fn number(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    /// The microphone, the server's place and the user's earlier choice, for scenes and tests.
    pub fn set_up(&mut self, source: Option<Microphone>, local: bool, chosen: Chosen) {
        self.source = source;
        self.local = local;
        self.chosen = chosen;
    }
}

impl App {
    /// Where sound may go from now on, kept for the next start.
    pub fn choose_voice(&mut self, chosen: Chosen) {
        let Some(main) = self.main_mut() else {
            return;
        };
        let environment = main.dictation.environment.clone();
        // A recording was for the old destination.
        main.cancel_dictation();
        main.dictation.chosen = chosen;
        main.dictation.confirming = None;
        if let Err(error) = self.store.keep_voice_choice(&environment, chosen)
            && let Some(main) = self.main_mut()
        {
            main.notify(Notice::error(format!("Voice choice not saved: {error}")));
        }
    }
}

impl Main {
    /// The app can record.
    #[must_use]
    pub fn has_microphone(&self) -> bool {
        self.dictation.source.is_some()
    }

    #[must_use]
    pub fn voice_offer(&self) -> Option<&Offer> {
        self.dictation.offer.as_ref()
    }

    #[must_use]
    pub fn voice_problem(&self) -> Option<&str> {
        self.dictation.problem.as_deref()
    }

    #[must_use]
    pub fn voice_choice(&self) -> Chosen {
        self.dictation.chosen
    }

    #[must_use]
    pub fn voice_is_local(&self) -> bool {
        self.dictation.local
    }

    #[must_use]
    pub fn voice_confirming(&self) -> Option<Way> {
        self.dictation.confirming
    }

    /// Asks the user before sound goes to a provider.
    pub fn confirm_voice(&mut self, way: Option<Way>) {
        self.dictation.confirming = way;
    }

    /// Where a press of the microphone sends the sound; none when it is not to be shown. As in the
    /// web app: the chosen destination if the server still offers it, and without a choice the
    /// server's own engine on this machine.
    #[must_use]
    pub fn voice_way(&self) -> Option<Way> {
        let state = &self.dictation;
        state.source.as_ref()?;
        let offer = state.offer.as_ref()?;
        match state.chosen {
            Chosen::Way(way) => offer.ways().contains(&way).then_some(way),
            Chosen::Nothing => (state.local && offer.engine.is_some()).then_some(Way::Server),
            Chosen::Off => None,
        }
    }

    /// The open thread's recording.
    #[must_use]
    pub fn dictating(&self) -> Option<Dictating<'_>> {
        let run = self.dictation.run.as_ref()?;
        (Some(run.thread.as_str()) == self.thread_id()).then(|| Dictating {
            phase: &run.phase,
            partial: run
                .partial
                .as_ref()
                .map(|(committed, tentative)| (committed.as_str(), tentative.as_str())),
            levels: run.levels,
        })
    }

    /// The recording of another thread is still being written down.
    #[must_use]
    pub fn dictating_elsewhere(&self) -> bool {
        self.dictation.run.as_ref().is_some_and(|run| {
            run.phase == Phase::Transcribing && Some(run.thread.as_str()) != self.thread_id()
        })
    }

    /// The microphone is open.
    #[must_use]
    pub fn is_recording(&self) -> bool {
        let run = self.dictation.run.as_ref();
        run.is_some_and(|run| run.open.is_some())
    }

    /// The server's configuration changed, or the voice settings are looked at.
    pub(super) fn watch_voice(&mut self) {
        if self.dictation.source.is_none() {
            return;
        }
        let config = self.settings.config().value();
        let capabilities = Capabilities::read(config);
        let keys = config["settings"]["cloudSpeechCredentials"].clone();
        if let Some((_, was, had)) = &self.dictation.asked
            && (*was, had) == (capabilities, &keys)
        {
            return;
        }
        self.ask_voice(capabilities, keys);
    }

    /// Asks again what the server offers: keys can have been saved from elsewhere.
    pub(super) fn ask_voice_again(&mut self) {
        self.dictation.confirming = None;
        self.dictation.asked = None;
        if self.settings.config().loaded() {
            self.watch_voice();
        }
    }

    fn ask_voice(&mut self, capabilities: Capabilities, keys: Value) {
        let number = self.dictation.number();
        self.dictation.asked = Some((number, capabilities, keys));
        self.act(Action::Voice(Ask::Offer {
            number,
            capabilities,
        }));
    }

    /// The microphone's button: record, stop, or try again.
    pub fn press_dictation(&mut self) {
        let mine = Some(self.thread_id().unwrap_or_default().to_owned());
        let run = self.dictation.run.as_mut();
        match run.filter(|run| Some(&run.thread) == mine.as_ref()) {
            Some(run) if run.phase == Phase::Recording => self.finish_dictation(),
            Some(run) if run.phase == Phase::Transcribing => {}
            Some(run) if matches!(run.phase, Phase::Failed { again: true, .. }) => {
                run.phase = Phase::Transcribing;
                let number = run.number;
                self.act(Action::Voice(Ask::Again { number }));
            }
            _ => self.start_dictation(),
        }
    }

    fn start_dictation(&mut self) {
        if self.dictating_elsewhere() {
            return;
        }
        let (Some(way), Some(source), Some(thread)) = (
            self.voice_way(),
            self.dictation.source.clone(),
            self.thread_id().map(str::to_owned),
        ) else {
            return;
        };
        self.cancel_dictation();
        let number = self.dictation.number();
        let sound = Arc::new(Mutex::new(Vec::new()));
        let heard = Arc::clone(&sound);
        let hear: Hear = Box::new(move |more| {
            let mut sound = heard.lock().unwrap_or_else(PoisonError::into_inner);
            sound.extend_from_slice(more);
        });
        let (start, end) = self.draft.range();
        let captured = Draft {
            text: self.draft.text.to_string(),
            start,
            end,
        };
        let captured_words = Draft {
            text: self.draft_words(),
            start: written_before(&self.draft, start).len(),
            end: written_before(&self.draft, end).len(),
        };
        let mut run = Run {
            number,
            thread,
            captured,
            captured_words,
            phase: Phase::Recording,
            open: None,
            partial: None,
            levels: [0.0; 3],
            send: None,
        };
        let recording = match source(hear, self.dictation.waker.clone()) {
            Ok(recording) => recording,
            Err(message) => {
                run.phase = Phase::Failed {
                    message,
                    again: false,
                };
                self.dictation.run = Some(run);
                return;
            }
        };
        run.open = Some(Open {
            sound,
            capture: Capture::new(recording.rate),
            recording,
        });
        self.dictation.run = Some(run);
        let config = self.settings.config().value();
        let row = self.thread_row();
        let project = row.map_or("", |row| row.project_id.as_str());
        let words = project_words(config, project);
        let hints = hints(&words, row.map_or("", |row| row.project.as_str()));
        let pcm16 = Capabilities::read(config).pcm16;
        self.act(Action::Voice(Ask::Start {
            number,
            way,
            options: Options { words, hints },
            pcm16,
        }));
    }

    /// Takes what the microphone has heard, and says so to the client. True when there was any.
    pub fn hear_microphone(&mut self) -> bool {
        let Some(run) = &mut self.dictation.run else {
            return false;
        };
        let Some(open) = &mut run.open else {
            return false;
        };
        // Asked before the sound is taken, so that none that came before the end stays behind.
        let broke_off = (open.recording.lost)();
        let samples =
            std::mem::take(&mut *open.sound.lock().unwrap_or_else(PoisonError::into_inner));
        let heard = open.capture.push(&samples, 1);
        for level in &heard.levels {
            run.levels = [run.levels[1], run.levels[2], *level];
        }
        let number = run.number;
        if broke_off {
            run.open = None;
            run.phase = Phase::Failed {
                message: "Voice recording was interrupted.".to_owned(),
                again: false,
            };
            self.act(Action::Voice(Ask::Cancel { number }));
            return true;
        }
        let changed = !heard.levels.is_empty();
        for chunk in heard.chunks {
            let samples = chunk.into();
            self.act(Action::Voice(Ask::Audio { number, samples }));
        }
        changed
    }

    /// Closes the microphone and asks for the words.
    pub fn finish_dictation(&mut self) {
        self.hear_microphone();
        let Some(run) = &mut self.dictation.run else {
            return;
        };
        let Some(mut open) = run.open.take() else {
            return;
        };
        run.phase = Phase::Transcribing;
        let number = run.number;
        for chunk in open.capture.finish() {
            let samples = chunk.into();
            self.act(Action::Voice(Ask::Audio { number, samples }));
        }
        self.act(Action::Voice(Ask::Finish { number }));
    }

    /// Closes the microphone and forgets the recording.
    pub fn cancel_dictation(&mut self) {
        if let Some(run) = self.dictation.run.take()
            && !matches!(run.phase, Phase::Silent { .. })
        {
            let number = run.number;
            self.act(Action::Voice(Ask::Cancel { number }));
        }
    }

    /// Escape: true when there was something of this thread's to put away.
    pub fn escape_dictation(&mut self) -> bool {
        let shown = self.dictating().is_some();
        if shown {
            self.cancel_dictation();
        }
        shown
    }

    /// A message is sent while it is being dictated: it goes once it has the words.
    pub(super) fn dictation_takes_send(&mut self, queue: bool) -> bool {
        let thread = self.selected.as_deref();
        let Some(run) = &mut self.dictation.run else {
            return false;
        };
        if Some(run.thread.as_str()) != thread
            || !matches!(run.phase, Phase::Recording | Phase::Transcribing)
        {
            return false;
        }
        run.send = Some(queue);
        self.finish_dictation();
        true
    }

    /// Another thread is opened: the recording ends, and its words are for the thread it began in.
    pub(super) fn dictation_leaves(&mut self) {
        if let Some(run) = &mut self.dictation.run {
            run.send = None;
        }
        self.dictation.send_now = None;
        self.finish_dictation();
    }

    pub(super) fn voice_heard(&mut self, number: u64, heard: Heard) {
        if let Heard::Offer(offer) = heard {
            if (self.dictation.asked.as_ref()).is_some_and(|(asked, ..)| *asked == number) {
                match offer {
                    Ok(offer) => {
                        self.dictation.offer = Some(offer);
                        self.dictation.problem = None;
                    }
                    Err(problem) => self.dictation.problem = Some(problem),
                }
            }
            return;
        }
        let Some(run) = &mut self.dictation.run else {
            return;
        };
        if run.number != number {
            return;
        }
        match heard {
            Heard::Offer(_) => {}
            Heard::Partial {
                committed,
                tentative,
            } => run.partial = Some((committed, tentative)),
            Heard::Transcript(transcript) => self.dictated(&transcript),
            Heard::Failed(failure) => {
                run.open = None;
                run.send = None;
                run.phase = Phase::Failed {
                    message: failure.message,
                    again: failure.again,
                };
            }
        }
    }

    /// Puts the words where the web app puts them.
    fn dictated(&mut self, transcript: &str) {
        let Some(mut run) = self.dictation.run.take() else {
            return;
        };
        // The words can only come after the recording; a server that answers before has none.
        run.open = None;
        if transcript.trim().is_empty() {
            run.phase = Phase::Silent { until: None };
            self.dictation.run = Some(run);
            return;
        }
        let here = self.thread_id() == Some(run.thread.as_str());
        let (captured, current) = if here {
            let (start, end) = self.draft.range();
            let text = self.draft.text.to_string();
            (&run.captured, Draft { text, start, end })
        } else {
            let text = self.drafts.get(&run.thread).cloned().unwrap_or_default();
            let (start, end) = (text.len(), text.len());
            (&run.captured_words, Draft { text, start, end })
        };
        let Some(change) = change(captured, &current, transcript, "auto") else {
            run.send = None;
            run.phase = Phase::Failed {
                message: "The draft changed while voice input was running. The transcript was \
                          not added."
                    .to_owned(),
                again: false,
            };
            self.dictation.run = Some(run);
            return;
        };
        if here {
            // Only what was said goes in: the chips beside it stay.
            self.draft
                .set_selection(change.replaced.start, change.replaced.end);
            self.draft.insert(&change.inserted);
            self.draft.set_selection(change.start, change.end);
            self.dictation.send_now = run.send;
        } else {
            let mut words = current.text;
            words.replace_range(change.replaced, &change.inserted);
            self.drafts.insert(run.thread, words);
        }
    }

    /// When the note of a silent recording goes.
    #[must_use]
    pub(super) fn dictation_changes_at(&self) -> Option<Millis> {
        match self.dictation.run.as_ref()?.phase {
            Phase::Silent { until } => until,
            _ => None,
        }
    }

    /// What happens by itself: sound is taken, the microphone closes when its button is out of
    /// sight, a dictated message goes, a note leaves. True when something changed.
    pub fn tick_dictation(&mut self, now: Millis, tx: &mut Tx) -> bool {
        let mut changed = self.hear_microphone();
        if self.is_recording() && (self.settings_page().is_some() || self.page().is_some()) {
            self.finish_dictation();
            changed = true;
        }
        if let Some(queue) = self.dictation.send_now.take() {
            self.send_as(tx, queue);
            changed = true;
        }
        if let Some(run) = &mut self.dictation.run
            && let Phase::Silent { until } = &mut run.phase
        {
            match until {
                None => *until = Some(now + QUIET),
                Some(until) if *until <= now => self.dictation.run = None,
                Some(_) => return changed,
            }
            changed = true;
        }
        changed
    }
}
